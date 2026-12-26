from __future__ import annotations

import asyncio
import re
import time
from urllib.parse import quote_plus

import httpx
from rapidfuzz import fuzz

from deal_hunter.collectors.base import DEFAULT_HEADERS
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.rules import (
    DLC_ONLY_RE,
    ROMAN_MAP,
    canonicalize_search_query,
    has_sequel_mismatch,
    has_title_mismatch,
    query_targets_dlc,
)
from deal_hunter.models import Offer, SteamRegionalPrice, StoreRunMeta

STEAM_SEARCH_URL = "https://store.steampowered.com/api/storesearch/"
REGIONS = ["RU", "KZ", "UA", "US"]

ALLOWED_STEAM_EDITION_TAILS_RE = re.compile(
    r"^(?:edition|goty|game\s+of\s+(?:the\s+)?year(?:\s+edition)?|remastered|remake|"
    r"complete(?:\s+edition)?|deluxe(?:\s+edition)?|ultimate(?:\s+edition)?|"
    r"definitive(?:\s+edition)?|enhanced(?:\s+edition)?|anniversary(?:\s+edition)?|"
    r"director\s*s?\s+cut)$",
    re.I,
)


def _norm(s: str) -> str:
    s = (s or "").lower()
    s = re.sub(r"(?<=\w)[’‘`'](?=\w)", "", s)
    s = re.sub(r"[®™©«»“”„\"'`]", " ", s)
    s = re.sub(r"[:\-—–―/·•|+_.,!?()\[\]{}\\]", " ", s)
    s = re.sub(r"\bthe\b", " ", s)
    return " ".join(ROMAN_MAP.get(tok, tok) for tok in s.split())


def _is_exact_steam_game(query: str, name: str, item_type: str = "") -> bool:
    qn = _norm(query)
    nn = _norm(name)
    if not qn or not nn:
        return False

    is_dlc_q = query_targets_dlc(query)
    itype = (item_type or "").strip().lower()

    if any(bad in nn for bad in ("soundtrack", "demo", "gamepack", "artbook", "ost")) and not any(
        bad in qn for bad in ("soundtrack", "demo", "gamepack", "artbook", "ost")
    ):
        return False

    if not is_dlc_q:
        if itype in ("music", "demo") or (itype == "dlc" and qn != nn):
            return False
        if DLC_ONLY_RE.search(name) and qn != nn:
            return False

    if has_sequel_mismatch(query, name):
        return False

    if has_title_mismatch(query, name):
        return False

    if qn == nn:
        return True

    if nn.startswith(qn + " "):
        tail = nn[len(qn) :].strip()
        if ALLOWED_STEAM_EDITION_TAILS_RE.match(tail):
            return True
        return False

    return fuzz.ratio(qn, nn) >= 90


