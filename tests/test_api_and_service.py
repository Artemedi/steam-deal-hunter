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
    async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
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
    async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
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

        # Built-in store cannot be deleted
        rb = await client.delete("/api/stores/plati")
        assert rb.status_code == 400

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
    async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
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
    async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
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
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app1), base_url="http://test") as c1:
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
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app2), base_url="http://test") as c2:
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
