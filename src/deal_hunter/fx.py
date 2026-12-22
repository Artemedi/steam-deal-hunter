from __future__ import annotations

import time

import httpx

CBR_URL = "https://www.cbr-xml-daily.ru/daily_json.js"

FALLBACK_RATES_TO_RUB: dict[str, float] = {
    "RUB": 1.0,
    "RUR": 1.0,
    "USD": 83.2,
    "EUR": 89.1,
    "KZT": 0.1797,
    "UAH": 1.84,
    "TRY": 1.62,
}

_CACHE_TTL_S = 6 * 3600


class FxConverter:
    def __init__(self) -> None:
        self._rates: dict[str, float] = dict(FALLBACK_RATES_TO_RUB)
        self._source: str = "fallback"
        self._updated_at: float = 0.0

    async def get_rates(self) -> tuple[dict[str, float], str]:
        now = time.time()
        if self._source == "cbr" and (now - self._updated_at) < _CACHE_TTL_S:
            return dict(self._rates), self._source
        try:
            async with httpx.AsyncClient(timeout=8.0) as client:
                resp = await client.get(CBR_URL)
            if resp.status_code == 200:
                valute = resp.json().get("Valute") or {}
                new_rates = {"RUB": 1.0, "RUR": 1.0}
                for code in ("USD", "EUR", "KZT", "UAH", "TRY"):
                    entry = valute.get(code)
                    if entry and entry.get("Value") and entry.get("Nominal"):
                        new_rates[code] = round(float(entry["Value"]) / float(entry["Nominal"]), 5)
                if len(new_rates) >= 4:
                    self._rates = {**FALLBACK_RATES_TO_RUB, **new_rates}
                    self._source = "cbr"
                    self._updated_at = now
        except Exception:
            pass
        return dict(self._rates), self._source

    def to_rub(self, amount: float | None, currency: str | None, rates: dict[str, float] | None = None) -> float | None:
        if amount is None:
            return None
        code = (currency or "RUB").upper().strip()
        table = rates or self._rates
        rate = table.get(code, 1.0)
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
    }.get((currency or "RUB").upper(), currency)