async def fetch_steam_regional_prices(
    query: str,
    fx: FxConverter,
    rates: dict[str, float],
    regions: list[str] | None = None,
    timeout: float = 12.0,
    transport: httpx.AsyncBaseTransport | None = None,
) -> tuple[list[SteamRegionalPrice], list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    target_regions = regions or REGIONS
    regional_rows: list[SteamRegionalPrice] = []
    offers: list[Offer] = []
    errors: list[str] = []
    matched_types: dict[str, str] = {}

    async def _fetch_cc(client: httpx.AsyncClient, cc: str) -> SteamRegionalPrice:
        try:
            url = f"{STEAM_SEARCH_URL}?term={quote_plus(search_term)}&l=russian&cc={cc}"
            resp = await client.get(url)
            if resp.status_code != 200:
                errors.append(f"{cc}:HTTP {resp.status_code}")
                return SteamRegionalPrice(region=cc, currency="", available=False, note=f"HTTP {resp.status_code}")
            items = resp.json().get("items") or []
            chosen = None
            for it in items:
                if _is_exact_steam_game(search_term, it.get("name", ""), str(it.get("type") or "")):
                    chosen = it
                    break
            if not chosen:
                return SteamRegionalPrice(
                    region=cc,
                    currency="",
                    available=False,
                    note="Не продаётся напрямую в этом регионе Steam",
                )
            app_id = int(chosen["id"]) if chosen.get("id") else None
            matched_types[cc] = str(chosen.get("type") or "app").lower()
            title = str(chosen.get("name", "")).strip()
            item_url = f"https://store.steampowered.com/app/{app_id}/" if app_id else ""
            price_obj = chosen.get("price")
            if not isinstance(price_obj, dict):
                return SteamRegionalPrice(
                    region=cc,
                    currency="",
                    app_id=app_id,
                    title=title,
                    url=item_url,
                    available=False,
                    note="Цена не указана / бесплатно / недоступно",
                )
            curr = str(price_obj.get("currency", "USD")).upper()
            final_val = float(price_obj.get("final", 0)) / 100.0
            init_val = float(price_obj.get("initial", 0)) / 100.0
            disc = None
            if init_val > final_val >= 0 and init_val > 0:
                disc = -round((1.0 - final_val / init_val) * 100)
            price_rub = fx.to_rub(final_val, curr, rates)
            if price_rub is None:
                return SteamRegionalPrice(
                    region=cc,
                    currency=curr,
                    app_id=app_id,
                    native_price=final_val,
                    title=title,
                    url=item_url,
                    available=False,
                    note=f"Нет курса конвертации для {curr}",
                )
            return SteamRegionalPrice(
                region=cc,
                currency=curr,
                app_id=app_id,
                native_price=final_val,
                original_native_price=init_val if init_val > final_val else None,
                price_rub=price_rub,
                discount_percent=disc,
                title=title,
                url=item_url,
                available=True,
                note="Официальный магазин Steam",
            )
        except Exception as exc:
            errors.append(f"{cc}:{type(exc).__name__}")
            return SteamRegionalPrice(region=cc, currency="", available=False, note=str(exc))

    async with httpx.AsyncClient(timeout=timeout, headers=DEFAULT_HEADERS, transport=transport) as client:
        regional_rows = list(await asyncio.gather(*(_fetch_cc(client, cc) for cc in target_regions)))
        if not any(r.available and r.price_rub is not None for r in regional_rows):
            fallback_row = next((r for r in regional_rows if not r.available and r.app_id), None)
            if fallback_row is not None and fallback_row.app_id:
                aid = fallback_row.app_id
                try:
                    ad_url = (
                        f"https://store.steampowered.com/api/appdetails"
                        f"?appids={aid}&cc={fallback_row.region}&filters=basic,release_date,price_overview"
                    )
                    ad_resp = await client.get(ad_url, timeout=8.0)
                    if ad_resp.status_code == 200:
                        ent = (ad_resp.json() or {}).get(str(aid)) or {}
                        data = ent.get("data") if ent.get("success") else None
                        if isinstance(data, dict):
                            is_dlc = str(data.get("type") or "").lower() == "dlc"
                            rd = data.get("release_date") if isinstance(data.get("release_date"), dict) else {}
                            coming_soon = bool(rd.get("coming_soon"))
                            rel_date = str(rd.get("date") or "").strip()
                            is_free = bool(data.get("is_free"))
                            if coming_soon:
                                if is_dlc:
                                    status_note = f"DLC · Ещё не вышло ({rel_date})" if rel_date else "DLC · Ещё не вышло"
                                else:
                                    status_note = f"Ещё не вышла ({rel_date})" if rel_date else "Ещё не вышла"
                            elif is_free:
                                status_note = "Бесплатное DLC в Steam" if is_dlc else "Бесплатная игра в Steam"
                            elif is_dlc:
                                status_note = "DLC · Цена не указана"
                            else:
                                status_note = ""
                            if status_note:
                                for r in regional_rows:
                                    if not r.available and r.app_id == aid:
                                        r.note = status_note
                except Exception:
                    pass

    for row in regional_rows:
        if row.available and row.price_rub is not None:
            orig_rub = fx.to_rub(row.original_native_price, row.currency, rates) if row.original_native_price else None
            region_tag = {
                "RU": "RU_ONLY",
                "KZ": "KZ_ONLY",
                "UA": "UA_ONLY",
                "TR": "TR_ONLY",
                "US": "OTHER",
            }.get(row.region, "OTHER")
            offers.append(
                Offer(
                    offer_id=f"steam_official:{row.region}:{row.app_id or row.url.rstrip('/').split('/')[-1]}",
                    query=query,
                    source="steam_official",
                    source_name=f"Steam Store ({row.region})",
                    title=f"{row.title} [Steam Official {row.region}]",
                    description=f"Официальная цена в Steam Store ({row.region}): {row.native_price} {row.currency}.",
                    price_rub=row.price_rub,
                    native_price=row.native_price,
                    native_currency=row.currency,
                    original_price_rub=orig_rub,
                    discount_percent=row.discount_percent,
                    url=row.url,
                    seller=f"Steam Official ({row.region})",
                    raw_meta={
                        "steam_official_region": row.region,
                        "region_tag": region_tag,
                        "steam_app_id": row.app_id,
                        "steam_item_type": matched_types.get(row.region, "app"),
                    },
                )
            )

    latency = (time.perf_counter() - started) * 1000
    status = "ok" if offers else ("error" if len(errors) == len(target_regions) else "empty")
    meta = StoreRunMeta(
        store_id="steam_official",
        store_name="Steam Store (Официальный)",
        kind="builtin_steam",
        status=status,
        http_status=200 if offers or not errors else None,
        latency_ms=round(latency, 1),
        offers_count=len(offers),
        error_detail="; ".join(errors) if errors else None,
    )
    return regional_rows, offers, meta
