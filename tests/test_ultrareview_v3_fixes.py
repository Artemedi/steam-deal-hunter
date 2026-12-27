from __future__ import annotations

import asyncio
import json
from pathlib import Path

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.collectors.page_reader import infer_url_template_and_query
from deal_hunter.db import Database
from deal_hunter.matchers.openrouter import OpenRouterClient, _extract_json_obj
from deal_hunter.models import AppSettingsUpdate, LlmProfileCreate, Offer, WishlistItem


def test_ur3_4_extract_json_strips_think_block():
    raw = '<think>Analyzing {"price": 100} and ```json\n{"foo": "bar"}\n```</think>\n{"verdicts": [{"offer_id": "o1", "is_valid_steam_game": true}]}'
    obj = _extract_json_obj(raw)
    assert isinstance(obj.get("verdicts"), list)
    assert obj["verdicts"][0]["offer_id"] == "o1"


def test_ur3_10_infer_url_template_preserves_hostname_and_ignores_case():
    tmpl1, _, _ = infer_url_template_and_query("https://steamkeys.ru/search/steam", "steam")
    assert tmpl1 == "https://steamkeys.ru/search/{query}"

    tmpl2, _, _ = infer_url_template_and_query("https://store.example/search/terraria", "Terraria")
    assert tmpl2 == "https://store.example/search/{query}"


@pytest.mark.asyncio
async def test_ur3_2_single_model_429_retry_and_empty_timeout_message():
    attempts = {"count": 0}

    def handler(req: httpx.Request) -> httpx.Response:
        attempts["count"] += 1
        if attempts["count"] == 1:
            return httpx.Response(429, headers={"Retry-After": "0.2"}, text="rate limited")
        return httpx.Response(
            200,
            json={
                "model": "pg/test-model",
                "choices": [
                    {
                        "message": {
                            "content": json.dumps(
                                {
                                    "verdicts": [
                                        {
                                            "offer_id": "o1",
                                            "is_valid_steam_game": True,
                                            "edition_tier": "standard",
                                            "delivery_type": "key",
                                            "region_tag": "GLOBAL",
                                            "reason": "ok",
                                        }
                                    ]
                                }
                            )
                        }
                    }
                ],
            },
        )

    client = OpenRouterClient(transport=httpx.MockTransport(handler))
    offer = Offer(offer_id="plati:1", query="Terraria", source="plati", title="Terraria Steam Key", price_rub=200.0, url="https://plati.market/itm/1")
    verdicts, meta = await client.evaluate_offers(
        query="Terraria",
        offers=[offer],
        api_key="sk-test",
        model="pg/test-model",
        fallback_models=[],
        free_only=False,
        base_url="https://anymodel.example/v1",
    )
    assert "plati:1" in verdicts
    assert attempts["count"] == 2
    assert meta["retries_429"] == 1

    def timeout_handler(req: httpx.Request) -> httpx.Response:
        raise httpx.ReadTimeout("")

    t_client = OpenRouterClient(transport=httpx.MockTransport(timeout_handler), timeout=65.0)
    verdicts2, meta2 = await t_client.evaluate_offers(
        query="Terraria",
        offers=[offer],
        api_key="sk-test",
        model="pg/test-model",
        fallback_models=[],
        free_only=False,
        base_url="https://anymodel.example/v1",
    )
    assert verdicts2 == {}
    assert "ReadTimeout" in (meta2.get("error") or "")
    assert "timeout>20s" in (meta2.get("error") or "")


