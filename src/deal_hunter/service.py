from __future__ import annotations

import asyncio
import json
import logging
import re
import time
from datetime import datetime, timezone

from deal_hunter.collectors.builtins import (
    collect_antibot_probe,
    collect_igrovoy_rt,
    collect_iwillplay,
    collect_plati,
)
from deal_hunter.collectors.custom_store import (
    collect_custom_store,
    parse_custom_html,
    parse_custom_json,
)
from deal_hunter.collectors.page_reader import read_store_page
from deal_hunter.collectors.steam_history import fetch_steam_historical_low
from deal_hunter.collectors.steam_profile import (
    SteamProfileError,
    fetch_owned_games,
    fetch_steam_wishlist,
    region_to_steam_cc,
    resolve_steam_id64,
)
from deal_hunter.collectors.steam_store import REGIONS as DEFAULT_STEAM_REGIONS
from deal_hunter.collectors.steam_store import fetch_steam_regional_prices
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import OpenRouterClient, _sanitize, is_local_url
from deal_hunter.matchers.rules import (
    ACCOUNT_BODY_RE,
    BONUS_FOOTER_RE,
    EXPANDED_EDITION_RE,
    NON_STEAM_BODY_LINE_RE,
    STEAM_POSITIVE_RE,
    STRICT_NON_GAME_ADDON_RE,
    canonicalize_search_query,
    evaluate_offer_deterministic,
    expand_custom_regions,
    find_matching_accounts,
    hard_prefilter_offer,
    is_offer_compatible_with_account,
    is_unrequested_dlc_pack_or_subtitle,
    needs_llm_review,
    query_targets_dlc,
)
from deal_hunter.models import (
    SUPPORTED_CURRENCIES,
    EvaluatedOffer,
    Offer,
    OfferVerdict,
    SearchRequest,
    SearchResponse,
    SteamAccount,
    SteamBaseline,
    SteamRegionalPrice,
    StoreConfig,
    StoreRunMeta,
)

logger = logging.getLogger("deal_hunter.service")


