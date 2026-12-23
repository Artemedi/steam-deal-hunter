from __future__ import annotations

import asyncio
import time

import httpx

CBR_URL = "https://www.cbr-xml-daily.ru/daily_json.js"

FALLBACK_RATES_TO_RUB: dict[str, float] = {
    "RUB": 1.0,
    "RUR": 1.0,
    "USD": 83.2,
    "EUR": 89.1,
    "GBP": 105.4,
    "KZT": 0.1797,
    "UAH": 1.84,
    "TRY": 1.62,
    "PLN": 20.8,
    "BYN": 25.4,
    "CNY": 11.5,
    "JPY": 0.55,
    "BRL": 14.3,
    "CAD": 58.2,
    "AUD": 52.6,
    "HKD": 10.7,
    "TWD": 2.55,
    "MXN": 4.15,
    "ARS": 0.078,
    "CHF": 94.0,
    "INR": 0.96,
    "KRW": 0.058,
}

_CACHE_TTL_S = 6 * 3600
_FAIL_BACKOFF_S = 120.0


class FxConverter:
    def __init__(self) -> None:
        self._rates: dict[str, float] = dict(FALLBACK_RATES_TO_RUB)
        self._source: str = "fallback"
        self._updated_at: float = 0.0
        self._failed_at: float = 0.0
        self._lock = asyncio.Lock()

    async def get_rates(self) -> tuple[dict[str, float], str]:
        now = time.time()
        if self._source == "cbr" and (now - self._updated_at) < _CACHE_TTL_S:
            return dict(self._rates), self._source
        if self._failed_at > 0 and (now - self._failed_at) < _FAIL_BACKOFF_S:
            return dict(self._rates), self._source

        async with self._lock:
            now = time.time()
            if self._source == "cbr" and (now - self._updated_at) < _CACHE_TTL_S:
                return dict(self._rates), self._source
            if self._failed_at > 0 and (now - self._failed_at) < _FAIL_BACKOFF_S:
                return dict(self._rates), self._source
            try:
                async with httpx.AsyncClient(timeout=6.0) as client:
                    resp = await client.get(CBR_URL)
                if resp.status_code == 200:
                    valute = resp.json().get("Valute") or {}
                    new_rates: dict[str, float] = {"RUB": 1.0, "RUR": 1.0}
                    for code, entry in valute.items():
                        if isinstance(entry, dict) and entry.get("Value") and entry.get("Nominal"):
                            try:
                                nom = float(entry["Nominal"])
                                if nom > 0:
                                    new_rates[str(code).upper()] = round(float(entry["Value"]) / nom, 6)
                            except (TypeError, ValueError):
                                continue
                    if len(new_rates) >= 4:
                        self._rates = {**FALLBACK_RATES_TO_RUB, **new_rates}
                        self._source = "cbr"
                        self._updated_at = now
                        self._failed_at = 0.0
                        return dict(self._rates), self._source
                self._failed_at = now
            except Exception:
                self._failed_at = now
            return dict(self._rates), self._source

    def to_rub(self, amount: float | None, currency: str | None, rates: dict[str, float] | None = None) -> float | None:
        if amount is None:
            return None
        code = (currency or "RUB").upper().strip()
        if code == "RUR":
            code = "RUB"
        table = rates if rates is not None else self._rates
        rate = table.get(code)
        if rate is None:
            rate = FALLBACK_RATES_TO_RUB.get(code)
        if rate is None:
            return None
        return round(float(amount) * rate, 1)


def format_native_symbol(currency: str) -> str:
    return {
        "RUB": "₽",
        "RUR": "₽",
        "KZT": "₸",
        "UAH": "₴",
        "TRY": "₺",
        "USD": "$",
        "EUR": "€",
        "GBP": "£",
        "PLN": "zł",
    }.get((currency or "RUB").upper(), currency)
