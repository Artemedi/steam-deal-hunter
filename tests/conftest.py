from __future__ import annotations

import pytest


@pytest.fixture(autouse=True)
def _offline_external_services(monkeypatch: pytest.MonkeyPatch, request: pytest.FixtureRequest):
    """Prevent unit tests from making live network calls to Augmented Steam or CBR FX APIs."""
    # Allow explicit unit tests of steam_history to call the real function (they pass MockTransport).
    if "historical_low" in request.node.name or "steam_history" in request.node.name:
        return

    async def _fake_hist(*args, **kwargs):
        return None

    async def _fake_rates(self):
        return (
            {
                "RUB": 1.0,
                "USD": 82.0,
                "EUR": 90.0,
                "KZT": 0.18,
                "UAH": 1.85,
                "TRY": 2.4,
            },
            "offline_fixture",
        )

    monkeypatch.setattr("deal_hunter.service.fetch_steam_historical_low", _fake_hist)
    monkeypatch.setattr("deal_hunter.fx.FxConverter.get_rates", _fake_rates)
