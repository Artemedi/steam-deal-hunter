from __future__ import annotations

import asyncio
import time
from datetime import datetime, timezone

from deal_hunter.collectors.builtins import (
    collect_antibot_probe,
    collect_igrovoy_rt,
    collect_iwillplay,
    collect_plati,
)
from deal_hunter.collectors.custom_store import collect_custom_store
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
from deal_hunter.matchers.openrouter import OpenRouterClient, is_local_url
from deal_hunter.matchers.rules import (
    evaluate_offer_deterministic,
    find_matching_accounts,
    hard_prefilter_offer,
    is_offer_compatible_with_account,
)
from deal_hunter.models import (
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


class DealHunterService:
    def __init__(self, db: Database, openrouter: OpenRouterClient | None = None, fx: FxConverter | None = None) -> None:
        self.db = db
        self.openrouter = openrouter or OpenRouterClient()
        self.fx = fx or FxConverter()

    async def _run_store(
        self, query: str, store: StoreConfig, rates: dict[str, float]
    ) -> tuple[list[Offer], StoreRunMeta, list[SteamRegionalPrice]]:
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

    async def test_store(self, store: StoreConfig, query: str = "Terraria") -> dict:
        rates, fx_source = await self.fx.get_rates()
        offers, meta, steam_rows = await self._run_store(query, store, rates)
        return {
            "meta": meta.model_dump(),
            "fx_source": fx_source,
            "sample_offers": [o.model_dump() for o in offers[:8]],
            "steam_regional": [r.model_dump() for r in steam_rows],
        }

    async def search(self, req: SearchRequest) -> SearchResponse:
        started = time.perf_counter()
        query = req.query.strip()
        raw_settings = self.db.get_raw_settings()
        accounts = self.db.list_accounts()
        active_account = self.db.get_account(req.account_id)
        all_stores = self.db.list_stores()
        if req.store_ids is not None:
            wanted = set(req.store_ids)
            selected_stores = [s for s in all_stores if s.id in wanted]
        else:
            selected_stores = [s for s in all_stores if s.enabled]

        rates, fx_source = await self.fx.get_rates()
        results = await asyncio.gather(*(self._run_store(query, st, rates) for st in selected_stores))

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

        # Deduplicate offer_id
        seen_ids: set[str] = set()
        dedup_offers: list[Offer] = []
        for o in raw_offers:
            if o.offer_id not in seen_ids:
                seen_ids.add(o.offer_id)
                dedup_offers.append(o)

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

        verdict_map: dict[str, OfferVerdict] = {}
        prefiltered_count = 0
        llm_candidates: list[Offer] = []
        llm_meta: dict = {"calls": 0, "retries_429": 0, "errors": 0, "models_used": [], "latency_ms": 0.0}

        if effective_matcher == "hybrid_all":
            for o in dedup_offers:
                pre = hard_prefilter_offer(query, o)
                if pre is not None:
                    prefiltered_count += 1
                    verdict_map[o.offer_id] = pre
                else:
                    llm_candidates.append(o)
        elif effective_matcher == "openrouter_full":
            llm_candidates = list(dedup_offers)
        else:
            for o in dedup_offers:
                verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o)

        if llm_candidates and effective_matcher in ("hybrid_all", "openrouter_full"):
            llm_verdicts, llm_meta = await self.openrouter.evaluate_offers(
                query=query,
                offers=llm_candidates,
                api_key=raw_settings["api_key"],
                model=raw_settings["model"],
                fallback_models=raw_settings["fallback_models"],
                free_only=raw_settings["free_only"],
                base_url=raw_settings["api_base_url"],
            )
            if llm_verdicts:
                for o in llm_candidates:
                    if o.offer_id in llm_verdicts:
                        verdict_map[o.offer_id] = llm_verdicts[o.offer_id]
                    else:
                        verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o)
            else:
                # Graceful fallback if OpenRouter fails (e.g. all free models 429)
                notice = (
                    f"OpenRouter не вернул ответ ({llm_meta.get('error') or 'ошибка'}). "
                    "Выполнен автоматический fallback на локальный детерминированный фильтр."
                )
                effective_matcher = f"{effective_matcher}->deterministic_fallback"
                for o in llm_candidates:
                    verdict_map[o.offer_id] = evaluate_offer_deterministic(query, o)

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

        custom_region_set = {r.upper() for r in req.custom_regions if r.strip()}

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
            v.matched_accounts = find_matching_accounts(accounts, v)
            compat = is_offer_compatible_with_account(active_account, v)
            v.is_compatible_with_account = compat
            eo = EvaluatedOffer(offer=o, verdict=v)

            if not v.is_valid_steam_game or v.edition_tier not in ("standard", "expanded"):
                rejected_offers.append(eo)
            elif compat:
                account_offers.append(eo)
            else:
                if req.search_mode == "compare_all":
                    other_region_offers.append(eo)
                elif req.search_mode == "custom_regions" and v.region_tag in custom_region_set:
                    other_region_offers.append(eo)
                else:
                    rejected_offers.append(eo)

        account_offers.sort(key=lambda e: float(e.offer.price_rub if e.offer.price_rub is not None else 1e12))
        other_region_offers.sort(key=lambda e: float(e.offer.price_rub if e.offer.price_rub is not None else 1e12))

        # Resolve Steam AppID and check ownership across all synced Steam accounts
        steam_app_id: int | None = next((r.app_id for r in steam_regional if r.app_id), None)
        if steam_app_id is None:
            steam_app_id = next(
                (int(o.raw_meta["steam_app_id"]) for o in steam_official_offers if (o.raw_meta or {}).get("steam_app_id")),
                None,
            )
        owned_on_accounts = self.db.find_owned_accounts(steam_app_id, query)

        # Compute Steam baseline comparison ("is it actually cheaper than official Steam?")
        acc_cc = region_to_steam_cc(active_account.region)
        available_steam = [r for r in steam_regional if r.available and r.price_rub is not None]
        acc_steam_row = next((r for r in available_steam if r.region.upper() == acc_cc), None)
        cheapest_steam_row = (
            min(available_steam, key=lambda r: float(r.price_rub or 1e12)) if available_steam else None
        )
        baseline_rub = float(acc_steam_row.price_rub) if acc_steam_row and acc_steam_row.price_rub else None

        if baseline_rub and baseline_rub > 0:
            for eo in account_offers + other_region_offers:
                if eo.offer.source != "steam_official" and eo.offer.price_rub is not None:
                    diff = float(eo.offer.price_rub) - baseline_rub
                    eo.vs_steam_rub = round(diff, 1)
                    eo.vs_steam_pct = round((diff / baseline_rub) * 100.0, 1)

        best_third_party = next(
            (e for e in account_offers if e.offer.source != "steam_official" and e.offer.price_rub is not None),
            None,
        )
        steam_baseline: SteamBaseline | None = None
        if steam_regional or best_third_party:
            s_rub: float | None = None
            s_pct: float | None = None
            if acc_steam_row and acc_steam_row.price_rub and best_third_party and best_third_party.offer.price_rub is not None:
                diff = float(acc_steam_row.price_rub) - float(best_third_party.offer.price_rub)
                s_rub = round(diff, 1)
                s_pct = round((diff / float(acc_steam_row.price_rub)) * 100.0, 1)
                verdict_str = "cheaper_on_stores" if diff > 1 else "cheaper_in_steam"
            elif acc_steam_row and acc_steam_row.price_rub:
                verdict_str = "no_store_offers"
            else:
                verdict_str = "steam_unavailable"
            steam_baseline = SteamBaseline(
                region=acc_cc,
                available_in_account_region=acc_steam_row is not None,
                account_region_price=acc_steam_row,
                cheapest_steam_price=cheapest_steam_row,
                best_third_party_price_rub=best_third_party.offer.price_rub if best_third_party else None,
                best_third_party_store=best_third_party.offer.source_name if best_third_party else "",
                best_third_party_url=best_third_party.offer.url if best_third_party else "",
                savings_vs_steam_rub=s_rub,
                savings_vs_steam_pct=s_pct,
                verdict=verdict_str,
            )

        best_std = next((e for e in account_offers if e.verdict.edition_tier == "standard" and e.offer.price_rub), None)
        best_exp = next((e for e in account_offers if e.verdict.edition_tier == "expanded" and e.offer.price_rub), None)

        delta_pct = raw_settings["edition_delta_pct"]
        recommended_edition: EvaluatedOffer | None = None
        if best_exp is not None:
            if best_std is None:
                recommended_edition = best_exp
            elif float(best_exp.offer.price_rub or 0) <= float(best_std.offer.price_rub or 0) * (1.0 + delta_pct / 100.0):
                recommended_edition = best_exp

        best_other = next((e for e in other_region_offers if e.offer.price_rub), None)
        savings_rub: float | None = None
        savings_pct: float | None = None
        best_acc_any = best_std or best_exp
        if best_other and best_acc_any and best_other.offer.price_rub and best_acc_any.offer.price_rub:
            diff = float(best_acc_any.offer.price_rub) - float(best_other.offer.price_rub)
            if diff > 1:
                savings_rub = round(diff, 1)
                savings_pct = round(diff / float(best_acc_any.offer.price_rub) * 100.0, 1)

        response = SearchResponse(
            query=query,
            steam_app_id=steam_app_id,
            owned_on_accounts=owned_on_accounts,
            steam_baseline=steam_baseline,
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
        return response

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
