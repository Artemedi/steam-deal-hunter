from __future__ import annotations

import asyncio
import logging
import time
from datetime import datetime, timezone
from typing import TYPE_CHECKING, Any

import httpx

logger = logging.getLogger("deal_hunter.steam_history")

_RATE_LIMIT_COOLDOWN_S = 60.0
_rate_limited_until: float = 0.0
_sem_by_loop: dict[int, asyncio.Semaphore] = {}


def _get_history_sem() -> asyncio.Semaphore:
    loop = asyncio.get_running_loop()
    lid = id(loop)
    sem = _sem_by_loop.get(lid)
    if sem is None:
        sem = asyncio.Semaphore(2)
        _sem_by_loop[lid] = sem
    return sem

from deal_hunter.collectors.base import DEFAULT_HEADERS
from deal_hunter.collectors.steam_profile import region_to_steam_cc
from deal_hunter.fx import FxConverter
from deal_hunter.models import SteamHistoricalLow, SteamRegionalPrice

if TYPE_CHECKING:
    from deal_hunter.db import Database

AUGMENTED_STEAM_URL = "https://api.augmentedsteam.com/prices/v2"
CACHE_TTL_SEC = 43200.0  # 12 hours
RECENT_SALE_DAYS = 180


def _parse_iso_dt(raw: str | None) -> datetime | None:
    if not raw or not isinstance(raw, str):
        return None
    s = raw.strip()
    if not s:
        return None
    try:
        dt = datetime.fromisoformat(s.replace("Z", "+00:00"))
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=timezone.utc)
        return dt.astimezone(timezone.utc)
    except Exception:
        return None


def _build_historical_low(
    app_id: int,
    entry: dict[str, Any],
    acc_steam_row: SteamRegionalPrice | None,
    fx: FxConverter,
    rates: dict[str, float],
) -> SteamHistoricalLow | None:
    lowest = entry.get("lowest") if isinstance(entry, dict) else None
    current = entry.get("current") if isinstance(entry, dict) else None
    if not isinstance(lowest, dict):
        return None

    low_price_obj = lowest.get("price") or {}
    low_reg_obj = lowest.get("regular") or {}
    cur_reg_obj = (current.get("regular") or {}) if isinstance(current, dict) else {}

    try:
        low_amount = float(low_price_obj.get("amount")) if low_price_obj.get("amount") is not None else None
    except (TypeError, ValueError):
        low_amount = None
    if low_amount is None or low_amount < 0:
        return None

    low_curr = str(low_price_obj.get("currency") or "USD").upper()
    try:
        low_reg = float(low_reg_obj.get("amount")) if low_reg_obj.get("amount") is not None else None
    except (TypeError, ValueError):
        low_reg = None
    try:
        cur_reg = float(cur_reg_obj.get("amount")) if cur_reg_obj.get("amount") is not None else None
    except (TypeError, ValueError):
        cur_reg = None
    try:
        low_cut = abs(int(round(float(lowest.get("cut"))))) if lowest.get("cut") is not None else None
    except (TypeError, ValueError):
        low_cut = None

    recorded_raw = lowest.get("timestamp")
    recorded_dt = _parse_iso_dt(str(recorded_raw)) if recorded_raw else None
    recorded_iso = recorded_dt.isoformat() if recorded_dt else None
    days_ago = (datetime.now(timezone.utc) - recorded_dt).days if recorded_dt else None

    regular_price_increased = bool(
        low_reg is not None and cur_reg is not None and cur_reg > 0 and low_reg < cur_reg * 0.95
    )

    acc_available = bool(acc_steam_row and acc_steam_row.available and acc_steam_row.price_rub is not None)
    acc_regular_rub: float | None = None
    if acc_available and acc_steam_row is not None:
        reg_native = acc_steam_row.original_native_price or acc_steam_row.native_price
        if reg_native is not None:
            acc_regular_rub = fx.to_rub(reg_native, acc_steam_row.currency, rates)

    low_rub: float | None = None
    if acc_available and acc_steam_row is not None and low_curr == acc_steam_row.currency.upper() and not regular_price_increased:
        low_rub = fx.to_rub(low_amount, low_curr, rates)
    elif acc_regular_rub is not None and acc_regular_rub > 0:
        if not regular_price_increased and low_cut is not None:
            low_rub = round(acc_regular_rub * (1.0 - low_cut / 100.0), 1)
        elif regular_price_increased and cur_reg and cur_reg > 0:
            low_rub = round(acc_regular_rub * (low_amount / cur_reg), 1)

    if low_rub is None:
        low_rub = fx.to_rub(low_amount, low_curr, rates)
    if low_rub is None:
        return None

    low_rub = round(float(low_rub), 1)
    cur_rub = float(acc_steam_row.price_rub) if acc_available and acc_steam_row and acc_steam_row.price_rub is not None else None
    cur_cut = abs(int(acc_steam_row.discount_percent or 0)) if acc_steam_row else 0

    hint_code = "near_low"
    hint_label = "Ниже текущей цены Steam — сравните на SteamDB"
    if not acc_available:
        hint_code = "old_record_check_steamdb"
        hint_label = "Нет в Steam вашего региона — ориентир по другим регионам / SteamDB"
    elif regular_price_increased and low_cut is not None and low_cut <= cur_cut:
        hint_code = "base_price_increased"
        hint_label = "Базовая цена выросла — старой цены не ждать"
    elif cur_rub is not None and cur_rub <= low_rub + 2.0:
        hint_code = "at_low"
        hint_label = "Сейчас минимальная цена в Steam"
    elif low_cut is not None and low_cut > cur_cut:
        if days_ago is not None and days_ago < RECENT_SALE_DAYS:
            hint_code = "wait_recent_sale"
            hint_label = f"Скидка −{low_cut}% была недавно — стоит подождать"
        else:
            hint_code = "old_record_check_steamdb"
            hint_label = f"Рекорд −{low_cut}% был давно — проверьте график SteamDB"

    return SteamHistoricalLow(
        price_rub=low_rub,
        native_price=low_amount,
        native_currency=low_curr,
        discount_percent=-low_cut if low_cut is not None else None,
        recorded_at=recorded_iso,
        regular_price_increased=regular_price_increased,
        hint_code=hint_code,  # type: ignore[arg-type]
        hint_label=hint_label,
        steamdb_url=f"https://steamdb.info/app/{int(app_id)}/",
        source="augmented_steam",
    )


