from __future__ import annotations

import json
from datetime import datetime, timedelta, timezone
from pathlib import Path

import httpx
import pytest

from deal_hunter.collectors.builtins import collect_plati
from deal_hunter.collectors.custom_store import parse_custom_html
from deal_hunter.collectors.steam_history import fetch_steam_historical_low
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.rules import evaluate_offer_deterministic
from deal_hunter.models import (
    AppSettingsUpdate,
    Offer,
    SearchRequest,
    SteamRegionalPrice,
    StoreConfig,
    StoreRunMeta,
)
from deal_hunter.service import DealHunterService


def test_steampay_nested_genre_does_not_pollute_returnal_title():
    html = """
    <a class="catalog-item" href="/game/returnaltm">
      <div class="catalog-item__img"><img alt="Returnal" src="/image/returnaltm.jpg" /></div>
      <div class="catalog-item__name">
        Returnal
        <div class="catalog-item__info">
          <div class="catalog-item__activation"><img alt="STEAM" src="/icons/steam.svg" /></div>
          <div class="catalog-item__genres">Экшены</div>
        </div>
      </div>
      <div class="catalog-item__price">1 193 ₽</div>
    </a>
    <a class="catalog-item" href="/game/returnal-cis-no-rus">
      <div class="catalog-item__name">
        Returnal (СНГ без РФ/РБ)
        <div class="catalog-item__info">
          <div class="catalog-item__activation"><img alt="STEAM" src="/icons/steam.svg" /></div>
          <div class="catalog-item__genres">Экшены</div>
        </div>
      </div>
      <div class="catalog-item__price">985 ₽</div>
    </a>
    """
    store = StoreConfig(
        id="steampay",
        name="Steampay",
        kind="custom_html",
        url_template="https://steampay.com/search?q={query}",
        card_selector="a.catalog-item",
        title_selector=".catalog-item__name",
        price_selector=".catalog-item__price",
        desc_selector=".catalog-item__info",
    )
    offers = parse_custom_html(html, "https://steampay.com/search?q=Returnal", "Returnal", store, FxConverter(), {"RUB": 1.0})
    assert len(offers) == 2
    assert offers[0].title == "Returnal"
    assert "STEAM" in offers[0].description
    assert "Экшены" in offers[0].description
    v0 = evaluate_offer_deterministic("Returnal", offers[0])
    assert v0.is_valid_steam_game is True
    v1 = evaluate_offer_deterministic("Returnal", offers[1])
    assert v1.is_valid_steam_game is True
    assert v1.region_tag == "CIS_NO_RU"


async def test_plati_digiseller_elastic_finds_gifts_and_checks_region_variants():
    def handler(req: httpx.Request) -> httpx.Response:
        if "cataloguer/front/products" in str(req.url):
            term = req.url.params.get("productName", "")
            if "Gift" in term:
                items = [
                    {
                        "product_id": 6429768,
                        "name": [{"locale": "ru-RU", "value": "Returnal Steam Gift RU АВТОДОСТАВКА"}],
                        "name_url": "returnal-steam-gift-ru-autodelivery",
                        "price": 1034.0,
                        "seller_name": "GLTech.gg",
                        "seller_rating": 420.5,
                        "total_sales": 85,
                    }
                ]
            else:
                items = [
                    {
                        "product_id": 1643635,
                        "name": [{"locale": "ru-RU", "value": "Shadowrun Returns Deluxe STEAM KEY"}],
                        "name_url": "shadowrun-returns",
                        "price": 94.0,
                        "seller_name": "NoiseShop",
                    },
                    {
                        "product_id": 5256365,
                        "name": [{"locale": "ru-RU", "value": "Returnal Steam 0% СНГ БЕЗ РФ и РБ"}],
                        "name_url": "returnal-cis",
                        "price": 1099.0,
                        "seller_name": "Game_Haven",
                    },
                ]
            return httpx.Response(200, json={"content": {"items": items}})
        if "products/6429768/data" in str(req.url):
            return httpx.Response(
                200,
                json={
                    "product": {
                        "is_available": 1,
                        "info": "<b>Steam Gift</b> Россия",
                        "options": [
                            {
                                "label": "Регион аккаунта",
                                "variants": [
                                    {"text": "Казахстан", "default": 1, "visible": 1, "modify_value": 0},
                                    {"text": "Россия", "default": 0, "visible": 1, "modify": "+", "modify_value": 150, "modify_type": "RUB"},
                                ],
                            }
                        ],
                    }
                },
            )
        if "products/5256365/data" in str(req.url):
            return httpx.Response(200, json={"product": {"is_available": 0, "info": "Нет в наличии"}})
        return httpx.Response(404)

    store = StoreConfig(id="plati", name="Plati.Market", kind="builtin_plati", limit=10)
    offers, meta = await collect_plati("Returnal", store, transport=httpx.MockTransport(handler))
    assert meta.status == "ok"
    ids = [o.offer_id for o in offers]
    # Exact match gift #6429768 kept and RU modifier applied (+150 RUB); unavailable #5256365 removed
    assert "plati:6429768" in ids
    assert "plati:5256365" not in ids
    gift = next(o for o in offers if o.offer_id == "plati:6429768")
    assert gift.price_rub == 1184.0
    assert "Цена скорректирована под вариант РФ" in gift.description


