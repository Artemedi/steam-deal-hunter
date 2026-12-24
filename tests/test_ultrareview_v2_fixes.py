from __future__ import annotations

from datetime import datetime, timedelta, timezone
from pathlib import Path

import httpx
import pytest
from fastapi.testclient import TestClient

from deal_hunter.app import create_app
from deal_hunter.collectors.base import parse_discount
from deal_hunter.collectors.builtins import _apply_digiseller_region_options, collect_plati
from deal_hunter.collectors.custom_store import parse_custom_html
from deal_hunter.collectors.page_reader import UnsafeStoreUrlError, validate_public_http_url
from deal_hunter.collectors.steam_history import _build_historical_low, fetch_steam_historical_low
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import _coerce_bool
from deal_hunter.matchers.rules import (
    ACCOUNT_BODY_RE,
    BONUS_FOOTER_RE,
    evaluate_offer_deterministic,
    has_title_mismatch,
)
from deal_hunter.models import (
    AppSettingsUpdate,
    Offer,
    SearchRequest,
    SteamAccount,
    SteamRegionalPrice,
    StoreConfig,
    StoreRunMeta,
    WishlistItem,
)
from deal_hunter.service import DealHunterService

SDH_HEADERS = {"X-SDH-Client": "1"}


def test_ur1_atomic_import_config_and_ssrf_builtin_guard(tmp_path: Path):
    app = create_app(db_path=tmp_path / "ur1.db")
    client = TestClient(app, headers=SDH_HEADERS)
    db: Database = app.state.db

    # 1. Partial failure must NOT leave settings or valid earlier stores mutated
    r_bad = client.post(
        "/api/settings/import",
        json={
            "config": {
                "settings": {"show_debug_info": True},
                "stores": [
                    {"id": "ok_store", "name": "Ok", "kind": "custom_html", "url_template": "https://example.com/?q={query}"},
                    {"id": "bad_store", "name": "Bad", "kind": "custom_html", "limit": 999, "url_template": "https://example.com/?q={query}"},
                ],
            },
            "import_keys": False,
        },
    )
    assert r_bad.status_code == 400
    assert db.get_store("ok_store") is None
    assert db.get_public_settings().show_debug_info is False

    # 2. SSRF URL rejected on import
    r_ssrf = client.post(
        "/api/settings/import",
        json={"config": {"stores": [{"id": "evil", "name": "Evil", "kind": "custom_html", "url_template": "http://127.0.0.1:8765/api/bootstrap?q={query}"}]}},
    )
    assert r_ssrf.status_code == 400
    assert db.get_store("evil") is None

    # 3. is_builtin / kind tampering blocked on both import and PUT
    r_hijack = client.post(
        "/api/settings/import",
        json={"config": {"stores": [{"id": "steampay", "name": "Steampay", "kind": "builtin_plati", "is_builtin": True, "url_template": "https://steampay.com/search?q={query}"}]}},
    )
    assert r_hijack.status_code == 400
    sp = db.get_store("steampay")
    assert sp is not None and sp.is_builtin is False and sp.kind == "custom_html"

    r_put_kind = client.put(
        "/api/stores/steampay",
        json={"id": "steampay", "name": "Steampay", "kind": "builtin_plati", "url_template": "https://steampay.com/search?q={query}"},
    )
    assert r_put_kind.status_code == 400

    # 4. PUT /api/accounts rejects empty name
    acc_id = db.list_accounts()[0].id
    r_acc = client.put(f"/api/accounts/{acc_id}", json={"name": "   ", "region": "RU", "currency": "RUB"})
    assert r_acc.status_code == 400