class DealHunterService:
    def __init__(self, db: Database, openrouter: OpenRouterClient | None = None, fx: FxConverter | None = None) -> None:
        self.db = db
        self.openrouter = openrouter or OpenRouterClient()
        self.fx = fx or FxConverter()

    async def _run_store(
        self, query: str, store: StoreConfig, rates: dict[str, float]
    ) -> tuple[list[Offer], StoreRunMeta, list[SteamRegionalPrice]]:
        started = time.perf_counter()
        try:
            if store.kind == "builtin_steam":
                regions = list(DEFAULT_STEAM_REGIONS)
                for acc in self.db.list_accounts():
                    cc = region_to_steam_cc(acc.region)
                    if cc not in regions:
                        regions.append(cc)
                reg_rows, offers, meta = await fetch_steam_regional_prices(query, self.fx, rates, regions=regions)
                return offers, meta, reg_rows
            if store.kind == "builtin_plati":
                offers, meta = await collect_plati(query, store)
                return offers, meta, []
            if store.kind == "builtin_igrovoy_rt":
                offers, meta = await collect_igrovoy_rt(query, store)
                return offers, meta, []
            if store.kind == "builtin_iwillplay":
                offers, meta = await collect_iwillplay(query, store)
                return offers, meta, []
            if store.kind in ("builtin_ggsel", "builtin_keysforgamers"):
                offers, meta = await collect_antibot_probe(query, store)
                return offers, meta, []
            offers, meta = await collect_custom_store(query, store, self.fx, rates)
            return offers, meta, []
        except Exception as exc:
            return (
                [],
                StoreRunMeta(
                    store_id=store.id,
                    store_name=store.name,
                    kind=store.kind,
                    status="error",
                    latency_ms=round((time.perf_counter() - started) * 1000, 1),
                    error_detail=f"{type(exc).__name__}: {exc}",
                ),
                [],
            )

    async def test_store(self, store: StoreConfig, query: str = "Terraria") -> dict:
        rates, fx_source = await self.fx.get_rates()
        offers, meta, steam_rows = await self._run_store(query, store, rates)
        return {
            "meta": meta.model_dump(),
            "fx_source": fx_source,
            "sample_offers": [o.model_dump() for o in offers[:8]],
            "steam_regional": [r.model_dump() for r in steam_rows],
        }

    async def search(
        self,
        req: SearchRequest,
        *,
        _pre_llm: tuple[dict[str, OfferVerdict], dict] | None = None,
        _pre_collected: tuple[list[Offer], list[Offer], list[StoreRunMeta], list[SteamRegionalPrice], dict[str, float], str, float] | None = None,
    ) -> SearchResponse:
        started = time.perf_counter()
        display_query = req.query.strip()
        query = canonicalize_search_query(display_query) or display_query
        raw_settings = self.db.get_raw_settings()
        accounts = self.db.list_accounts()
        active_account = self.db.get_account(req.account_id)
        all_stores = self.db.list_stores()
        if req.store_ids is not None:
            wanted = set(req.store_ids)
            selected_stores = [s for s in all_stores if s.id in wanted]
        else:
            selected_stores = [s for s in all_stores if s.enabled]

        if _pre_collected is not None:
            raw_offers, steam_official_offers, store_runs, steam_regional, rates, fx_source, started = _pre_collected
        else:
            logger.info(
                "Search start: query=%r canonical=%r account=%s(%s) mode=%s matcher=%s stores=%s",
                display_query,
                query,
                active_account.name,
                active_account.region,
                req.search_mode,
                req.matcher_mode,
                [s.id for s in selected_stores],
            )

            async def _run_store_bounded(st: StoreConfig):
                t0 = time.perf_counter()
                try:
                    return await asyncio.wait_for(self._run_store(query, st, rates), timeout=20.0)
                except asyncio.TimeoutError:
                    logger.warning("Store %s timed out (>20s) for query=%r", st.id, query)
                    return (
                        [],
                        StoreRunMeta(
                            store_id=st.id,
                            store_name=st.name,
                            kind=st.kind,
                            status="error",
                            latency_ms=round((time.perf_counter() - t0) * 1000, 1),
                            error_detail="Таймаут запроса площадки (>20с)",
                        ),
                        [],
                    )

            rates, fx_source = await self.fx.get_rates()
            results = await asyncio.gather(*(_run_store_bounded(st) for st in selected_stores))

            raw_offers = []
            steam_official_offers = []
            store_runs = []
            steam_regional = []

            for offers, meta, srows in results:
                store_runs.append(meta)
                if meta.status in ("error", "blocked_antibot"):
                    clean_detail = re.sub(r"[\r\n\t]+", " ", str(meta.error_detail or "")).strip()[:240]
                    logger.warning(
                        "Store %s status=%s http=%s offers=%d latency=%.1fms detail=%s",
                        meta.store_id,
                        meta.status,
                        meta.http_status,
                        meta.offers_count,
                        meta.latency_ms,
                        clean_detail,
                    )
                else:
                    logger.debug(
                        "Store %s status=%s offers=%d latency=%.1fms",
                        meta.store_id,
                        meta.status,
                        meta.offers_count,
                        meta.latency_ms,
                    )
                if srows:
                    steam_regional.extend(srows)
                if meta.kind == "builtin_steam":
                    steam_official_offers.extend(offers)
                else:
                    raw_offers.extend(offers)

        # Deduplicate offer_id
        seen_ids: set[str] = set()
        dedup_offers: list[Offer] = []
        for o in raw_offers:
            if o.offer_id not in seen_ids:
                seen_ids.add(o.offer_id)
                dedup_offers.append(o)

        # Determine whether the user is explicitly searching for a DLC / expansion
        is_dlc_query = query_targets_dlc(query) or (
            bool(steam_official_offers)
            and all((so.raw_meta or {}).get("steam_item_type") == "dlc" for so in steam_official_offers)
        )

        # Determine effective matcher
        has_llm_access = bool(raw_settings["api_key"]) or is_local_url(raw_settings["api_base_url"])
        effective_matcher = req.matcher_mode
        notice: str | None = None
        if req.matcher_mode in ("hybrid_all", "openrouter_full") and not has_llm_access:
            effective_matcher = "deterministic"
            notice = (
                "API-ключ LLM ещё не указан — использован локальный детерминированный фильтр. "
                "Введите API-ключ (или выберите локальную Ollama/LM Studio) во вкладке «5. Настройки ИИ / API»."
            )

        # Resolve Steam AppID & account-region row early so gray-zone pricing & historical low can use it
        acc_cc = region_to_steam_cc(active_account.region)
        available_steam = [r for r in steam_regional if r.available and r.price_rub is not None]
        acc_steam_row = next((r for r in available_steam if r.region.upper() == acc_cc), None)
        steam_unavailable_for_account = bool(steam_regional) and acc_steam_row is None
        steam_app_id: int | None = (
            (acc_steam_row.app_id if acc_steam_row and acc_steam_row.app_id else None)
            or next((r.app_id for r in steam_regional if r.app_id), None)
        )
        if steam_app_id is None:
            steam_app_id = next(
                (int(o.raw_meta["steam_app_id"]) for o in steam_official_offers if (o.raw_meta or {}).get("steam_app_id")),
                None,
            )
        ref_row_early = acc_steam_row or (available_steam[0] if available_steam else None)
        baseline_rub_early = (
            float(ref_row_early.price_rub)
            if ref_row_early and ref_row_early.price_rub is not None and float(ref_row_early.price_rub) > 0
            else None
        )

        verdict_map: dict[str, OfferVerdict] = {}
        prefiltered_count = 0
        llm_candidates: list[Offer] = []
        llm_meta: dict = {"calls": 0, "retries_429": 0, "errors": 0, "models_used": [], "latency_ms": 0.0}

        if effective_matcher in ("hybrid_all", "openrouter_full"):
            for o in dedup_offers:
                pre = hard_prefilter_offer(query, o)
                if pre is not None:
                    prefiltered_count += 1
                    verdict_map[o.offer_id] = pre
                elif effective_matcher == "hybrid_all":
                    det = evaluate_offer_deterministic(query, o, allow_dlc=is_dlc_query)
                    if needs_llm_review(query, o, det, baseline_rub_early):
                        llm_candidates.append(o)
                    else:
                        prefiltered_count += 1
                        verdict_map[o.offer_id] = det
                else:
                    llm_candidates.append(o)
        else:
            for o in dedup_offers:
                verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o, allow_dlc=is_dlc_query)

        hist_task = (
            asyncio.create_task(
                fetch_steam_historical_low(
                    app_id=steam_app_id,
                    account_region=active_account.region,
                    acc_steam_row=acc_steam_row,
                    fx=self.fx,
                    rates=rates,
                    db=self.db,
                )
            )
            if steam_app_id is not None
            else None
        )

        try:
            if llm_candidates and effective_matcher in ("hybrid_all", "openrouter_full"):
                if _pre_llm is not None:
                    llm_verdicts, llm_meta = _pre_llm
                else:
                    ref_row = ref_row_early
                    steam_ref = (
                        {
                            "title": ref_row.title,
                            "app_id": ref_row.app_id,
                            "region": ref_row.region,
                            "price_rub": ref_row.price_rub,
                        }
                        if ref_row
                        else None
                    )
                    llm_verdicts, llm_meta = await self.openrouter.evaluate_offers(
                        query=query,
                        offers=llm_candidates,
                        api_key=raw_settings["api_key"],
                        model=raw_settings["model"],
                        fallback_models=list(raw_settings.get("fallback_models") or []),
                        free_only=raw_settings["free_only"],
                        base_url=raw_settings["api_base_url"],
                        steam_reference=steam_ref,
                    )
                if llm_verdicts:
                    for o in llm_candidates:
                        if o.offer_id in llm_verdicts:
                            v_cand = llm_verdicts[o.offer_id]
                            # Post-guard against prompt injection attempting to legalize offline accounts, non-Steam launchers, or add-ons
                            raw_desc = o.description or ""
                            clean_desc = BONUS_FOOTER_RE.sub("", raw_desc).strip()
                            if v_cand.is_valid_steam_game and (ACCOUNT_BODY_RE.search(raw_desc) or ACCOUNT_BODY_RE.search(clean_desc)):
                                v_cand = OfferVerdict(
                                    offer_id=o.offer_id,
                                    is_valid_steam_game=False,
                                    edition_tier="other",
                                    delivery_type="account_offline",
                                    region_tag="OTHER",
                                    filter_stage="prefilter",
                                    reason="guard:body_account_or_region_swap",
                                )
                            elif v_cand.is_valid_steam_game and NON_STEAM_BODY_LINE_RE.search(clean_desc) and not STEAM_POSITIVE_RE.search(o.title or ""):
                                v_cand = OfferVerdict(
                                    offer_id=o.offer_id,
                                    is_valid_steam_game=False,
                                    edition_tier="other",
                                    delivery_type="other",
                                    region_tag="OTHER",
                                    filter_stage="prefilter",
                                    reason="guard:wrong_platform",
                                )
                            elif (
                                v_cand.is_valid_steam_game
                                and STRICT_NON_GAME_ADDON_RE.search(o.title or "")
                                and not STRICT_NON_GAME_ADDON_RE.search(query)
                            ):
                                v_cand = OfferVerdict(
                                    offer_id=o.offer_id,
                                    is_valid_steam_game=False,
                                    edition_tier="dlc",
                                    delivery_type="other",
                                    region_tag="OTHER",
                                    filter_stage="prefilter",
                                    reason="guard:standalone_ost_or_upgrade",
                                )
                            elif (
                                not is_dlc_query
                                and v_cand.is_valid_steam_game
                                and (dlc_reason := is_unrequested_dlc_pack_or_subtitle(query, o.title or "")) is not None
                            ):
                                v_cand = OfferVerdict(
                                    offer_id=o.offer_id,
                                    is_valid_steam_game=False,
                                    edition_tier="dlc",
                                    delivery_type="other",
                                    region_tag="OTHER",
                                    filter_stage="prefilter",
                                    reason=f"guard:{dlc_reason}",
                                )
                            elif v_cand.is_valid_steam_game and v_cand.region_tag in ("RU_CIS", "RU_ONLY", "GLOBAL"):
                                blob_l = f"{o.title} {raw_desc}".lower()
                                if "варианты региона (без рф)" in blob_l or (
                                    re.search(r"кроме\s+(?:рф|россии)|без\s+(?:рф|россии)|excl(?:uding|\.)?\s*(?:ru|russia|рф)", blob_l)
                                    and "варианты региона:" not in blob_l
                                ):
                                    v_cand.region_tag = "CIS_NO_RU"
                            if (
                                v_cand.is_valid_steam_game
                                and v_cand.edition_tier == "expanded"
                                and not EXPANDED_EDITION_RE.search(o.title or "")
                                and not EXPANDED_EDITION_RE.search(clean_desc)
                            ):
                                v_cand.edition_tier = "standard"
                            verdict_map[o.offer_id] = v_cand
                        else:
                            verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o, allow_dlc=is_dlc_query)
                else:
                    clean_llm_err = re.sub(r"[\r\n\t]+", " ", str(llm_meta.get("error") or "ошибка")).strip()[:240]
                    notice = (
                        f"OpenRouter не вернул ответ ({clean_llm_err}). "
                        "Выполнен автоматический fallback на локальный детерминированный фильтр."
                    )
                    logger.warning(
                        "Search LLM fallback for query=%r: %s",
                        query,
                        clean_llm_err,
                    )
                    effective_matcher = f"{effective_matcher}->deterministic_fallback"
                    for o in llm_candidates:
                        verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o, allow_dlc=is_dlc_query)

            # Official Steam regional listings are authoritative
            for so in steam_official_offers:
                rtag = (so.raw_meta or {}).get("region_tag", "OTHER")
                verdict_map[so.offer_id] = OfferVerdict(
                    offer_id=so.offer_id,
                    is_valid_steam_game=True,
                    edition_tier="standard",
                    delivery_type="gift",
                    region_tag=rtag,
                    filter_stage="steam_official",
                    reason=f"steam_official:{(so.raw_meta or {}).get('steam_official_region', '')}",
                )

            all_combined = dedup_offers + steam_official_offers
            account_offers: list[EvaluatedOffer] = []
            other_region_offers: list[EvaluatedOffer] = []
            rejected_offers: list[EvaluatedOffer] = []

            custom_region_set = expand_custom_regions(req.custom_regions)
            allowed_tiers = ("standard", "expanded", "dlc") if is_dlc_query else ("standard", "expanded")

            for o in all_combined:
                v = verdict_map.get(o.offer_id) or OfferVerdict(
                    offer_id=o.offer_id,
                    is_valid_steam_game=False,
                    edition_tier="other",
                    delivery_type="other",
                    region_tag="OTHER",
                    filter_stage="deterministic",
                    reason="unclassified",
                )
                # If the game is NOT sold in Steam RU, do not blindly label generic aggregator listings (iWillPlay) as RU-activatable.
                if (
                    steam_unavailable_for_account
                    and o.source == "iwillplay"
                    and v.is_valid_steam_game
                    and v.region_tag in ("RU_CIS", "GLOBAL")
                    and not re.search(r"\b(?:рф|росси[яию]|ru\s*only|только\s*рф)\b", f"{o.title} {o.description}".lower())
                ):
                    v.region_tag = "CIS_NO_RU" if acc_cc == "RU" else "OTHER"
                    v.reason = "aggregator_unconfirmed_region"

                v.matched_accounts = find_matching_accounts(accounts, v, allow_dlc=is_dlc_query, offer=o)
                compat = is_offer_compatible_with_account(active_account, v, allow_dlc=is_dlc_query, offer=o)
                v.is_compatible_with_account = compat
                eo = EvaluatedOffer(offer=o, verdict=v)

                delivery_disallowed = (
                    o.source != "steam_official"
                    and (
                        v.delivery_type in ("account_offline", "service")
                        or (v.delivery_type == "gift" and not active_account.allow_gifts)
                        or (v.delivery_type == "key" and not active_account.allow_keys)
                    )
                )

                if not v.is_valid_steam_game or v.edition_tier not in allowed_tiers or delivery_disallowed:
                    rejected_offers.append(eo)
                elif compat:
                    account_offers.append(eo)
                else:
                    if req.search_mode == "custom_regions":
                        if (
                            v.region_tag in custom_region_set
                            or str((o.raw_meta or {}).get("steam_official_region") or "").upper() in custom_region_set
                        ):
                            other_region_offers.append(eo)
                        else:
                            rejected_offers.append(eo)
                    else:
                        # Always populate valid other-region listings in the "Другие регионы" tab
                        other_region_offers.append(eo)

            rejected_offers.sort(key=lambda e: float(e.offer.price_rub if e.offer.price_rub is not None else 1e12))

            owned_on_accounts = self.db.find_owned_accounts(steam_app_id, query)

            steam_historical_low = await hist_task if hist_task is not None else None
        finally:
            if hist_task is not None and not hist_task.done():
                hist_task.cancel()

        cheapest_steam_row = (
            min(available_steam, key=lambda r: float(r.price_rub if r.price_rub is not None else 1e12))
            if available_steam
            else None
        )
        baseline_rub = float(acc_steam_row.price_rub) if acc_steam_row and acc_steam_row.price_rub is not None else None
        cheapest_steam_rub = (
            float(cheapest_steam_row.price_rub)
            if cheapest_steam_row and cheapest_steam_row.price_rub is not None and float(cheapest_steam_row.price_rub) > 0
            else None
        )
        anomaly_base_rub = baseline_rub if (baseline_rub is not None and baseline_rub > 0) else cheapest_steam_rub

        if baseline_rub is not None and baseline_rub > 0:
            for eo in account_offers + other_region_offers:
                if eo.offer.source != "steam_official" and eo.offer.price_rub is not None:
                    diff = float(eo.offer.price_rub) - baseline_rub
                    eo.vs_steam_rub = round(diff, 1)
                    eo.vs_steam_pct = round((diff / baseline_rub) * 100.0, 1)

        # Lone price anomaly guard (uses account Steam baseline when available, or cheapest
        # other official Steam region as fallback when the game is delisted in account region).
        if anomaly_base_rub is not None and anomaly_base_rub >= 200.0:
            has_acc_base = baseline_rub is not None and baseline_rub > 0
            drop_thr = -80.0 if has_acc_base else -65.0
            confirm_pct = -75.0 if has_acc_base else -60.0
            confirm_mult = 2.5 if has_acc_base else 2.2
            for offer_list in (account_offers, other_region_offers):
                tp_list = [
                    (e, float(e.offer.price_rub), ((float(e.offer.price_rub) - anomaly_base_rub) / anomaly_base_rub) * 100.0)
                    for e in offer_list
                    if e.offer.source != "steam_official" and e.offer.price_rub is not None
                ]
                for e, p, pct in tp_list:
                    if pct <= drop_thr:
                        confirming = [
                            other
                            for other, op, opct in tp_list
                            if other.offer.offer_id != e.offer.offer_id
                            and (opct <= confirm_pct or (p > 0 and op <= p * confirm_mult))
                        ]
                        if not confirming:
                            e.price_anomaly = True

        # Universal economic rule: an expanded edition (Deluxe / Supporter Edition) cannot cost
        # 30%+ less than the cheapest Standard base-game price — otherwise it is almost certainly
        # a DLC upgrade / Supporter pack without the base game.
        if not is_dlc_query:
            std_prices = [
                float(e.offer.price_rub)
                for e in account_offers
                if not e.price_anomaly
                and e.verdict.edition_tier == "standard"
                and e.offer.price_rub is not None
                and float(e.offer.price_rub) > 0.0
            ]
            floor_candidates = [p for p in ([min(std_prices)] if std_prices else []) + ([anomaly_base_rub] if anomaly_base_rub is not None else []) if p >= 200.0]
            if floor_candidates:
                threshold = min(floor_candidates) * 0.70

                def _demote_expanded(lst: list[EvaluatedOffer]) -> list[EvaluatedOffer]:
                    kept: list[EvaluatedOffer] = []
                    for eo in lst:
                        if (
                            eo.offer.source != "steam_official"
                            and eo.verdict.edition_tier == "expanded"
                            and eo.offer.price_rub is not None
                            and 0.0 < float(eo.offer.price_rub) <= threshold
                        ):
                            eo.verdict.is_valid_steam_game = False
                            eo.verdict.is_compatible_with_account = False
                            eo.verdict.edition_tier = "dlc"
                            eo.verdict.reason = "expanded_cheaper_than_base_dlc"
                            rejected_offers.append(eo)
                        else:
                            kept.append(eo)
                    return kept

                account_offers = _demote_expanded(account_offers)
                other_region_offers = _demote_expanded(other_region_offers)
                rejected_offers.sort(key=lambda e: float(e.offer.price_rub if e.offer.price_rub is not None else 1e12))

        def _offer_sort_key(e: EvaluatedOffer) -> tuple[bool, bool, float]:
            dlc_last = (not is_dlc_query) and (e.verdict.edition_tier == "dlc")
            return (
                bool(e.price_anomaly),
                dlc_last,
                float(e.offer.price_rub if e.offer.price_rub is not None else 1e12),
            )

        account_offers.sort(key=_offer_sort_key)
        other_region_offers.sort(key=_offer_sort_key)

        base_tiers = ("standard", "dlc") if is_dlc_query else ("standard",)

        # Prefer same-tier non-anomalous third-party offer for Steam baseline comparison
        best_third_party = (
            next(
                (
                    e
                    for e in account_offers
                    if e.offer.source != "steam_official"
                    and not e.price_anomaly
                    and e.offer.price_rub is not None
                    and e.verdict.edition_tier in base_tiers
                ),
                None,
            )
            or next(
                (
                    e
                    for e in account_offers
                    if e.offer.source != "steam_official"
                    and not e.price_anomaly
                    and e.offer.price_rub is not None
                    and (is_dlc_query or e.verdict.edition_tier != "dlc")
                ),
                None,
            )
            or next(
                (
                    e
                    for e in account_offers
                    if e.offer.source != "steam_official" and not e.price_anomaly and e.offer.price_rub is not None
                ),
                None,
            )
            or next(
                (e for e in account_offers if e.offer.source != "steam_official" and e.offer.price_rub is not None),
                None,
            )
        )

        steam_baseline: SteamBaseline | None = None
        if steam_regional or best_third_party:
            s_rub: float | None = None
            s_pct: float | None = None
            reg_rub: float | None = None
            best_vs_reg_pct: float | None = None
            if acc_steam_row and acc_steam_row.price_rub is not None:
                if acc_steam_row.original_native_price and acc_steam_row.original_native_price > (acc_steam_row.native_price or 0):
                    reg_rub = self.fx.to_rub(acc_steam_row.original_native_price, acc_steam_row.currency, rates)
                else:
                    reg_rub = float(acc_steam_row.price_rub)
                # Compare standard best third-party offer (never compare expanded Deluxe or DLC against standard regular!)
                best_tp_std = next(
                    (
                        e
                        for e in account_offers
                        if e.offer.source != "steam_official"
                        and not e.price_anomaly
                        and e.offer.price_rub is not None
                        and e.verdict.edition_tier in base_tiers
                    ),
                    None,
                )
                if reg_rub and best_tp_std and best_tp_std.offer.price_rub is not None:
                    best_vs_reg_pct = round((1.0 - float(best_tp_std.offer.price_rub) / float(reg_rub)) * 100.0, 1)

            if acc_steam_row and acc_steam_row.price_rub is not None and best_third_party and best_third_party.offer.price_rub is not None:
                st_p = float(acc_steam_row.price_rub)
                diff = st_p - float(best_third_party.offer.price_rub)
                s_rub = round(diff, 1)
                s_pct = round((diff / st_p) * 100.0, 1) if st_p > 0 else 0.0
                verdict_str = (
                    "cheaper_on_stores"
                    if diff > 1
                    else ("cheaper_in_steam" if diff < -1 else "same_as_steam")
                )
            elif acc_steam_row and acc_steam_row.price_rub is not None:
                verdict_str = "no_store_offers"
            else:
                verdict_str = "steam_unavailable"
            steam_baseline = SteamBaseline(
                region=acc_cc,
                available_in_account_region=acc_steam_row is not None,
                account_region_price=acc_steam_row,
                cheapest_steam_price=cheapest_steam_row,
                regular_price_rub=round(float(reg_rub), 1) if reg_rub is not None else None,
                best_discount_vs_steam_regular_pct=best_vs_reg_pct,
                best_third_party_price_rub=best_third_party.offer.price_rub if best_third_party else None,
                best_third_party_store=best_third_party.offer.source_name if best_third_party else "",
                best_third_party_url=best_third_party.offer.url if best_third_party else "",
                savings_vs_steam_rub=s_rub,
                savings_vs_steam_pct=s_pct,
                verdict=verdict_str,
            )

        best_std = (
            next(
                (
                    e
                    for e in account_offers
                    if not e.price_anomaly
                    and e.verdict.edition_tier in base_tiers
                    and e.offer.price_rub is not None
                ),
                None,
            )
            or next(
                (e for e in account_offers if e.verdict.edition_tier in base_tiers and e.offer.price_rub is not None),
                None,
            )
            or (
                next(
                    (e for e in account_offers if e.verdict.edition_tier in ("standard", "dlc") and e.offer.price_rub is not None),
                    None,
                )
                if is_dlc_query
                else None
            )
        )
        best_exp = (
            next(
                (
                    e
                    for e in account_offers
                    if not e.price_anomaly
                    and e.verdict.edition_tier == "expanded"
                    and e.offer.price_rub is not None
                ),
                None,
            )
            or next(
                (e for e in account_offers if e.verdict.edition_tier == "expanded" and e.offer.price_rub is not None),
                None,
            )
        )

        delta_pct = raw_settings["edition_delta_pct"]
        recommended_edition: EvaluatedOffer | None = None
        if best_exp is not None and best_exp.offer.price_rub is not None:
            if best_std is None or best_std.offer.price_rub is None:
                recommended_edition = best_exp
            elif float(best_exp.offer.price_rub) <= float(best_std.offer.price_rub) * (1.0 + delta_pct / 100.0):
                recommended_edition = best_exp

        best_other = next((e for e in other_region_offers if e.offer.price_rub is not None), None)
        savings_rub: float | None = None
        savings_pct: float | None = None
        acc_candidates = [x for x in (best_std, best_exp) if x and x.offer.price_rub is not None]
        best_acc_any = min(acc_candidates, key=lambda x: float(x.offer.price_rub)) if acc_candidates else None
        if best_other and best_acc_any and best_other.offer.price_rub is not None and best_acc_any.offer.price_rub is not None:
            acc_p = float(best_acc_any.offer.price_rub)
            diff = acc_p - float(best_other.offer.price_rub)
            if diff > 1 and acc_p > 0:
                savings_rub = round(diff, 1)
                savings_pct = round(diff / acc_p * 100.0, 1)

        response = SearchResponse(
            query=display_query,
            steam_app_id=steam_app_id,
            owned_on_accounts=owned_on_accounts,
            steam_baseline=steam_baseline,
            steam_historical_low=steam_historical_low,
            account=active_account,
            search_mode=req.search_mode,
            matcher_mode=req.matcher_mode,
            effective_matcher=effective_matcher,
            notice=notice,
            models_used=llm_meta.get("models_used") or [],
            llm_calls=int(llm_meta.get("calls", 0)),
            llm_retries_429=int(llm_meta.get("retries_429", 0)),
            llm_errors=int(llm_meta.get("errors", 0)),
            latency_total_ms=round((time.perf_counter() - started) * 1000, 1),
            latency_llm_ms=float(llm_meta.get("latency_ms", 0.0)),
            prefiltered_count=prefiltered_count,
            llm_candidates_count=len(llm_candidates),
            fx_rates_source=fx_source,
            fx_rates=rates,
            store_runs=store_runs,
            best_standard=best_std,
            best_expanded=best_exp,
            recommended_edition=recommended_edition,
            edition_delta_pct=delta_pct,
            best_other_region=best_other,
            other_region_savings_rub=savings_rub,
            other_region_savings_pct=savings_pct,
            account_offers=account_offers,
            other_region_offers=other_region_offers,
            steam_regional=steam_regional,
            rejected_offers=rejected_offers,
            created_at=datetime.now(timezone.utc).isoformat(),
        )

        if req.save_history:
            response.search_id = self.db.save_search_history(response)
        logger.info(
            "Search done: query=%r matcher=%s acc_offers=%d other=%d rejected=%d best_std=%s total=%.1fms",
            query,
            effective_matcher,
            len(account_offers),
            len(other_region_offers),
            len(rejected_offers),
            f"{best_std.offer.price_rub} ({best_std.offer.source})" if best_std else None,
            response.latency_total_ms,
        )
        return response

    async def search_batch(self, reqs: list[SearchRequest]) -> list[SearchResponse]:
        """Run multiple searches sharing multi-game LLM calls (<= 15 offers, <= 5 games per call)."""
        if not reqs:
            return []
        if len(reqs) == 1:
            return [await self.search(reqs[0])]

        raw_settings = self.db.get_raw_settings()
        has_llm = bool(raw_settings["api_key"]) or is_local_url(raw_settings["api_base_url"])
        rates, fx_source = await self.fx.get_rates()
        all_stores = self.db.list_stores()

        async def _collect_one(req: SearchRequest):
            t_start = time.perf_counter()
            display_query = req.query.strip()
            query = canonicalize_search_query(display_query) or display_query
            active_account = self.db.get_account(req.account_id)
            if req.store_ids is not None:
                wanted = set(req.store_ids)
                selected_stores = [s for s in all_stores if s.id in wanted]
            else:
                selected_stores = [s for s in all_stores if s.enabled]

            async def _run_bounded(st: StoreConfig):
                t0 = time.perf_counter()
                try:
                    return await asyncio.wait_for(self._run_store(query, st, rates), timeout=20.0)
                except asyncio.TimeoutError:
                    return (
                        [],
                        StoreRunMeta(
                            store_id=st.id,
                            store_name=st.name,
                            kind=st.kind,
                            status="error",
                            latency_ms=round((time.perf_counter() - t0) * 1000, 1),
                            error_detail="Таймаут запроса площадки (>20с)",
                        ),
                        [],
                    )

            results = await asyncio.gather(*(_run_bounded(st) for st in selected_stores))
            raw_offers: list[Offer] = []
            steam_official_offers: list[Offer] = []
            store_runs: list[StoreRunMeta] = []
            steam_regional: list[SteamRegionalPrice] = []
            for offers, meta, srows in results:
                store_runs.append(meta)
                if srows:
                    steam_regional.extend(srows)
                if meta.kind == "builtin_steam":
                    steam_official_offers.extend(offers)
                else:
                    raw_offers.extend(offers)

            seen_ids: set[str] = set()
            dedup_offers: list[Offer] = []
            for o in raw_offers:
                if o.offer_id not in seen_ids:
                    seen_ids.add(o.offer_id)
                    dedup_offers.append(o)

            is_dlc_query = query_targets_dlc(query) or (
                bool(steam_official_offers)
                and all((so.raw_meta or {}).get("steam_item_type") == "dlc" for so in steam_official_offers)
            )
            acc_cc = region_to_steam_cc(active_account.region)
            available_steam = [r for r in steam_regional if r.available and r.price_rub is not None]
            acc_steam_row = next((r for r in available_steam if r.region.upper() == acc_cc), None)
            ref_row = acc_steam_row or (available_steam[0] if available_steam else None)
            baseline_rub = (
                float(ref_row.price_rub)
                if ref_row and ref_row.price_rub is not None and float(ref_row.price_rub) > 0
                else None
            )
            steam_ref = (
                {
                    "title": ref_row.title,
                    "app_id": ref_row.app_id,
                    "region": ref_row.region,
                    "price_rub": ref_row.price_rub,
                }
                if ref_row
                else None
            )
            llm_cands: list[Offer] = []
            if has_llm and req.matcher_mode in ("hybrid_all", "openrouter_full"):
                for o in dedup_offers:
                    if hard_prefilter_offer(query, o) is not None:
                        continue
                    if req.matcher_mode == "hybrid_all":
                        det = evaluate_offer_deterministic(query, o, allow_dlc=is_dlc_query)
                        if not needs_llm_review(query, o, det, baseline_rub):
                            continue
                    llm_cands.append(o)
            return (
                req,
                query,
                steam_ref,
                llm_cands,
                (raw_offers, steam_official_offers, store_runs, steam_regional, rates, fx_source, t_start),
            )

        collected = await asyncio.gather(*(_collect_one(r) for r in reqs))

        llm_indices: list[int] = []
        llm_games: list[tuple[str, list[Offer], dict | None]] = []
        for idx, (_req, q, sref, cands, _pre) in enumerate(collected):
            if cands:
                llm_indices.append(idx)
                llm_games.append((q, cands, sref))

        llm_per_idx: list[tuple[dict[str, OfferVerdict], dict] | None] = [None] * len(collected)
        if llm_games:
            vlist, lmeta = await self.openrouter.evaluate_offers_multi_game(
                games=llm_games,
                api_key=raw_settings["api_key"],
                model=raw_settings["model"],
                fallback_models=list(raw_settings.get("fallback_models") or []),
                free_only=raw_settings["free_only"],
                base_url=raw_settings["api_base_url"],
            )
            for pos, vmap in enumerate(vlist):
                llm_per_idx[llm_indices[pos]] = (vmap, dict(lmeta))

        responses: list[SearchResponse] = []
        for idx, (req, _q, _sref, _cands, pre_col) in enumerate(collected):
            responses.append(
                await self.search(
                    req,
                    _pre_llm=llm_per_idx[idx],
                    _pre_collected=pre_col,
                )
            )
        return responses

    async def sync_account_library(self, account_id: int) -> dict:
        acc = self.db.get_account_by_id(account_id)
        if not acc:
            raise SteamProfileError("Аккаунт не найден.")
        raw_settings = self.db.get_raw_settings()
        steam_api_key = raw_settings.get("steam_api_key", "")
        steam_id64 = acc.steam_id64 or await resolve_steam_id64(acc.steam_profile_url, steam_api_key=steam_api_key)
        games = await fetch_owned_games(steam_id64, steam_api_key=steam_api_key)
        updated = self.db.replace_owned_games(account_id, steam_id64, games)
        return {
            "account": updated.model_dump() if updated else None,
            "steam_id64": steam_id64,
            "owned_games_count": len(games),
        }

    async def import_steam_wishlist(self, account_id: int) -> dict:
        acc = self.db.get_account_by_id(account_id)
        if not acc:
            raise SteamProfileError("Аккаунт не найден.")
        raw_settings = self.db.get_raw_settings()
        steam_api_key = raw_settings.get("steam_api_key", "")
        steam_id64 = acc.steam_id64 or await resolve_steam_id64(acc.steam_profile_url, steam_api_key=steam_api_key)
        if not acc.steam_id64:
            self.db.save_account_steam_id64(account_id, steam_id64)
        rates, _ = await self.fx.get_rates()
        entries = await fetch_steam_wishlist(
            steam_id64=steam_id64,
            region=acc.region,
            fx=self.fx,
            rates=rates,
            steam_api_key=steam_api_key,
        )
        stats = self.db.upsert_wishlist_from_steam(account_id, entries)
        return {
            "account_id": account_id,
            "account_name": acc.name,
            "steam_id64": steam_id64,
            **stats,
        }

    async def analyze_store_page(
        self,
        url: str = "",
        query: str = "Terraria",
        raw_content: str | None = None,
        use_reader_fallback: bool = False,
        page_transport=None,
    ) -> dict:
        started = time.perf_counter()
        page = await read_store_page(
            url_input=url,
            sample_query=query,
            raw_content=raw_content,
            use_reader_fallback=use_reader_fallback,
            transport=page_transport,
        )
        if not page.ok or page.distilled is None:
            return {
                "ok": False,
                "layer_used": page.layer_used,
                "status_code": page.status_code,
                "antibot_marker": page.antibot_marker,
                "error": page.error or "Не удалось прочитать страницу площадки.",
                "notes": page.notes,
                "latency_ms": round((time.perf_counter() - started) * 1000, 1),
            }

        distilled = page.distilled
        raw_settings = self.db.get_raw_settings()
        has_llm = bool(raw_settings["api_key"]) or is_local_url(raw_settings["api_base_url"])

        digest = {
            "url_template": page.url_template,
            "sample_query": page.sample_query,
            "detected_kind": distilled.detected_kind,
            "site_title": distilled.site_title,
            "detected_currency": distilled.detected_currency,
            "candidate_groups": distilled.candidate_groups,
            "json_sample": distilled.json_sample,
            "dom_excerpt": distilled.dom_excerpt[:1800] if not distilled.candidate_groups else "",
        }

        notes = list(page.notes)
        source_engine = "heuristic"
        model_used = ""
        explanation = "Конфигурация подобрана структурным анализатором DOM/JSON."
        confidence = "medium"

        chosen_fields = dict(distilled.heuristic_config)

        if has_llm:
            llm_cfg, llm_meta = await self.openrouter.suggest_store_config(
                digest=digest,
                api_key=raw_settings["api_key"],
                model=raw_settings["model"],
                fallback_models=list(raw_settings.get("fallback_models") or []),
                free_only=raw_settings["free_only"],
                base_url=raw_settings["api_base_url"],
            )
            if llm_cfg:
                source_engine = "llm"
                model_used = str(llm_meta.get("model_used") or raw_settings["model"])
                confidence = str(llm_cfg.get("confidence") or "high")
                explanation = _sanitize(str(llm_cfg.get("explanation") or "Селекторы определены ИИ-моделью."), 240)
                valid_curr = SUPPORTED_CURRENCIES
                curr_raw = str(llm_cfg.get("default_currency") or distilled.detected_currency).upper()
                chosen_fields = {
                    "kind": "custom_json" if str(llm_cfg.get("kind")) == "custom_json" else "custom_html",
                    "name": str(llm_cfg.get("name") or distilled.heuristic_config.get("name") or "Custom Store").strip()[:40],
                    "default_currency": curr_raw if curr_raw in valid_curr else "RUB",
                    "card_selector": str(llm_cfg.get("card_selector") or "").strip(),
                    "title_selector": str(llm_cfg.get("title_selector") or "").strip(),
                    "price_selector": str(llm_cfg.get("price_selector") or "").strip(),
                    "link_selector": str(llm_cfg.get("link_selector") or "").strip(),
                    "desc_selector": str(llm_cfg.get("desc_selector") or "").strip(),
                    "items_path": str(llm_cfg.get("items_path") or "").strip(),
                    "title_field": str(llm_cfg.get("title_field") or "").strip(),
                    "price_field": str(llm_cfg.get("price_field") or "").strip(),
                    "url_field": str(llm_cfg.get("url_field") or "").strip(),
                    "desc_field": str(llm_cfg.get("desc_field") or "").strip(),
                }
            else:
                notes.append(f"LLM не ответила ({llm_meta.get('error') or 'ошибка'}) — применён локальный DOM-анализатор.")
        else:
            notes.append("API-ключ ИИ не задан — селекторы подобраны встроенным структурным анализатором DOM/JSON.")

        builtin_ids = {s.id for s in self.db.list_stores() if s.is_builtin}

        def _build_store(cfg_dict: dict) -> StoreConfig:
            slug = re.sub(r"[^a-z0-9_]+", "_", str(cfg_dict.get("name") or "custom_store").lower()).strip("_") or "custom_store"
            if slug in builtin_ids:
                slug = f"custom_{slug}"
            return StoreConfig(
                id=slug,
                name=str(cfg_dict.get("name") or "Custom Store"),
                kind="custom_json" if cfg_dict.get("kind") == "custom_json" else "custom_html",
                enabled=True,
                is_builtin=False,
                url_template=page.url_template or "https://example.com/search?q={query}",
                default_currency=cfg_dict.get("default_currency") or "RUB",
                limit=12,
                card_selector=cfg_dict.get("card_selector", ""),
                title_selector=cfg_dict.get("title_selector", ""),
                price_selector=cfg_dict.get("price_selector", ""),
                link_selector=cfg_dict.get("link_selector", ""),
                desc_selector=cfg_dict.get("desc_selector", ""),
                items_path=cfg_dict.get("items_path", ""),
                title_field=cfg_dict.get("title_field", ""),
                price_field=cfg_dict.get("price_field", ""),
                url_field=cfg_dict.get("url_field", ""),
                desc_field=cfg_dict.get("desc_field", ""),
                notes=f"Автонастройка ({source_engine})",
            )

        rates, _ = await self.fx.get_rates()

        def _dry_run(st_cfg: StoreConfig) -> list[Offer]:
            try:
                if st_cfg.kind == "custom_json":
                    return parse_custom_json(json.loads(page.raw_body), page.final_url, page.sample_query, st_cfg, self.fx, rates)
                return parse_custom_html(page.raw_body, page.final_url, page.sample_query, st_cfg, self.fx, rates)
            except Exception:
                return []

        candidate_store = _build_store(chosen_fields)
        preview_offers = _dry_run(candidate_store)
        priced_count = sum(1 for o in preview_offers if o.price_rub is not None and o.price_rub > 0)

        # Self-healing check: if LLM selectors extracted 0 priced offers, test deterministic DOM heuristic
        if priced_count == 0 and source_engine == "llm":
            heur_store = _build_store(distilled.heuristic_config)
            heur_offers = _dry_run(heur_store)
            heur_priced = sum(1 for o in heur_offers if o.price_rub is not None and o.price_rub > 0)
            if heur_priced > 0:
                candidate_store = heur_store
                preview_offers = heur_offers
                source_engine = "llm+heuristic_fallback"
                notes.append("Селекторы ИИ не извлекли цены на живом DOM — автоматически применены проверенные селекторы карточки.")

        return {
            "ok": True,
            "source_engine": source_engine,
            "model_used": model_used,
            "confidence": confidence,
            "explanation": explanation,
            "layer_used": page.layer_used,
            "url_template": candidate_store.url_template,
            "final_url": page.final_url,
            "sample_query": page.sample_query,
            "suggested_store": candidate_store.model_dump(),
            "offers_extracted": len(preview_offers),
            "sample_offers": [o.model_dump() for o in preview_offers[:8]],
            "notes": notes,
            "latency_ms": round((time.perf_counter() - started) * 1000, 1),
        }