def test_ur3_5_ur3_6_ur3_12_profile_key_inherit_manual_wl_and_import_limits(tmp_path: Path):
    db = Database(tmp_path / "ur3.db")

    # Profile inherits rotated/new Settings key when use_current_key=True on update
    db.save_llm_profile(
        LlmProfileCreate(
            name="OR",
            api_provider="openrouter",
            api_base_url="https://openrouter.ai/api/v1",
            api_key="",
            use_current_key=True,
            model="m1",
        )
    )
    db.update_settings(
        AppSettingsUpdate(
            api_provider="openrouter",
            api_base_url="https://openrouter.ai/api/v1",
            api_key="sk-or-v1-newkey1234567890",
        )
    )
    updated = db.save_llm_profile(
        LlmProfileCreate(
            name="OR",
            api_provider="openrouter",
            api_base_url="https://openrouter.ai/api/v1",
            api_key=None,
            use_current_key=True,
            model="m1",
        )
    )
    assert updated.has_api_key is True

    # Manual wishlist item preserves last_checked_at on Steam re-import; steam_wishlist item resets
    acc = db.get_account(None)
    assert acc.id is not None
    manual = db.add_wishlist(WishlistItem(query="Manual Game", account_id=acc.id, steam_app_id=101, source="manual"))
    assert manual.id is not None
    db.update_wishlist_price(manual.id, 300.0, "Steampay", "https://steampay.com/1", "GLOBAL")
    db.upsert_wishlist_from_steam(
        acc.id,
        [{"app_id": 202, "name": "Steam Game", "steam_price_rub": 500.0, "steam_discount_pct": 10}],
    )
    steam_item = next(w for w in db.list_wishlist() if w.steam_app_id == 202)
    assert steam_item.id is not None
    db.update_wishlist_price(steam_item.id, 400.0, "Plati.Market", "https://plati.market/itm/2", "RU_CIS")

    # Re-import both
    db.upsert_wishlist_from_steam(
        acc.id,
        [
            {"app_id": 101, "name": "Manual Game", "steam_price_rub": 350.0, "steam_discount_pct": 0},
            {"app_id": 202, "name": "Steam Game", "steam_price_rub": 500.0, "steam_discount_pct": 10},
        ],
    )
    assert db.get_wishlist_item(manual.id).last_checked_at is not None  # type: ignore[union-attr]
    assert db.get_wishlist_item(steam_item.id).last_checked_at is None  # type: ignore[union-attr]

    # import_config with import_keys=False strips keys from both settings & llm_profiles
    exported = db.export_config(include_keys=True)
    db2 = Database(tmp_path / "ur3_no_keys.db")
    db2.import_config(exported, import_keys=False)
    assert db2.get_public_settings().has_api_key is False
    assert all(not p.has_api_key for p in db2.list_llm_profiles())

    # import_config enforces total DB 30-profile limit atomically
    for i in range(29):
        db.save_llm_profile(
            LlmProfileCreate(
                name=f"P{i}",
                api_provider="ollama",
                api_base_url="http://127.0.0.1:11434/v1",
                model="qwen",
            )
        )
    assert len(db.list_llm_profiles()) == 30
    with pytest.raises(ValueError, match="лимит профилей"):
        db.import_config(
            {
                "llm_profiles": [
                    {
                        "name": "Overflow31",
                        "api_provider": "ollama",
                        "api_base_url": "http://127.0.0.1:11434/v1",
                        "model": "qwen",
                    }
                ]
            }
        )
    assert len(db.list_llm_profiles()) == 30


@pytest.mark.asyncio
async def test_ur3_14_malformed_host_origin_and_version_in_bootstrap(tmp_path: Path):
    app = create_app(db_path=tmp_path / "sec.db")
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://127.0.0.1:8765") as client:
        boot = (await client.get("/api/bootstrap")).json()
        assert boot["version"] == "0.5.3"
        assert boot["update_status"]["current_version"] == "0.5.3"

        r_bad_host = await client.get("/api/bootstrap", headers={"Host": "127.0.0.1:99999"})
        assert r_bad_host.status_code == 421

        r_bad_origin = await client.get("/api/bootstrap", headers={"Origin": "http://127.0.0.1:abc"})
        assert r_bad_origin.status_code == 403

        r_pw = await client.post(
            "/api/openrouter/test",
            headers={"X-SDH-Client": "1"},
            json={"api_base_url": "http://:secret@127.0.0.1:11434/v1"},
        )
        assert r_pw.status_code == 200
        assert r_pw.json()["ok"] is False

        # Concurrent wishlist check endpoint executes cleanly without SQLite lock errors
        w1 = (await client.post("/api/wishlist", headers={"X-SDH-Client": "1"}, json={"query": "Terraria"})).json()
        w2 = (await client.post("/api/wishlist", headers={"X-SDH-Client": "1"}, json={"query": "Hades"})).json()
        r1, r2 = await asyncio.gather(
            client.post(f"/api/wishlist/{w1['id']}/check?matcher_mode=deterministic", headers={"X-SDH-Client": "1"}),
            client.post(f"/api/wishlist/{w2['id']}/check?matcher_mode=deterministic", headers={"X-SDH-Client": "1"}),
        )
        assert r1.status_code == 200 and r2.status_code == 200