async def fetch_steam_historical_low(
    app_id: int,
    account_region: str,
    acc_steam_row: SteamRegionalPrice | None,
    fx: FxConverter,
    rates: dict[str, float],
    db: Database | None = None,
    transport: httpx.AsyncBaseTransport | None = None,
    timeout: float = 4.5,
) -> SteamHistoricalLow | None:
    if not app_id:
        return None
    cc = region_to_steam_cc(account_region)
    entry: dict[str, Any] | None = None

    stale_entry: dict[str, Any] | None = None
    if db is not None:
        cached = db.get_steam_history_cache(int(app_id), cc, max_age_sec=CACHE_TTL_SEC)
        if cached is not None:
            entry = cached
        else:
            stale_entry = db.get_steam_history_cache(int(app_id), cc, max_age_sec=86400.0 * 14)

    if entry is None:
        global _rate_limited_until
        if transport is None and time.monotonic() < _rate_limited_until:
            logger.debug("Augmented Steam skipped due to 429 cooldown for app_id=%s cc=%s", app_id, cc)
            entry = stale_entry
        else:
            try:
                async with _get_history_sem():
                    async with httpx.AsyncClient(
                        timeout=timeout,
                        headers={**DEFAULT_HEADERS, "Content-Type": "application/json", "Accept": "application/json"},
                        transport=transport,
                    ) as client:
                        resp = await client.post(
                            AUGMENTED_STEAM_URL,
                            json={"country": cc, "apps": [int(app_id)], "shops": [61], "voucher": False},
                        )
                if resp.status_code == 429:
                    if transport is None:
                        _rate_limited_until = time.monotonic() + _RATE_LIMIT_COOLDOWN_S
                    logger.warning(
                        "Augmented Steam API HTTP 429 for app_id=%s cc=%s (cooldown=%ds, using_stale=%s)",
                        app_id,
                        cc,
                        int(_RATE_LIMIT_COOLDOWN_S),
                        stale_entry is not None,
                    )
                    entry = stale_entry
                elif resp.status_code != 200:
                    logger.warning(
                        "Augmented Steam API HTTP %s for app_id=%s cc=%s (using_stale=%s)",
                        resp.status_code,
                        app_id,
                        cc,
                        stale_entry is not None,
                    )
                    entry = stale_entry
                else:
                    data = resp.json()
                    prices_map = data.get("prices") if isinstance(data, dict) else None
                    raw_entry = prices_map.get(f"app/{int(app_id)}") if isinstance(prices_map, dict) else None
                    if isinstance(raw_entry, dict):
                        entry = raw_entry
                        if db is not None:
                            db.set_steam_history_cache(int(app_id), cc, entry)
                        logger.debug("Augmented Steam cached app_id=%s cc=%s", app_id, cc)
                    else:
                        entry = stale_entry
            except Exception as exc:
                logger.warning("Augmented Steam request failed for app_id=%s cc=%s: %s", app_id, cc, exc)
                entry = stale_entry
    if entry is None:
        return None

    return _build_historical_low(int(app_id), entry, acc_steam_row, fx, rates)