def test_ur2_csrf_header_and_cross_port_origin_blocked(tmp_path: Path):
    app = create_app(db_path=tmp_path / "ur2.db")
    client = TestClient(app)

    # Missing X-SDH-Client on export and mutating endpoints -> 403
    assert client.get("/api/settings/export?include_keys=true").status_code == 403
    assert client.post("/api/wishlist", json={"query": "Terraria"}).status_code == 403

    # Cross-port localhost Origin -> 403 even with X-SDH-Client
    assert (
        client.get(
            "/api/settings/export?include_keys=true",
            headers={"Host": "127.0.0.1:8765", "Origin": "http://localhost:3000", "Sec-Fetch-Site": "same-site", "X-SDH-Client": "1"},
        ).status_code
        == 403
    )

    # Valid same-origin + X-SDH-Client -> 200
    r_ok = client.get(
        "/api/settings/export?include_keys=false",
        headers={"Host": "127.0.0.1:8765", "Origin": "http://127.0.0.1:8765", "X-SDH-Client": "1"},
    )
    assert r_ok.status_code == 200


def test_ur3_ur4_digiseller_options_and_prefilter_before_enrichment():
    # "Для России" recognized, % modifier applied, negative sign respected
    off1 = Offer(offer_id="p:1", query="Returnal", source="plati", title="Returnal Steam Gift", price_rub=2000.0, url="https://plati.market/itm/1")
    _apply_digiseller_region_options(
        off1,
        {
            "is_available": 1,
            "info": "Gift",
            "options": [{"label": "Регион аккаунта", "variants": [{"text": "Казахстан", "default": 1}, {"text": "Для России", "modify": "+", "modify_value": 25, "modify_type": "%"}]}],
        },
    )
    assert off1.price_rub == 2500.0
    assert "(без РФ)" not in off1.description
    assert evaluate_offer_deterministic("Returnal", off1).region_tag in ("RU_CIS", "RU_ONLY")

    # "Казахстан (кроме РФ)" must NOT be misclassified as RU option
    off2 = Offer(offer_id="p:2", query="Returnal", source="plati", title="Returnal Steam Gift", price_rub=2000.0, url="https://plati.market/itm/2")
    _apply_digiseller_region_options(
        off2,
        {
            "is_available": 1,
            "info": "Gift",
            "options": [{"label": "Регион", "variants": [{"text": "Казахстан (кроме РФ)", "default": 1}, {"text": "Украина"}]}],
        },
    )
    assert "Варианты региона (без РФ):" in off2.description

    # Negative modify string
    off3 = Offer(offer_id="p:3", query="Returnal", source="plati", title="Returnal Steam Gift", price_rub=2000.0, url="https://plati.market/itm/3")
    _apply_digiseller_region_options(
        off3,
        {
            "is_available": 1,
            "info": "Gift",
            "options": [{"label": "Регион", "variants": [{"text": "Казахстан", "default": 1}, {"text": "Россия", "modify": "-300", "modify_value": 300, "modify_type": "RUB"}]}],
        },
    )
    assert off3.price_rub == 1700.0


async def test_ur5_ur7_wishlist_discount_clear_and_steam_history_edge_cases(tmp_path: Path):
    db = Database(tmp_path / "ur5.db")
    wl = db.add_wishlist(WishlistItem(query="SaleGame", last_steam_price_rub=500.0, last_steam_discount_pct=-50))
    db.update_wishlist_price(wl.id, 900.0, "Plati", "https://plati.market/itm/1", "RU_CIS", steam_price_rub=1000.0, steam_discount_pct=None, seller="TopSeller", delivery="key")
    wla = db.get_wishlist_item(wl.id)
    assert wla is not None
    assert wla.last_steam_price_rub == 1000.0
    assert wla.last_steam_discount_pct is None
    assert wla.last_best_seller == "TopSeller"
    assert wla.last_best_delivery == "key"

    # Unavailable region must NOT suggest waiting for a Steam sale
    now = datetime.now(timezone.utc)
    low_unavail = _build_historical_low(
        1649240,
        {"current": {"regular": {"amount": 59.99, "currency": "USD"}}, "lowest": {"price": {"amount": 19.79, "currency": "USD"}, "regular": {"amount": 59.99, "currency": "USD"}, "cut": 67, "timestamp": (now - timedelta(days=30)).isoformat()}},
        None,
        FxConverter(),
        {"RUB": 1.0, "USD": 82.0},
    )
    assert low_unavail is not None
    assert low_unavail.hint_code != "wait_recent_sale"
    assert "Нет в Steam вашего региона" in low_unavail.hint_label

    # Same currency exact rounding (679.0 instead of 679.6)
    acc_rub = SteamRegionalPrice(region="RU", currency="RUB", app_id=1, native_price=1699.0, original_native_price=1699.0, price_rub=1699.0, discount_percent=None, title="G", available=True)
    low_exact = _build_historical_low(
        1,
        {"current": {"regular": {"amount": 1699.0, "currency": "RUB"}}, "lowest": {"price": {"amount": 679.0, "currency": "RUB"}, "regular": {"amount": 1699.0, "currency": "RUB"}, "cut": 60, "timestamp": (now - timedelta(days=10)).isoformat()}},
        acc_rub,
        FxConverter(),
        {"RUB": 1.0},
    )
    assert low_exact is not None and low_exact.price_rub == 679.0

    # Stale cache fallback on HTTP error
    db.set_steam_history_cache(777, "RU", {"current": {"regular": {"amount": 1000.0, "currency": "RUB"}}, "lowest": {"price": {"amount": 500.0, "currency": "RUB"}, "regular": {"amount": 1000.0, "currency": "RUB"}, "cut": 50, "timestamp": now.isoformat()}})
    fail_transport = httpx.MockTransport(lambda req: httpx.Response(503))
    low_cached = await fetch_steam_historical_low(777, "RU", acc_rub, FxConverter(), {"RUB": 1.0}, db=db, transport=fail_transport)
    assert low_cached is not None and low_cached.price_rub == 500.0