def test_python_app_lifespan_with_update_checker_and_sanitizer(tmp_path: Path):
    """Ensure enable_update_checker=True starts and shuts down cleanly (portable launch regression)."""
    from fastapi.testclient import TestClient
    from deal_hunter.app import _parse_stable_semver, _sanitize_release_url, create_app

    assert _parse_stable_semver("v0.5.1") == (0, 5, 1)
    assert _parse_stable_semver("v0.5.1-rc1") is None
    assert _sanitize_release_url("https://github.com/Artemedi/steam-deal-hunter/releases/tag/v0.5.1").endswith("/v0.5.1")
    assert _sanitize_release_url("https://evil.example/x") == "https://github.com/Artemedi/steam-deal-hunter/releases"

    app = create_app(db_path=tmp_path / "lifespan.db", enable_update_checker=True)
    with TestClient(app) as client:
        r = client.get("/api/update-status")
        assert r.status_code == 200
        assert r.json()["current_version"] == "0.5.3"


@pytest.mark.asyncio
async def test_http_503_retry_and_wishlist_fallback_flag(tmp_path: Path):
    attempts = {"count": 0}

    def handler_503(req: httpx.Request) -> httpx.Response:
        attempts["count"] += 1
        if attempts["count"] == 1:
            return httpx.Response(503, json={"error": {"message": "Model busy. Retry in 0.2s."}})
        return httpx.Response(
            200,
            json={
                "model": "pg/deepseek-v4.1-flash",
                "choices": [
                    {
                        "message": {
                            "content": json.dumps(
                                {
                                    "verdicts": [
                                        {
                                            "offer_id": "o1",
                                            "is_valid_steam_game": True,
                                            "edition_tier": "standard",
                                            "delivery_type": "key",
                                            "region_tag": "GLOBAL",
                                            "reason": "ok",
                                        }
                                    ]
                                }
                            )
                        }
                    }
                ],
            },
        )

    client = OpenRouterClient(transport=httpx.MockTransport(handler_503))
    offer = Offer(offer_id="plati:1", query="Terraria", source="plati", title="Terraria Steam Key", price_rub=200.0, url="https://plati.market/itm/1")
    verdicts, _ = await client.evaluate_offers(
        query="Terraria",
        offers=[offer],
        api_key="sk-test",
        model="pg/deepseek-v4.1-flash",
        fallback_models=[],
        free_only=False,
        base_url="https://anymodel.example/v1",
    )
    assert "plati:1" in verdicts
    assert attempts["count"] == 2

    # Wishlist persists last_check_fallback flag
    db = Database(tmp_path / "fb.db")
    item = db.add_wishlist(WishlistItem(query="Retroneer"))
    assert item.id is not None and item.last_check_fallback is False
    db.update_wishlist_price(item.id, 450.0, "Plati.Market", "https://plati.market/itm/1", "RU_CIS", check_fallback=True)
    assert db.get_wishlist_item(item.id).last_check_fallback is True  # type: ignore[union-attr]
    db.update_wishlist_price(item.id, 440.0, "Plati.Market", "https://plati.market/itm/1", "RU_CIS", check_fallback=False)
    assert db.get_wishlist_item(item.id).last_check_fallback is False  # type: ignore[union-attr]
