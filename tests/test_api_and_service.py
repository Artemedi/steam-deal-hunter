from __future__ import annotations

import json
from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import OpenRouterClient
from deal_hunter.models import Offer, SteamRegionalPrice, StoreConfig, StoreRunMeta


@pytest.mark.asyncio
async def test_settings_masks_key_and_enforces_free_only(tmp_path: Path):
    app = create_app(db_path=tmp_path / "test.db")
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        r0 = await client.get("/api/bootstrap")
        assert r0.status_code == 200
        boot = r0.json()
        assert boot["settings"]["has_api_key"] is False
        assert len(boot["accounts"]) == 3
        assert len(boot["stores"]) >= 6

        r1 = await client.put(
            "/api/settings",
            json={"api_key": "sk-or-v1-secret-1234567890abcd", "free_only": True},
        )
        assert r1.status_code == 200
        s = r1.json()
        assert s["has_api_key"] is True
        assert "1234567890" not in s["api_key_masked"]
        assert s["api_key_masked"].endswith("abcd")

        # Paid model blocked when free_only=True
        rt = await client.post("/api/openrouter/test", json={"model": "openai/gpt-4o-mini", "free_only": True})
        assert rt.status_code == 200
        assert rt.json()["ok"] is False
        assert "заблокирована" in rt.json()["error"]


@pytest.mark.asyncio
async def test_accounts_and_custom_stores_crud(tmp_path: Path):
    app = create_app(db_path=tmp_path / "test.db")
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        # Create account
        ra = await client.post(
            "/api/accounts",
            json={"name": "Турция", "region": "TR", "currency": "TRY", "allow_gifts": True, "allow_keys": True},
        )
        assert ra.status_code == 200
        acc_id = ra.json()["id"]

        # Create custom store
        rs = await client.post(
            "/api/stores",
            json={
                "id": "my_shop",
                "name": "My Shop",
                "kind": "custom_html",
                "url_template": "https://myshop.test/search?q={query}",
                "default_currency": "RUB",
            },
        )
        assert rs.status_code == 200
        assert rs.json()["id"] == "my_shop"

        # Only steam_official baseline store is protected from deletion
        rb = await client.delete("/api/stores/steam_official")
        assert rb.status_code == 400

        # Non-existent store returns 404
        rn = await client.delete("/api/stores/does_not_exist")
        assert rn.status_code == 404

        # Non-baseline built-in store can be deleted and restored without overwriting other stores
        stores_before = (await client.get("/api/stores")).json()
        plati = next(s for s in stores_before if s["id"] == "plati")
        plati["enabled"] = False
        assert (await client.put("/api/stores/plati", json=plati)).status_code == 200

        assert (await client.delete("/api/stores/ggsel")).status_code == 200
        assert (
            await client.post(
                "/api/stores",
                json={
                    "id": "ggsel",
                    "name": "Fake GGSel",
                    "kind": "custom_html",
                    "url_template": "https://example.com/search?q={query}",
                    "default_currency": "RUB",
                },
            )
        ).status_code == 409

        rr = await client.post("/api/stores/restore-builtins")
        assert rr.status_code == 200
        rr_json = rr.json()
        assert rr_json["ok"] is True
        assert rr_json["restored"] == 1
        restored_ids = {s["id"]: s for s in rr_json["stores"]}
        assert restored_ids["ggsel"]["is_builtin"] is True
        assert restored_ids["plati"]["enabled"] is False

        # Custom store and account can be deleted
        assert (await client.delete("/api/stores/my_shop")).status_code == 200
        assert (await client.delete(f"/api/accounts/{acc_id}")).status_code == 200