async def test_other_region_offers_populated_in_account_only_and_rejected_sorted(tmp_path: Path, monkeypatch):
    db = Database(tmp_path / "test.db")
    svc = DealHunterService(db=db)
    db.update_settings(AppSettingsUpdate(default_matcher_mode="deterministic"))

    async def fake_run_store(query: str, store: StoreConfig, rates: dict[str, float]):
        if store.kind == "builtin_steam":
            row_ru = SteamRegionalPrice(
                region="RU", currency="RUB", app_id=1601570, native_price=679.0, original_native_price=1509.0,
                price_rub=679.0, discount_percent=-55, title="The Alters", url="https://store.steampowered.com/app/1601570/", available=True,
            )
            return (
                [
                    Offer(
                        offer_id="steam_official:RU:1601570", query=query, source="steam_official",
                        source_name="Steam Store (RU)", title="The Alters [Steam Official RU]",
                        price_rub=679.0, native_price=679.0, native_currency="RUB", discount_percent=-55,
                        url="https://store.steampowered.com/app/1601570/",
                        raw_meta={"steam_official_region": "RU", "region_tag": "RU_ONLY", "steam_app_id": 1601570},
                    )
                ],
                StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="ok", offers_count=1),
                [row_ru],
            )
        if store.id == "plati":
            return (
                [
                    Offer(offer_id="plati:cis_no_ru", query=query, source="plati", source_name="Plati", title="The Alters Steam Key СНГ без РФ", price_rub=490.0, url="https://plati.market/itm/1"),
                    Offer(offer_id="plati:ru_ok", query=query, source="plati", source_name="Plati", title="The Alters Steam Ключ РФ+СНГ", price_rub=515.0, url="https://plati.market/itm/2"),
                    Offer(offer_id="plati:bad_hi", query=query, source="plati", source_name="Plati", title="The Alters Оффлайн активация", price_rub=299.0, url="https://plati.market/itm/3"),
                    Offer(offer_id="plati:bad_lo", query=query, source="plati", source_name="Plati", title="The Alters Общий аккаунт", price_rub=99.0, url="https://plati.market/itm/4"),
                ],
                StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="ok", offers_count=4),
                [],
            )
        return [], StoreRunMeta(store_id=store.id, store_name=store.name, kind=store.kind, status="empty"), []

    async def fake_hist(*args, **kwargs):
        return None

    monkeypatch.setattr(svc, "_run_store", fake_run_store)
    monkeypatch.setattr("deal_hunter.service.fetch_steam_historical_low", fake_hist)

    resp = await svc.search(SearchRequest(query="The Alters", search_mode="account_only", matcher_mode="deterministic", save_history=False))
    # Valid non-RU offer must appear in other_region_offers even under account_only!
    assert [e.offer.offer_id for e in resp.other_region_offers] == ["plati:cis_no_ru"]
    # Rejected offers sorted ascending by price
    assert [e.offer.price_rub for e in resp.rejected_offers] == [99.0, 299.0]
    # Steam baseline computes full regular price & combined discount vs regular Steam price
    assert resp.steam_baseline is not None
    assert resp.steam_baseline.regular_price_rub == 1509.0
    assert resp.steam_baseline.best_discount_vs_steam_regular_pct == round((1.0 - 515.0 / 1509.0) * 100.0, 1)


