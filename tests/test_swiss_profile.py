from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.collectors.base import parse_price_and_currency
from deal_hunter.collectors.steam_profile import CC_DEFAULT_CURRENCY, region_to_steam_cc
from deal_hunter.collectors.steam_store import fetch_steam_regional_prices
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.rules import ACCOUNT_REGION_TO_CC, expand_custom_regions, is_offer_compatible_with_account
from deal_hunter.models import SUPPORTED_CURRENCIES, OfferVerdict, SteamAccount, StoreRunMeta


@pytest.mark.asyncio
async def test_account_wallet_and_custom_store_currency_roundtrip(tmp_path: Path):
    app = create_app(db_path=tmp_path / "source.db")
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        for code in sorted(SUPPORTED_CURRENCIES):
            response = await client.post("/api/accounts", json={"name": f"Wallet {code}", "region": "CH", "currency": code})
            assert response.status_code == 200, response.text
            account = response.json()
            updated = await client.put(f"/api/accounts/{account['id']}", json={**account, "name": f"Updated {code}"})
            assert updated.status_code == 200, updated.text
            assert updated.json()["region"] == "CH"
            assert updated.json()["currency"] == code
            response = await client.post("/api/stores", json={
                "id": f"currency_{code.lower()}", "name": f"Store {code}", "kind": "custom_html",
                "url_template": "https://example.com/search?q={query}", "default_currency": code,
            })
            assert response.status_code == 200, response.text
            assert response.json()["default_currency"] == code

    exported = app.state.db.export_config()
    restored = Database(tmp_path / "restored.db")
    restored.import_config(exported)
    swiss = [account for account in restored.list_accounts() if account.region == "CH"]
    assert {account.currency for account in swiss} == SUPPORTED_CURRENCIES
    assert {store.default_currency for store in restored.list_stores() if store.id.startswith("currency_")} == SUPPORTED_CURRENCIES


@pytest.mark.asyncio
async def test_swiss_steam_price_uses_ch_and_chf():
    countries = []

    def handler(request: httpx.Request) -> httpx.Response:
        countries.append(request.url.params.get("cc"))
        return httpx.Response(200, json={"items": [{
            "id": 105600, "name": "Terraria", "type": "app",
            "price": {"currency": "CHF", "initial": 1999, "final": 1999},
        }]})

    assert region_to_steam_cc("CH") == ACCOUNT_REGION_TO_CC["CH"] == "CH"
    assert CC_DEFAULT_CURRENCY["CH"] == "CHF"
    assert "GLOBAL" in expand_custom_regions(["CH"])
    rows, offers, meta = await fetch_steam_regional_prices(
        "Terraria", FxConverter(), {"CHF": 100, "RUB": 1}, regions=["CH"], transport=httpx.MockTransport(handler),
    )
    assert countries == ["CH"]
    assert meta.status == "ok"
    assert rows[0].region == "CH"
    assert rows[0].currency == "CHF"
    assert rows[0].native_price == 19.99
    assert rows[0].price_rub == 1999
    account = SteamAccount(name="Swiss", region="CH", currency="CHF")
    verdict = OfferVerdict(offer_id=offers[0].offer_id, is_valid_steam_game=True, edition_tier="standard", delivery_type="gift", region_tag="OTHER")
    assert is_offer_compatible_with_account(account, verdict, offer=offers[0])
    assert not is_offer_compatible_with_account(SteamAccount(name="EU", region="EU", currency="EUR"), verdict, offer=offers[0])


@pytest.mark.parametrize("label", ["19.99 CHF", "CHF 19.99", "SFr. 19.99", "19.99 Fr."])
def test_swiss_price_currency_detection(label):
    assert parse_price_and_currency(label, "RUB") == (19.99, "CHF")


@pytest.mark.asyncio
async def test_swiss_account_adds_ch_to_collected_regions(tmp_path: Path):
    app = create_app(db_path=tmp_path / "collector.db")
    app.state.db.create_account(SteamAccount(name="Swiss", region="CH", currency="CHF"))
    store = next(store for store in app.state.db.list_stores() if store.id == "steam_official")
    meta = StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="empty")
    with patch("deal_hunter.service.fetch_steam_regional_prices", new=AsyncMock(return_value=([], [], meta))) as fetch:
        await app.state.service._run_store("Terraria", store, {"CHF": 100, "RUB": 1})
    assert "CH" in fetch.call_args.kwargs["regions"]