@pytest.mark.asyncio
async def test_multi_region_search_with_mocked_openrouter_and_wishlist(tmp_path: Path):
    def or_handler(request: httpx.Request) -> httpx.Response:
        if request.url.path.endswith("/models"):
            return httpx.Response(200, json={"data": [{"id": "nvidia/nemotron-3.5-super-vl:free", "supported_parameters": ["response_format", "reasoning"], "pricing": {"prompt": "0", "completion": "0"}}]})
        content = json.dumps(
            {
                "verdicts": [
                    {"offer_id": "plati:ru", "is_valid_steam_game": True, "edition_tier": "standard", "delivery_type": "key", "region_tag": "RU_CIS", "reason": "ok_ru"},
                    {"offer_id": "plati:kz", "is_valid_steam_game": True, "edition_tier": "standard", "delivery_type": "key", "region_tag": "CIS_NO_RU", "reason": "cis_excl_ru"},
                    {"offer_id": "plati:deluxe", "is_valid_steam_game": True, "edition_tier": "expanded", "delivery_type": "key", "region_tag": "RU_CIS", "reason": "ok_deluxe"},
                ]
            }
        )
        return httpx.Response(200, json={"model": "nvidia/nemotron-3.5-super-vl:free", "choices": [{"message": {"content": content}}]})

    or_client = OpenRouterClient(transport=httpx.MockTransport(or_handler))
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "test.db", openrouter_client=or_client, fx_converter=fx)

    fake_offers = [
        Offer(offer_id="plati:ru", query="Helldivers 2", source="plati", source_name="Plati", title="Helldivers 2 RU", price_rub=2500, url="https://plati.market/itm/1"),
        Offer(offer_id="plati:kz", query="Helldivers 2", source="plati", source_name="Plati", title="Helldivers 2 KZ/CIS без РФ", price_rub=1500, url="https://plati.market/itm/2"),
        Offer(offer_id="plati:deluxe", query="Helldivers 2", source="plati", source_name="Plati", title="Helldivers 2 Super Citizen RU", price_rub=2750, url="https://plati.market/itm/3"),
    ]
    fake_meta = StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=3)

    async def fake_run_store(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "plati":
            return fake_offers, fake_meta, []
        if store.id == "steam_official":
            return [], StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok"), [
                SteamRegionalPrice(region="RU", currency="RUB", available=False, note="Blocked"),
                SteamRegionalPrice(region="KZ", currency="KZT", native_price=18000, price_rub=3240, available=True),
            ]
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        await client.put("/api/settings", json={"api_key": "sk-or-test-key", "edition_delta_pct": 15})
        with patch.object(app.state.service, "_run_store", side_effect=fake_run_store), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0, "KZT": 0.18}, "cbr"))
        ):
            sr = await client.post("/api/search", json={"query": "Helldivers 2", "search_mode": "compare_all", "matcher_mode": "hybrid_all"})
            assert sr.status_code == 200
            data = sr.json()
            assert data["best_standard"]["offer"]["offer_id"] == "plati:ru"
            # Deluxe 2750 <= 2500 * 1.15 (2875) -> recommended!
            assert data["recommended_edition"]["offer"]["offer_id"] == "plati:deluxe"
            # Other region KZ 1500 saves 1000 RUB (40%)!
            assert data["best_other_region"]["offer"]["offer_id"] == "plati:kz"
            assert data["other_region_savings_rub"] == 1000.0
            assert data["other_region_savings_pct"] == 40.0
            assert "Твинк (Казахстан)" in data["best_other_region"]["verdict"]["matched_accounts"]

            # History saved automatically
            hist = (await client.get("/api/history")).json()
            assert len(hist) == 1
            assert hist[0]["query"] == "Helldivers 2"

            # Add to wishlist
            wl = await client.post("/api/wishlist", json={"query": "Helldivers 2", "target_price_rub": 2000})
            assert wl.status_code == 200
            assert len((await client.get("/api/wishlist")).json()) == 1


