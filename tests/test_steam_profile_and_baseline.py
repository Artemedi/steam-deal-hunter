from __future__ import annotations

from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.collectors.steam_profile import (
    SteamProfileError,
    fetch_owned_games,
    fetch_steam_wishlist,
    normalize_game_title,
    resolve_steam_id64,
)
from deal_hunter.fx import FxConverter
from deal_hunter.models import Offer, SteamRegionalPrice, StoreConfig, StoreRunMeta


@pytest.mark.asyncio
async def test_resolve_steam_id64_and_owned_games_xml():
    def handler(request: httpx.Request) -> httpx.Response:
        url = str(request.url)
        if "/id/sample_user/?xml=1" in url:
            return httpx.Response(200, text="<profile><steamID64>76561198012345678</steamID64></profile>")
        if "/profiles/76561198012345678/games/" in url:
            xml = """<?xml version="1.0" encoding="UTF-8"?>
            <gamesList>
              <games>
                <game><appID>1110910</appID><name><![CDATA[Mortal Shell II]]></name></game>
                <game><appID>1091500</appID><name><![CDATA[Cyberpunk 2077]]></name></game>
              </games>
            </gamesList>"""
            return httpx.Response(200, text=xml)
        if "/profiles/76561198099999999/games/" in url:
            return httpx.Response(200, text="<gamesList><error>This profile is private.</error></gamesList>")
        return httpx.Response(404)

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        sid = await resolve_steam_id64("https://steamcommunity.com/id/sample_user/", client=client)
        assert sid == "76561198012345678"

        direct = await resolve_steam_id64("https://steamcommunity.com/profiles/76561198012345678/", client=client)
        assert direct == "76561198012345678"

        games = await fetch_owned_games(sid, client=client)
        assert len(games) == 2
        assert games[0]["app_id"] == 1110910
        assert games[0]["name_norm"] == normalize_game_title("Mortal Shell 2")

        with pytest.raises(SteamProfileError):
            await fetch_owned_games("76561198099999999", client=client)


@pytest.mark.asyncio
async def test_fetch_steam_wishlist_with_store_browse():
    def handler(request: httpx.Request) -> httpx.Response:
        url = str(request.url)
        if "IWishlistService/GetWishlist/v1" in url:
            return httpx.Response(
                200,
                json={
                    "response": {
                        "items": [
                            {"appid": 1091500, "priority": 2},
                            {"appid": 1245620, "priority": 1},
                        ]
                    }
                },
            )
        if "IStoreBrowseService/GetItems/v1" in url:
            return httpx.Response(
                200,
                json={
                    "response": {
                        "store_items": [
                            {
                                "appid": 1245620,
                                "name": "ELDEN RING",
                                "best_purchase_option": {
                                    "final_price_in_cents": "251900",
                                    "discount_pct": 30,
                                    "formatted_final_price": "2519 pуб.",
                                },
                            },
                            {
                                "appid": 1091500,
                                "name": "Cyberpunk 2077",
                                "best_purchase_option": {
                                    "final_price_in_cents": "199900",
                                    "discount_pct": 0,
                                    "formatted_final_price": "1999 ₽",
                                },
                            },
                        ]
                    }
                },
            )
        return httpx.Response(404)

    fx = FxConverter()
    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        items = await fetch_steam_wishlist(
            steam_id64="76561198012345678",
            region="RU",
            fx=fx,
            rates={"RUB": 1.0, "USD": 90.0},
            client=client,
        )
        assert [i["app_id"] for i in items] == [1245620, 1091500]
        assert items[0]["name"] == "ELDEN RING"
        assert items[0]["steam_price_rub"] == 2519.0
        assert items[0]["steam_discount_pct"] == -30
        assert items[1]["steam_price_rub"] == 1999.0