async def test_augmented_steam_historical_low_verdicts(tmp_path: Path):
    db = Database(tmp_path / "hist.db")
    fx = FxConverter()
    rates = {"RUB": 1.0, "USD": 82.0}
    now = datetime.now(timezone.utc)

    def mk_transport(low_cut: int, low_reg: float, cur_reg: float, ts: datetime):
        def h(req: httpx.Request) -> httpx.Response:
            return httpx.Response(
                200,
                json={
                    "prices": {
                        "app/1601570": {
                            "current": {"price": {"amount": round(cur_reg * 0.5, 2), "currency": "USD"}, "regular": {"amount": cur_reg, "currency": "USD"}, "cut": 50},
                            "lowest": {"price": {"amount": round(low_reg * (1 - low_cut / 100), 2), "currency": "USD"}, "regular": {"amount": low_reg, "currency": "USD"}, "cut": low_cut, "timestamp": ts.isoformat()},
                        }
                    }
                },
            )
        return httpx.MockTransport(h)

    acc_row = SteamRegionalPrice(
        region="RU", currency="RUB", app_id=1601570, native_price=500.0, original_native_price=1000.0,
        price_rub=500.0, discount_percent=-50, title="Game", available=True,
    )

    # 1. Currently at historical low
    low1 = await fetch_steam_historical_low(1601570, "RU", acc_row, fx, rates, transport=mk_transport(50, 30.0, 30.0, now - timedelta(days=20)))
    assert low1 is not None and low1.hint_code == "at_low" and low1.price_rub == 500.0

    # 2. Recent deeper sale -> wait_recent_sale
    low2 = await fetch_steam_historical_low(1601570, "RU", acc_row, fx, rates, transport=mk_transport(75, 30.0, 30.0, now - timedelta(days=45)))
    assert low2 is not None and low2.hint_code == "wait_recent_sale" and low2.price_rub == 250.0

    # 3. Old deeper sale -> old_record_check_steamdb
    low3 = await fetch_steam_historical_low(1601570, "RU", acc_row, fx, rates, transport=mk_transport(75, 30.0, 30.0, now - timedelta(days=400)))
    assert low3 is not None and low3.hint_code == "old_record_check_steamdb"

    # 4. Base price increased -> base_price_increased
    low4 = await fetch_steam_historical_low(1601570, "RU", acc_row, fx, rates, transport=mk_transport(50, 15.0, 30.0, now - timedelta(days=300)))
    assert low4 is not None and low4.hint_code == "base_price_increased" and low4.regular_price_increased is True

    # Verify SQLite cache helper round-trip
    db.set_steam_history_cache(1601570, "RU", {"lowest": {"cut": 60}})
    assert db.get_steam_history_cache(1601570, "RU") == {"lowest": {"cut": 60}}


def test_debug_mode_and_ui_settings_persistence(tmp_path: Path):
    db = Database(tmp_path / "ui_cfg.db")
    pub0 = db.get_public_settings()
    assert pub0.show_debug_info is False
    assert pub0.show_price_scale is True

    pub1 = db.update_settings(AppSettingsUpdate(show_debug_info=True, show_price_scale=False))
    assert pub1.show_debug_info is True
    assert pub1.show_price_scale is False

    exported = db.export_config(include_keys=False)
    assert exported["settings"]["show_debug_info"] is True
    assert exported["settings"]["show_price_scale"] is False

    db2 = Database(tmp_path / "ui_cfg2.db")
    db2.import_config(exported, import_keys=False)
    pub2 = db2.get_public_settings()
    assert pub2.show_debug_info is True
    assert pub2.show_price_scale is False