@pytest.mark.asyncio
async def test_custom_openai_compatible_provider_and_local_ollama(tmp_path: Path):
    seen_urls: list[str] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen_urls.append(str(request.url))
        if request.url.path.endswith("/models"):
            return httpx.Response(200, json={"data": [{"id": "deepseek-chat"}, {"id": "qwen2.5:7b"}]})
        content = json.dumps(
            {
                "verdicts": [
                    {
                        "offer_id": "test:1",
                        "is_valid_steam_game": True,
                        "edition_tier": "standard",
                        "delivery_type": "gift",
                        "region_tag": "RU_CIS",
                        "reason": "ok",
                    }
                ]
            }
        )
        return httpx.Response(200, json={"model": "deepseek-chat", "choices": [{"message": {"content": content}}]})

    or_client = OpenRouterClient(transport=httpx.MockTransport(handler))
    app = create_app(db_path=tmp_path / "test.db", openrouter_client=or_client)
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        # Save custom aggregator provider (free_only=True should NOT block non-:free model on non-OpenRouter URL)
        rs = await client.put(
            "/api/settings",
            json={
                "api_provider": "deepseek",
                "api_base_url": "https://api.deepseek.com/v1/",
                "api_key": "sk-deepseek-secret-1234",
                "model": "deepseek-chat",
                "free_only": True,
            },
        )
        assert rs.status_code == 200
        assert rs.json()["api_base_url"] == "https://api.deepseek.com/v1"

        # Load models from custom aggregator
        rm = await client.post("/api/llm/models", json={"api_base_url": "https://api.deepseek.com/v1"})
        assert rm.status_code == 200
        assert any(m["id"] == "deepseek-chat" for m in rm.json()["models"])

        # Test connection against custom aggregator
        rt = await client.post("/api/openrouter/test", json={})
        assert rt.status_code == 200
        assert rt.json()["ok"] is True
        assert any(u.startswith("https://api.deepseek.com/v1/chat/completions") for u in seen_urls)

        # Local Ollama works WITHOUT any API key
        rt_local = await client.post(
            "/api/openrouter/test",
            json={"api_key": "", "api_base_url": "http://127.0.0.1:11434/v1", "model": "qwen2.5:7b"},
        )
        assert rt_local.status_code == 200
        assert rt_local.json()["ok"] is True
        assert any(u.startswith("http://127.0.0.1:11434/v1/chat/completions") for u in seen_urls)


@pytest.mark.asyncio
async def test_settings_export_with_and_without_keys_and_import(tmp_path: Path):
    app1 = create_app(db_path=tmp_path / "src.db")
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app1), base_url="http://test", headers={"X-SDH-Client": "1"}) as c1:
        await c1.put(
            "/api/settings",
            json={
                "api_provider": "deepseek",
                "api_base_url": "https://api.deepseek.com/v1",
                "api_key": "sk-secret-llm-key-9999",
                "steam_api_key": "STEAM-SECRET-KEY-8888",
                "model": "deepseek-chat",
                "edition_delta_pct": 22,
            },
        )
        await c1.post(
            "/api/stores",
            json={
                "id": "custom_shop_export",
                "name": "Custom Export Shop",
                "kind": "custom_html",
                "url_template": "https://shop.example/search?q={query}",
                "default_currency": "RUB",
            },
        )
        await c1.post(
            "/api/accounts",
            json={"name": "Твинк (Турция)", "region": "TR", "currency": "TRY"},
        )

        # Export WITHOUT keys
        r_no_keys = await c1.get("/api/settings/export?include_keys=false")
        assert r_no_keys.status_code == 200
        cfg_no_keys = r_no_keys.json()
        assert cfg_no_keys["includes_keys"] is False
        assert "api_key" not in cfg_no_keys["settings"]
        assert "steam_api_key" not in cfg_no_keys["settings"]
        assert cfg_no_keys["settings"]["model"] == "deepseek-chat"
        assert cfg_no_keys["settings"]["edition_delta_pct"] == 22
        assert any(s["id"] == "custom_shop_export" for s in cfg_no_keys["stores"])
        assert any(a["name"] == "Твинк (Турция)" for a in cfg_no_keys["accounts"])

        # Export WITH keys
        r_with_keys = await c1.get("/api/settings/export?include_keys=true")
        assert r_with_keys.status_code == 200
        cfg_with_keys = r_with_keys.json()
        assert cfg_with_keys["includes_keys"] is True
        assert cfg_with_keys["settings"]["api_key"] == "sk-secret-llm-key-9999"
        assert cfg_with_keys["settings"]["steam_api_key"] == "STEAM-SECRET-KEY-8888"

    # Import WITH keys into a fresh DB
    app2 = create_app(db_path=tmp_path / "dst.db")
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app2), base_url="http://test", headers={"X-SDH-Client": "1"}) as c2:
        r_imp = await c2.post("/api/settings/import", json={"config": cfg_with_keys, "import_keys": True})
        assert r_imp.status_code == 200
        res = r_imp.json()
        assert res["ok"] is True
        assert res["keys_imported"] is True
        assert res["settings"]["has_api_key"] is True
        assert res["settings"]["has_steam_api_key"] is True
        assert res["settings"]["model"] == "deepseek-chat"
        assert any(s["id"] == "custom_shop_export" for s in res["stores"])
        assert any(a["name"] == "Твинк (Турция)" for a in res["accounts"])

        # Importing keyless config over existing DB must NOT wipe already saved keys (same origin)
        r_imp2 = await c2.post("/api/settings/import", json={"config": cfg_no_keys, "import_keys": True})
        assert r_imp2.status_code == 200
        assert r_imp2.json()["keys_imported"] is False
        assert r_imp2.json()["settings"]["has_api_key"] is True
        assert r_imp2.json()["settings"]["has_steam_api_key"] is True