@pytest.mark.asyncio
async def test_owned_matching_baseline_comparison_and_wishlist_import(tmp_path: Path):
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "test.db", fx_converter=fx)
    transport = httpx.ASGITransport(app=app)

    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        accounts = (await client.get("/api/accounts")).json()
        ru_acc = next(a for a in accounts if a["region"] == "RU")

        # Update RU account with Steam profile URL
        upd = await client.put(
            f"/api/accounts/{ru_acc['id']}",
            json={**ru_acc, "steam_profile_url": "https://steamcommunity.com/id/sample_user/"},
        )
        assert upd.status_code == 200

        # Sync library (mocked Steam endpoints)
        with patch(
            "deal_hunter.service.resolve_steam_id64", AsyncMock(return_value="76561198012345678")
        ), patch(
            "deal_hunter.service.fetch_owned_games",
            AsyncMock(
                return_value=[
                    {"app_id": 222222, "name": "Mortal Shell II", "name_norm": normalize_game_title("Mortal Shell II")},
                ]
            ),
        ):
            sr = await client.post(f"/api/accounts/{ru_acc['id']}/sync-library")
            assert sr.status_code == 200
            assert sr.json()["owned_games_count"] == 1

        # Verify account now reports owned_games_count == 1
        accounts_after = (await client.get("/api/accounts")).json()
        ru_after = next(a for a in accounts_after if a["id"] == ru_acc["id"])
        assert ru_after["owned_games_count"] == 1
        assert ru_after["steam_id64"] == "76561198012345678"

        # Mock search where Steam RU = 1609 RUB and Plati RU = 1695 RUB (Steam is cheaper)
        steam_rows = [
            SteamRegionalPrice(
                region="RU",
                currency="RUB",
                app_id=222222,
                native_price=1609.0,
                price_rub=1609.0,
                title="Mortal Shell II",
                url="https://store.steampowered.com/app/222222/",
                available=True,
            ),
            SteamRegionalPrice(
                region="UA",
                currency="UAH",
                app_id=222222,
                native_price=950.0,
                price_rub=1855.0,
                title="Mortal Shell II",
                url="https://store.steampowered.com/app/222222/",
                available=True,
            ),
        ]
        steam_offers = [
            Offer(
                offer_id="steam_official:RU:222222",
                query="Mortal Shell 2",
                source="steam_official",
                source_name="Steam Store (RU)",
                title="Mortal Shell II [Steam Official RU]",
                price_rub=1609.0,
                url="https://store.steampowered.com/app/222222/",
                raw_meta={"steam_official_region": "RU", "region_tag": "RU_ONLY", "steam_app_id": 222222},
            )
        ]
        plati_offers = [
            Offer(
                offer_id="plati:1",
                query="Mortal Shell 2",
                source="plati",
                source_name="Plati.Market",
                title="Mortal Shell II Steam Gift RU+CIS",
                price_rub=1695.0,
                url="https://plati.market/itm/1",
            )
        ]

        async def fake_run_store(query: str, store: StoreConfig, rates: dict[str, float]):
            if store.id == "steam_official":
                return steam_offers, StoreRunMeta(store_id="steam_official", store_name="Steam Store", kind="builtin_steam", status="ok", offers_count=1), steam_rows
            if store.id == "plati":
                return plati_offers, StoreRunMeta(store_id="plati", store_name="Plati.Market", kind="builtin_plati", status="ok", offers_count=1), []
            return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

        with patch.object(app.state.service, "_run_store", side_effect=fake_run_store), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0, "UAH": 1.95}, "cbr"))
        ):
            res = await client.post(
                "/api/search",
                json={"query": "Mortal Shell 2", "account_id": ru_acc["id"], "matcher_mode": "deterministic"},
            )
            assert res.status_code == 200
            data = res.json()
            assert data["steam_app_id"] == 222222
            assert len(data["owned_on_accounts"]) == 1
            assert data["owned_on_accounts"][0]["account_name"] == ru_acc["name"]
            assert data["owned_on_accounts"][0]["matched_by"] == "app_id"

            sb = data["steam_baseline"]
            assert sb["verdict"] == "cheaper_in_steam"
            assert sb["account_region_price"]["price_rub"] == 1609.0
            assert sb["savings_vs_steam_rub"] == -86.0

            plati_eval = next(e for e in data["account_offers"] if e["offer"]["offer_id"] == "plati:1")
            assert plati_eval["vs_steam_rub"] == 86.0
            assert plati_eval["vs_steam_pct"] == 5.3

        # Import Steam wishlist (twice to verify no duplicates)
        wl_mock = [
            {"app_id": 222222, "name": "Mortal Shell II", "steam_price_rub": 1609.0, "steam_discount_pct": None},
            {"app_id": 1245620, "name": "ELDEN RING", "steam_price_rub": 2519.0, "steam_discount_pct": -30},
        ]
        with patch("deal_hunter.service.fetch_steam_wishlist", AsyncMock(return_value=wl_mock)), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))
        ):
            imp1 = await client.post(f"/api/accounts/{ru_acc['id']}/import-wishlist")
            assert imp1.status_code == 200
            assert imp1.json()["added"] == 2

            imp2 = await client.post(f"/api/accounts/{ru_acc['id']}/import-wishlist")
            assert imp2.status_code == 200
            assert imp2.json()["added"] == 0
            assert imp2.json()["updated"] == 2

        wl_items = (await client.get("/api/wishlist")).json()
        assert len(wl_items) == 2
        ms2 = next(w for w in wl_items if w["steam_app_id"] == 222222)
        assert len(ms2["owned_on_accounts"]) == 1
        assert ms2["last_steam_price_rub"] == 1609.0
        er = next(w for w in wl_items if w["steam_app_id"] == 1245620)
        assert er["owned_on_accounts"] == []
        assert er["last_steam_discount_pct"] == -30

        # Delete one item and re-import -> reconciliation restores only the deleted item, no duplicates
        assert (await client.delete(f"/api/wishlist/{er['id']}")).status_code == 200
        assert len((await client.get("/api/wishlist")).json()) == 1

        with patch("deal_hunter.service.fetch_steam_wishlist", AsyncMock(return_value=wl_mock + [wl_mock[0]])), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))
        ):
            imp3 = await client.post(f"/api/accounts/{ru_acc['id']}/import-wishlist")
            assert imp3.status_code == 200
            assert imp3.json()["added"] == 1
            assert imp3.json()["updated"] == 1
            assert imp3.json()["duplicates_skipped"] == 1

        # Add a manual item on KZ account, then clear only RU account -> KZ item survives
        kz_acc = next(a for a in accounts if a["region"] == "KZ")
        await client.post("/api/wishlist", json={"query": "ELDEN RING", "account_id": kz_acc["id"]})
        assert len((await client.get("/api/wishlist")).json()) == 3

        clr_ru = await client.delete(f"/api/wishlist?account_id={ru_acc['id']}")
        assert clr_ru.status_code == 200
        assert clr_ru.json()["deleted"] == 2
        remaining = (await client.get("/api/wishlist")).json()
        assert len(remaining) == 1
        assert remaining[0]["account_id"] == kz_acc["id"]

        clr_all = await client.delete("/api/wishlist")
        assert clr_all.status_code == 200
        assert clr_all.json()["deleted"] == 1
        assert (await client.get("/api/wishlist")).json() == []
