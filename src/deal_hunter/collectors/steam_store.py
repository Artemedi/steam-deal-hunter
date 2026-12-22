from __future__ import annotations

import asyncio
import re
import time
from urllib.parse import quote_plus

import httpx
from rapidfuzz import fuzz

from deal_hunter.collectors.base import DEFAULT_HEADERS
from deal_hunter.fx import FxConverter
from deal_hunter.models import Offer, SteamRegionalPrice, StoreConfig, StoreRunMeta

STEAM_SEARCH_URL = "https://store.steampowered.com/api/storesearch/"
REGIONS = ["RU", "KZ", "UA", "US"]


def _norm(s: str) -> str:
    s = re.sub(r"[®™©]", "", (s or "").lower())
    s = re.sub(r"[:\-—–/·•|+_.,!?()\[\]{}\"']", " ", s)
    s = re.sub(r"\bthe\b", " ", s)
    return " ".join(s.split())


def _is_exact_steam_game(query: str, name: str) -> bool:
    qn = _norm(query)
    nn = _norm(name)
    if any(bad in nn for bad in ("soundtrack", "demo", "gamepack", "artbook", "ost")) and not any(
        bad in qn for bad in ("soundtrack", "demo", "gamepack", "artbook", "ost")
    ):
        return False
    if qn == nn:
        return True
    if nn.startswith(qn) and len(nn) - len(qn) <= 18:
        # Avoid matching sequels like "Kingdom Come: Deliverance II" for "Kingdom Come: Deliverance"
        tail = nn[len(qn) :].strip()
        if tail and tail.split()[0] in ("2", "ii", "3", "iii", "4", "iv", "silksong", "nightreign"):
            return False
        return True
    return fuzz.ratio(qn, nn) >= 88


async def fetch_steam_regional_prices(
    query: str,
    fx: FxConverter,
    rates: dict[str, float],
    regions: list[str] | None = None,
    timeout: float = 12.0,
) -> tuple[list[SteamRegionalPrice], list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    target_regions = regions or REGIONS
    regional_rows: list[SteamRegionalPrice] = []
    offers: list[Offer] = []
    errors: list[str] = []

    async def _fetch_cc(client: httpx.AsyncClient, cc: str) -> SteamRegionalPrice:
        try:
            url = f"{STEAM_SEARCH_URL}?term={quote_plus(query)}&l=russian&cc={cc}"
            resp = await client.get(url)
            if resp.status_code != 200:
                errors.append(f"{cc}:HTTP {resp.status_code}")
                return SteamRegionalPrice(region=cc, currency="", available=False, note=f"HTTP {resp.status_code}")
            items = resp.json().get("items") or []
            chosen = None
            for it in items:
                if _is_exact_steam_game(query, it.get("name", "")):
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
            if init_val > final_val > 0:
                disc = -round((1.0 - final_val / init_val) * 100)
            price_rub = fx.to_rub(final_val, curr, rates)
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

    async with httpx.AsyncClient(timeout=timeout, headers=DEFAULT_HEADERS) as client:
        regional_rows = list(await asyncio.gather(*(_fetch_cc(client, cc) for cc in target_regions)))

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