def test_prefilter_plural_and_foreign_title_wrapper():
    from deal_hunter.matchers.rules import hard_prefilter_offer

    # Serial Cleaners vs Serial Cleaner
    bad_sc = Offer(offer_id="p1", query="Serial Cleaners", source="plati", title="Serial Cleaner (STEAM KEY/REGION FREE)", price_rub=36, url="https://plati.market/itm/1")
    ok_sc = Offer(offer_id="p2", query="Serial Cleaners", source="plati", title="Serial Cleaners⚡АВТОДОСТАВКА Steam Россия", price_rub=344, url="https://plati.market/itm/2")
    ok_sc2 = Offer(offer_id="p3", query="Serial Cleaners", source="steampay", title="Serial Cleaners Экшены", price_rub=913, url="https://steampay.com/game/serial-cleaners")
    assert hard_prefilter_offer("Serial Cleaners", bad_sc).reason == "prefilter:plural_mismatch"
    assert hard_prefilter_offer("Serial Cleaners", ok_sc) is None
    assert hard_prefilter_offer("Serial Cleaners", ok_sc2) is None

    # Wartorn vs Quest For Wartorn Brotherhood
    bad_wt = Offer(offer_id="w1", query="Wartorn", source="plati", title="Quest For Wartorn Brotherhood STEAM KEY REGION FREE", price_rub=15, url="https://plati.market/itm/3")
    ok_wt = Offer(offer_id="w2", query="Wartorn", source="plati", title="Wartorn STEAM АВТО RU/UA/KZ/СНГ", price_rub=1356, url="https://plati.market/itm/4")
    assert hard_prefilter_offer("Wartorn", bad_wt).reason == "prefilter:different_game_title"
    assert hard_prefilter_offer("Wartorn", ok_wt) is None

    # EXODUS vs Metro Exodus
    bad_ex = Offer(offer_id="e1", query="EXODUS", source="plati", title="Metro Exodus Select Edition Steam RU Auto", price_rub=153, url="https://plati.market/itm/5")
    assert hard_prefilter_offer("EXODUS", bad_ex).reason == "prefilter:different_game_title"
    assert hard_prefilter_offer("Metro Exodus", bad_ex) is None