def test_ur6_ur8_ur11_p3_parsing_and_guards():
    # UR-6: BONUS_FOOTER_RE must not erase ACCOUNT_BODY_RE on following/inline text
    desc_inj = "Бонус: случайная игра!\nОффлайн режим, логин и пароль от общего аккаунта Steam."
    assert ACCOUNT_BODY_RE.search(desc_inj)
    assert ACCOUNT_BODY_RE.search(BONUS_FOOTER_RE.sub("", desc_inj))

    # UR-8: generic [class*='info'] inside title_el must NOT be stripped
    offs = parse_custom_html(
        '<div class="product-card"><a href="/g/1"><div class="product-title"><span class="game-info">Cyberpunk 2077</span> <span class="tag">PC</span></div><span class="price">999 ₽</span></a></div>',
        "https://shop.example/search",
        "Cyberpunk 2077",
        StoreConfig(id="s", name="S", kind="custom_html", card_selector=".product-card", title_selector=".product-title"),
        FxConverter(),
        {"RUB": 1.0},
    )
    assert len(offs) == 1
    assert "Cyberpunk 2077" in offs[0].title

    # UR-11: LLM stringified boolean coercion
    assert _coerce_bool("false") is False
    assert _coerce_bool("0") is False
    assert _coerce_bool(False) is False
    assert _coerce_bool("true") is True
    assert _coerce_bool(True) is True

    # P3: Unicode minus in parse_discount & possessive apostrophe tolerance
    assert parse_discount("−55%") == -55
    assert parse_discount("–30%") == -30
    assert has_title_mismatch("Baldur's Gate 3", "Baldur Gate 3 Steam Key") is None


def test_ur15_ipv4_mapped_vpn_fake_ip_and_llm_base_url_validation(tmp_path: Path):
    import socket
    from deal_hunter.collectors import page_reader as pr

    orig = socket.getaddrinfo
    try:
        pr.socket.getaddrinfo = lambda host, port, proto=0: [
            (socket.AF_INET6, socket.SOCK_STREAM, socket.IPPROTO_TCP, "", ("::ffff:198.19.1.67", port, 0, 0))
        ]
        assert validate_public_http_url("https://shop.example/search?q=Terraria", resolve_dns=True).startswith("https://")
    finally:
        pr.socket.getaddrinfo = orig

    app = create_app(db_path=tmp_path / "ur15.db")
    client = TestClient(app, headers=SDH_HEADERS)
    r_lan = client.put("/api/settings", json={"api_base_url": "http://192.168.1.1/v1"})
    assert r_lan.status_code == 400
    r_local = client.put("/api/settings", json={"api_base_url": "http://127.0.0.1:11434/v1"})
    assert r_local.status_code == 200