@pytest.mark.asyncio
async def test_configurable_history_limit_default_50_and_trimming(tmp_path: Path):
    from deal_hunter.app import create_app
    from deal_hunter.models import AppSettingsUpdate, SearchResponse

    db = Database(tmp_path / "hist_limit.db")
    pub0 = db.get_public_settings()
    assert pub0.history_limit == 50

    acc = db.get_account(None)
    # Save 60 history entries with default limit=50 -> should keep 50 newest
    for i in range(60):
        resp = SearchResponse(
            query=f"Game {i}",
            account=acc,
            search_mode="account_only",
            matcher_mode="deterministic",
            effective_matcher="deterministic",
            created_at="2026-12-24T00:00:00+00:00",
        )
        db.save_search_history(resp)

    items_50 = db.list_history()
    assert len(items_50) == 50
    assert items_50[0].query == "Game 59"
    assert items_50[-1].query == "Game 10"

    # Update limit to 80 and export/import
    pub1 = db.update_settings(AppSettingsUpdate(history_limit=80))
    assert pub1.history_limit == 80
    exported = db.export_config(include_keys=False)
    assert exported["settings"]["history_limit"] == 80

    db2 = Database(tmp_path / "hist_limit2.db")
    db2.import_config(exported, import_keys=False)
    assert db2.get_public_settings().history_limit == 80

    # Verify API /api/history and /api/bootstrap honor configured limit (>20)
    app = create_app(db_path=tmp_path / "hist_limit.db")
    transport = httpx.ASGITransport(app=app)
    async with httpx.AsyncClient(transport=transport, base_url="http://127.0.0.1:8765") as client:
        r_hist = await client.get("/api/history")
        assert r_hist.status_code == 200
        assert len(r_hist.json()) == 50

        r_boot = await client.get("/api/bootstrap")
        assert r_boot.status_code == 200
        boot = r_boot.json()
        assert boot["settings"]["history_limit"] == 80
        assert len(boot["history"]) == 50


@pytest.mark.asyncio
async def test_llm_profiles_crud_activate_ssrf_and_wishlist_concurrency(tmp_path: Path):
    from deal_hunter.app import create_app

    app = create_app(db_path=tmp_path / "profiles.db")
    transport = httpx.ASGITransport(app=app)
    hdrs = {"X-SDH-Client": "1"}
    async with httpx.AsyncClient(transport=transport, base_url="http://127.0.0.1:8765") as client:
        # Default wishlist_concurrency is 3
        boot = (await client.get("/api/bootstrap")).json()
        assert boot["settings"]["wishlist_concurrency"] == 3
        assert boot["llm_profiles"] == []

        # Save active OpenRouter key & update wishlist_concurrency to 5
        r_upd = await client.put(
            "/api/settings",
            headers=hdrs,
            json={
                "api_provider": "openrouter",
                "api_base_url": "https://openrouter.ai/api/v1",
                "api_key": "sk-or-v1-secret-profile-key-1234",
                "model": "nvidia/nemotron-3.5-super-vl:free",
                "wishlist_concurrency": 5,
            },
        )
        assert r_upd.status_code == 200
        assert r_upd.json()["wishlist_concurrency"] == 5

        # Save Profile 1 (inherits current key for same origin!)
        r_p1 = await client.post(
            "/api/llm/profiles",
            headers=hdrs,
            json={
                "name": "OpenRouter Free",
                "api_provider": "openrouter",
                "api_base_url": "https://openrouter.ai/api/v1",
                "use_current_key": True,
                "model": "nvidia/nemotron-3.5-super-vl:free",
                "fallback_models": ["openrouter/free"],
                "free_only": True,
            },
        )
        assert r_p1.status_code == 200
        p1 = r_p1.json()
        assert p1["has_api_key"] is True
        assert "secret-profile" not in p1["api_key_masked"]

        # Save Profile 2 (local Ollama without key)
        r_p2 = await client.post(
            "/api/llm/profiles",
            headers=hdrs,
            json={
                "name": "Local Ollama",
                "api_provider": "ollama",
                "api_base_url": "http://127.0.0.1:11434/v1",
                "model": "qwen2.5:7b",
                "free_only": False,
            },
        )
        assert r_p2.status_code == 200
        p2 = r_p2.json()
        assert p2["has_api_key"] is False

        # SSRF guard blocks cloud metadata / private IP profile URL
        r_bad = await client.post(
            "/api/llm/profiles",
            headers=hdrs,
            json={
                "name": "Evil",
                "api_provider": "custom",
                "api_base_url": "http://169.254.169.254/v1",
                "model": "x",
            },
        )
        assert r_bad.status_code == 400

        # Activate Profile 2 -> switches active settings to Ollama (no key)
        r_act2 = await client.post(f"/api/llm/profiles/{p2['id']}/activate", headers=hdrs)
        assert r_act2.status_code == 200
        s2 = r_act2.json()
        assert s2["api_provider"] == "ollama"
        assert s2["model"] == "qwen2.5:7b"
        assert s2["has_api_key"] is False

        # Activate Profile 1 -> restores OpenRouter + its saved key
        r_act1 = await client.post(f"/api/llm/profiles/{p1['id']}/activate", headers=hdrs)
        assert r_act1.status_code == 200
        s1 = r_act1.json()
        assert s1["api_provider"] == "openrouter"
        assert s1["has_api_key"] is True

        # Export without keys strips profile api_key; export with keys preserves it
        exp_no_keys = (await client.get("/api/settings/export?include_keys=false", headers=hdrs)).json()
        assert exp_no_keys["settings"]["wishlist_concurrency"] == 5
        assert len(exp_no_keys["llm_profiles"]) == 2
        assert all("api_key" not in p for p in exp_no_keys["llm_profiles"])

        exp_with_keys = (await client.get("/api/settings/export?include_keys=true", headers=hdrs)).json()
        p1_exp = next(p for p in exp_with_keys["llm_profiles"] if p["name"] == "OpenRouter Free")
        assert p1_exp["api_key"] == "sk-or-v1-secret-profile-key-1234"

        # Import into fresh DB preserves profiles and wishlist_concurrency
        app2 = create_app(db_path=tmp_path / "profiles2.db")
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app2), base_url="http://127.0.0.1:8765") as c2:
            r_imp = await c2.post(
                "/api/settings/import",
                headers=hdrs,
                json={"config": exp_with_keys, "import_keys": True},
            )
            assert r_imp.status_code == 200
            imp_data = r_imp.json()
            assert imp_data["profiles_imported"] == 2
            assert imp_data["settings"]["wishlist_concurrency"] == 5
            assert len(imp_data["llm_profiles"]) == 2

        # Delete profile
        r_del = await client.delete(f"/api/llm/profiles/{p2['id']}", headers=hdrs)
        assert r_del.status_code == 200
        assert len((await client.get("/api/llm/profiles")).json()) == 1