@pytest.mark.asyncio
async def test_lone_price_anomaly_excluded_but_confirmed_deep_discount_kept(tmp_path: Path):
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "anom.db", fx_converter=fx)
    steam_rows = [
        SteamRegionalPrice(region="RU", currency="RUB", app_id=1296660, native_price=1200.0, price_rub=1200.0, title="Wartorn", url="https://store.steampowered.com/app/1296660/", available=True)
    ]
    steam_offers = [
        Offer(offer_id="steam_official:RU:1296660", query="Wartorn", source="steam_official", source_name="Steam Store (RU)", title="Wartorn [Steam Official RU]", price_rub=1200.0, url="https://store.steampowered.com/app/1296660/", raw_meta={"steam_official_region": "RU", "region_tag": "RU_ONLY", "steam_app_id": 1296660})
    ]

    # Case 1: ONE lone 15 RUB offer alongside a normal 1300 RUB offer -> flagged as anomaly and excluded from best_standard
    lone_plati = [
        Offer(offer_id="plati:lone", query="Wartorn", source="plati", source_name="Plati", title="Wartorn STEAM KEY GLOBAL", price_rub=15.0, url="https://plati.market/itm/10"),
        Offer(offer_id="plati:real", query="Wartorn", source="plati", source_name="Plati", title="Wartorn STEAM GIFT RU", price_rub=1300.0, url="https://plati.market/itm/11"),
    ]

    async def fake_run_lone(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "steam_official":
            return steam_offers, StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok", offers_count=1), steam_rows
        if store.id == "plati":
            return lone_plati, StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=2), []
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        with patch.object(app.state.service, "_run_store", side_effect=fake_run_lone), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))
        ):
            r1 = await client.post("/api/search", json={"query": "Wartorn", "matcher_mode": "deterministic"})
            assert r1.status_code == 200
            d1 = r1.json()
            lone_eval = next(e for e in d1["account_offers"] if e["offer"]["offer_id"] == "plati:lone")
            assert lone_eval["price_anomaly"] is True
            # Best standard must skip the lone anomaly and pick Steam 1200 RUB
            assert d1["best_standard"]["offer"]["offer_id"] == "steam_official:RU:1296660"

    # Case 2: TWO offers confirm the deep discount (150 RUB & 175 RUB) -> NOT anomaly, 150 RUB wins!
    confirmed_plati = [
        Offer(offer_id="plati:low1", query="Wartorn", source="plati", source_name="Plati", title="Wartorn STEAM KEY GLOBAL", price_rub=150.0, url="https://plati.market/itm/20"),
        Offer(offer_id="plati:low2", query="Wartorn", source="plati", source_name="Plati", title="Wartorn STEAM KEY RU", price_rub=175.0, url="https://plati.market/itm/21"),
    ]

    async def fake_run_confirmed(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "steam_official":
            return steam_offers, StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok", offers_count=1), steam_rows
        if store.id == "plati":
            return confirmed_plati, StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=2), []
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        with patch.object(app.state.service, "_run_store", side_effect=fake_run_confirmed), patch.object(
            fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))
        ):
            r2 = await client.post("/api/search", json={"query": "Wartorn", "matcher_mode": "deterministic"})
            assert r2.status_code == 200
            d2 = r2.json()
            low1_eval = next(e for e in d2["account_offers"] if e["offer"]["offer_id"] == "plati:low1")
            assert low1_eval["price_anomaly"] is False
            assert d2["best_standard"]["offer"]["offer_id"] == "plati:low1"


@pytest.mark.asyncio
async def test_wishlist_check_batch_packs_multi_game_llm_and_chunks(tmp_path: Path):
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "batch.db", fx_converter=fx)
    from deal_hunter.models import AppSettingsUpdate, OfferVerdict

    app.state.db.update_settings(
        AppSettingsUpdate(api_key="sk-test", api_base_url="https://api.example.com/v1", model="fast-model")
    )

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app),
        base_url="http://test",
        headers={"X-SDH-Client": "1"},
    ) as client:
        w1 = (await client.post("/api/wishlist", json={"query": "AlphaGame"})).json()
        w2 = (await client.post("/api/wishlist", json={"query": "BetaGame"})).json()

        async def fake_run_store(query: str, store: StoreConfig, rates: dict[str, float]):
            if store.id == "plati":
                return [
                    Offer(
                        offer_id=f"plati:{query}:1",
                        query=query,
                        source="plati",
                        source_name="Plati",
                        title=f"{query} Steam Key",
                        description="Быстро.",
                        price_rub=500.0,
                        url=f"https://plati.market/itm/{query}",
                    )
                ], StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=1), []
            return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

        async def fake_multi(games, **kwargs):
            # Both games packed into one multi-game call
            assert len(games) == 2
            return [
                {
                    "plati:AlphaGame:1": OfferVerdict(
                        offer_id="plati:AlphaGame:1",
                        is_valid_steam_game=True,
                        edition_tier="standard",
                        delivery_type="key",
                        region_tag="GLOBAL",
                        filter_stage="llm",
                        reason="ok",
                    )
                },
                {
                    "plati:BetaGame:1": OfferVerdict(
                        offer_id="plati:BetaGame:1",
                        is_valid_steam_game=True,
                        edition_tier="standard",
                        delivery_type="key",
                        region_tag="RU_CIS",
                        filter_stage="llm",
                        reason="ok",
                    )
                },
            ], {"calls": 1, "retries_429": 0, "errors": 0, "models_used": ["fast-model"], "latency_ms": 12.0}

        with (
            patch.object(app.state.service, "_run_store", side_effect=fake_run_store),
            patch.object(app.state.service.openrouter, "evaluate_offers_multi_game", side_effect=fake_multi) as mock_multi,
            patch.object(fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))),
        ):
            r = await client.post(
                "/api/wishlist/check-batch",
                json={"item_ids": [w1["id"], w2["id"]], "matcher_mode": "hybrid_all"},
            )
            assert r.status_code == 200
            data = r.json()
            assert len(data["results"]) == 2
            assert mock_multi.await_count == 1
            by_id = {x["item_id"]: x for x in data["results"]}
            assert by_id[w1["id"]]["item"]["last_best_price_rub"] == 500.0
            assert by_id[w2["id"]]["item"]["last_best_region"] == "RU_CIS"


@pytest.mark.asyncio
async def test_expanded_edition_cheaper_than_base_is_demoted_to_dlc(tmp_path: Path):
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "exp_dlc.db", fx_converter=fx)
    steam_rows = [
        SteamRegionalPrice(
            region="RU",
            currency="RUB",
            app_id=999111,
            native_price=840.0,
            price_rub=840.0,
            title="over the hill",
            url="https://store.steampowered.com/app/999111/",
            available=True,
        )
    ]
    steam_offers = [
        Offer(
            offer_id="steam_official:RU:999111",
            query="over the hill",
            source="steam_official",
            source_name="Steam Store (RU)",
            title="over the hill [Steam Official RU]",
            price_rub=840.0,
            url="https://store.steampowered.com/app/999111/",
            raw_meta={"steam_official_region": "RU", "region_tag": "RU_ONLY", "steam_app_id": 999111},
        )
    ]
    store_offers = [
        Offer(offer_id="rt:sup", query="over the hill", source="igrovoy_rt", source_name="RT", title="over the hill - Supporter Edition", price_rub=279.0, url="https://rt/1"),
        Offer(offer_id="sp:sup", query="over the hill", source="steampay", source_name="Steampay", title="over the hill - Supporter Edition", price_rub=345.0, url="https://sp/1"),
        Offer(offer_id="pl:sup", query="over the hill", source="plati", source_name="Plati", title="over the hill - Supporter Edition Steam Gift RU", price_rub=372.0, url="https://pl/1"),
        Offer(offer_id="rt:std", query="over the hill", source="igrovoy_rt", source_name="RT", title="over the hill", price_rub=630.0, url="https://rt/2"),
        Offer(offer_id="rt:dlx", query="over the hill", source="igrovoy_rt", source_name="RT", title="over the hill - Deluxe Edition", price_rub=858.0, url="https://rt/3"),
        Offer(offer_id="pl:halluc", query="over the hill", source="plati", source_name="Plati", title="over the hill✅STEAM GIFT AUTO✅RU+МИР", price_rub=859.0, url="https://pl/2"),
    ]

    async def fake_run(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "steam_official":
            return steam_offers, StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok", offers_count=1), steam_rows
        if store.id == "plati":
            return store_offers, StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=len(store_offers)), []
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    from deal_hunter.models import AppSettingsUpdate, OfferVerdict

    app.state.db.update_settings(
        AppSettingsUpdate(api_key="sk-test", api_base_url="https://api.example.com/v1", model="fast-model")
    )

    async def fake_eval(**kwargs):
        return {
            "rt:sup": OfferVerdict(offer_id="rt:sup", is_valid_steam_game=True, edition_tier="expanded", delivery_type="key", region_tag="GLOBAL", filter_stage="llm", reason="ok"),
            "sp:sup": OfferVerdict(offer_id="sp:sup", is_valid_steam_game=True, edition_tier="expanded", delivery_type="key", region_tag="GLOBAL", filter_stage="llm", reason="ok"),
            "pl:sup": OfferVerdict(offer_id="pl:sup", is_valid_steam_game=True, edition_tier="expanded", delivery_type="gift", region_tag="RU_CIS", filter_stage="llm", reason="ok"),
            "rt:std": OfferVerdict(offer_id="rt:std", is_valid_steam_game=True, edition_tier="standard", delivery_type="key", region_tag="GLOBAL", filter_stage="llm", reason="ok"),
            "rt:dlx": OfferVerdict(offer_id="rt:dlx", is_valid_steam_game=True, edition_tier="expanded", delivery_type="key", region_tag="GLOBAL", filter_stage="llm", reason="ok"),
            "pl:halluc": OfferVerdict(offer_id="pl:halluc", is_valid_steam_game=True, edition_tier="expanded", delivery_type="gift", region_tag="RU_CIS", filter_stage="llm", reason="ok"),
        }, {"calls": 1, "retries_429": 0, "errors": 0, "models_used": ["fast-model"], "latency_ms": 5.0}

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app),
        base_url="http://test",
        headers={"X-SDH-Client": "1"},
    ) as client:
        with (
            patch.object(app.state.service, "_run_store", side_effect=fake_run),
            patch.object(app.state.service.openrouter, "evaluate_offers", side_effect=fake_eval),
            patch.object(fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))),
        ):
            r = await client.post("/api/search", json={"query": "over the hill", "matcher_mode": "openrouter_full"})
            assert r.status_code == 200
            d = r.json()
            assert d["best_standard"]["offer"]["offer_id"] == "rt:std"
            assert d["best_expanded"]["offer"]["offer_id"] == "rt:dlx"
            rej_ids = {e["offer"]["offer_id"]: e["verdict"] for e in d["rejected_offers"]}
            for sid in ("rt:sup", "sp:sup", "pl:sup"):
                assert sid in rej_ids
                assert rej_ids[sid]["edition_tier"] == "dlc"
                assert rej_ids[sid]["reason"] == "expanded_cheaper_than_base_dlc"
            acc_ids = {e["offer"]["offer_id"] for e in d["account_offers"]}
            assert "rt:std" in acc_ids
            assert "rt:dlx" in acc_ids
            assert "rt:sup" not in acc_ids
            halluc_eval = next(e for e in d["account_offers"] if e["offer"]["offer_id"] == "pl:halluc")
            assert halluc_eval["verdict"]["edition_tier"] == "standard"