def test_default_fallback_models_empty_and_steam_reimport_resets_last_checked(tmp_path: Path):
    db = Database(tmp_path / "wl_reset.db")
    assert db.get_public_settings().fallback_models == []

    acc = db.get_account(None)
    assert acc.id is not None
    db.upsert_wishlist_from_steam(
        acc.id,
        [{"app_id": 1601570, "name": "The Alters", "steam_price_rub": 679.0, "steam_discount_pct": 55}],
    )
    items = db.list_wishlist()
    assert len(items) == 1
    item_id = items[0].id
    assert item_id is not None

    # Mark checked
    db.update_wishlist_price(item_id, 515.0, "Plati.Market", "https://plati.market/itm/1", "RU_CIS")
    checked = db.get_wishlist_item(item_id)
    assert checked is not None and checked.last_checked_at is not None

    # Re-importing from Steam resets last_checked_at so batch scan can restart from zero
    db.upsert_wishlist_from_steam(
        acc.id,
        [{"app_id": 1601570, "name": "The Alters", "steam_price_rub": 679.0, "steam_discount_pct": 55}],
    )
    after_reimport = db.get_wishlist_item(item_id)
    assert after_reimport is not None and after_reimport.last_checked_at is None


def test_import_config_accepts_builtin_ggsel_into_legacy_db(tmp_path: Path):
    import sqlite3

    db_path = tmp_path / "legacy.db"
    db = Database(db_path)
    # Simulate legacy DB where ggsel was stored as custom_html with is_builtin=0
    with sqlite3.connect(str(db_path)) as conn:
        conn.execute("UPDATE stores SET kind = 'custom_html', is_builtin = 0 WHERE id = 'ggsel'")
        conn.commit()

    res = db.import_config(
        {
            "stores": [
                {
                    "id": "ggsel",
                    "name": "GGSel",
                    "kind": "builtin_ggsel",
                    "enabled": False,
                    "is_builtin": True,
                    "url_template": "https://ggsel.net/search/{query}",
                    "default_currency": "RUB",
                    "limit": 8,
                }
            ]
        },
        import_keys=False,
    )
    assert res["ok"] is True
    assert res["stores_imported"] == 1
    st = db.get_store("ggsel")
    assert st is not None and st.is_builtin is True and st.kind == "builtin_ggsel"