@pytest.mark.asyncio
async def test_price_anomaly_falls_back_to_other_steam_region_when_ru_unavailable(tmp_path: Path):
    fx = FxConverter()
    app = create_app(db_path=tmp_path / "ng4.db", fx_converter=fx)
    steam_rows = [
        SteamRegionalPrice(region="RU", currency="RUB", app_id=2627260, native_price=None, price_rub=None, title="", available=False),
        SteamRegionalPrice(region="UA", currency="UAH", app_id=2627260, native_price=999.0, price_rub=2093.0, title="NINJA GAIDEN 4", url="https://store.steampowered.com/app/2627260/", available=True),
        SteamRegionalPrice(region="KZ", currency="KZT", app_id=2627260, native_price=12000.0, price_rub=2318.0, title="NINJA GAIDEN 4", url="https://store.steampowered.com/app/2627260/", available=True),
    ]
    plati_offers = [
        Offer(offer_id="pl:trap", query="NINJA GAIDEN 4", source="plati", source_name="Plati", title="NINJA GAIDEN 4 | Steam Gift", price_rub=657.0, url="https://pl/trap"),
        Offer(offer_id="pl:ok1", query="NINJA GAIDEN 4", source="plati", source_name="Plati", title="NINJA GAIDEN 4 Steam Gift RU", price_rub=2043.0, url="https://pl/ok1"),
        Offer(offer_id="pl:ok2", query="NINJA GAIDEN 4", source="plati", source_name="Plati", title="NINJA GAIDEN 4 Steam Gift RU", price_rub=2044.0, url="https://pl/ok2"),
    ]

    async def fake_run(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "steam_official":
            return [], StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok", offers_count=0), steam_rows
        if store.id == "plati":
            return plati_offers, StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=3), []
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app),
        base_url="http://test",
        headers={"X-SDH-Client": "1"},
    ) as client:
        with (
            patch.object(app.state.service, "_run_store", side_effect=fake_run),
            patch.object(fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))),
        ):
            r = await client.post("/api/search", json={"query": "NINJA GAIDEN 4", "matcher_mode": "deterministic"})
            assert r.status_code == 200
            d = r.json()
            trap = next(e for e in d["account_offers"] if e["offer"]["offer_id"] == "pl:trap")
            assert trap["price_anomaly"] is True
            assert d["best_standard"]["offer"]["offer_id"] == "pl:ok1"
            assert d["account_offers"][0]["offer"]["offer_id"] == "pl:ok1"
            assert d["account_offers"][-1]["offer"]["offer_id"] == "pl:trap"


@pytest.mark.asyncio
async def test_post_llm_guard_rejects_emoji_prefixed_unrequested_subtitle_dlc(tmp_path: Path):
    from deal_hunter.models import AppSettingsUpdate, OfferVerdict

    fx = FxConverter()
    app = create_app(db_path=tmp_path / "post_llm_dlc.db", fx_converter=fx)
    app.state.db.update_settings(
        AppSettingsUpdate(api_key="sk-test", api_base_url="https://api.example.com/v1", model="fast-model")
    )
    steam_rows = [
        SteamRegionalPrice(
            region="RU",
            currency="RUB",
            app_id=1941540,
            native_price=2140.0,
            price_rub=2140.0,
            title="Mafia: The Old Country",
            url="https://store.steampowered.com/app/1941540/",
            available=True,
        )
    ]
    plati_offers = [
        Offer(
            offer_id="pl:mafia_dlc",
            query="Mafia: The Old Country",
            source="plati",
            source_name="Plati",
            title="\ufe0fMafia: The Old Country - Man of Honor STEAM GIFT",
            price_rub=893.01,
            url="https://pl/mafia_dlc",
        ),
        Offer(
            offer_id="pl:mafia_base",
            query="Mafia: The Old Country",
            source="plati",
            source_name="Plati",
            title="Mafia: The Old Country STEAM GIFT RU",
            price_rub=1999.0,
            url="https://pl/mafia_base",
        ),
    ]

    async def fake_run(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.id == "steam_official":
            return [], StoreRunMeta(store_id="steam_official", store_name="Steam", kind="builtin_steam", status="ok", offers_count=0), steam_rows
        if store.id == "plati":
            return plati_offers, StoreRunMeta(store_id="plati", store_name="Plati", kind="builtin_plati", status="ok", offers_count=2), []
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    async def fake_eval(**kwargs):
        return {
            "pl:mafia_dlc": OfferVerdict(
                offer_id="pl:mafia_dlc",
                is_valid_steam_game=True,
                edition_tier="standard",
                delivery_type="gift",
                region_tag="RU_CIS",
                filter_stage="llm",
                reason="ok",
            ),
            "pl:mafia_base": OfferVerdict(
                offer_id="pl:mafia_base",
                is_valid_steam_game=True,
                edition_tier="standard",
                delivery_type="gift",
                region_tag="RU_CIS",
                filter_stage="llm",
                reason="ok",
            ),
        }, {"calls": 1, "retries_429": 0, "errors": 0, "models_used": ["fast-model"], "latency_ms": 5.0}

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app),
        base_url="http://test",
        headers={"X-SDH-Client": "1"},
    ) as client:
        with (
            patch.object(app.state.service, "_run_store", side_effect=fake_run),
            patch.object(app.state.service.openrouter, "evaluate_offers", side_effect=fake_eval),
            patch.object(fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))),
        ):
            r = await client.post(
                "/api/search",
                json={"query": "Mafia: The Old Country", "matcher_mode": "openrouter_full"},
            )
            assert r.status_code == 200
            d = r.json()
            rej = {e["offer"]["offer_id"]: e["verdict"] for e in d["rejected_offers"]}
            assert "pl:mafia_dlc" in rej
            assert rej["pl:mafia_dlc"]["edition_tier"] == "dlc"
            assert rej["pl:mafia_dlc"]["reason"] == "guard:unrequested_subtitle_or_dlc"
            assert d["best_standard"]["offer"]["offer_id"] == "pl:mafia_base"
