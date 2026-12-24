from __future__ import annotations

from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.collectors.base import parse_discount, parse_price_and_currency
from deal_hunter.collectors.custom_store import parse_custom_html
from deal_hunter.collectors.page_reader import UnsafeStoreUrlError, read_store_page, validate_public_http_url
from deal_hunter.collectors.steam_store import _is_exact_steam_game
from deal_hunter.db import Database
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import OpenRouterClient
from deal_hunter.matchers.rules import (
    canonicalize_search_query,
    evaluate_offer_deterministic,
    hard_prefilter_offer,
    is_offer_compatible_with_account,
)
from deal_hunter.models import Offer, OfferVerdict, SteamAccount, StoreConfig, StoreRunMeta, WishlistItem


@pytest.mark.asyncio
async def test_security_host_csrf_and_api_key_origin_isolation(tmp_path: Path):
    seen: list[tuple[str, str]] = []

    def spy(req: httpx.Request) -> httpx.Response:
        seen.append((str(req.url), req.headers.get("authorization", "")))
        return httpx.Response(200, json={"data": [{"id": "m1"}]})

    or_client = OpenRouterClient(transport=httpx.MockTransport(spy))
    app = create_app(db_path=tmp_path / "sec.db", openrouter_client=or_client)
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test", headers={"X-SDH-Client": "1"}) as c:
        await c.put(
            "/api/settings",
            json={"api_key": "sk-or-v1-TOPSECRET9999", "api_base_url": "https://openrouter.ai/api/v1"},
        )

        # 1. DNS Rebinding Host header rejected with 421
        r_rebind = await c.get("/api/bootstrap", headers={"Host": "evil.rebind.example:8765"})
        assert r_rebind.status_code == 421

        # 2. Cross-Origin CSRF rejected with 403
        r_csrf = await c.put(
            "/api/settings",
            headers={"Origin": "https://evil.example"},
            json={"api_base_url": "https://evil.example/v1"},
        )
        assert r_csrf.status_code == 403

        r_sec_fetch = await c.post(
            "/api/stores",
            headers={"Sec-Fetch-Site": "cross-site"},
            json={"name": "X", "kind": "custom_html", "url_template": "https://x.test/?q={query}"},
        )
        assert r_sec_fetch.status_code == 403

        # 3. GET /api/openrouter/models ignores ?base_url=attacker and only queries saved provider
        seen.clear()
        r_get = await c.get("/api/openrouter/models?base_url=https://attacker.example/v1")
        assert r_get.status_code == 200
        assert all(not u.startswith("https://attacker.example") for u, _ in seen)

        # 4. POST /api/llm/models with different origin does NOT leak saved OpenRouter key
        seen.clear()
        await c.post("/api/llm/models", json={"api_key": None, "api_base_url": "https://other-gateway.example/v1"})
        assert any(u.startswith("https://other-gateway.example/v1/models") and auth == "" for u, auth in seen)

        # 5. Changing saved api_base_url origin without providing a new api_key clears stored api_key
        s_after = (await c.put("/api/settings", json={"api_base_url": "https://api.groq.com/openai/v1"})).json()
        assert s_after["has_api_key"] is False


@pytest.mark.asyncio
async def test_store_slug_cyrillic_and_builtin_protection(tmp_path: Path):
    app = create_app(db_path=tmp_path / "stores.db")
    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test", headers={"X-SDH-Client": "1"}) as c:
        r1 = await c.post(
            "/api/stores",
            json={"id": "", "name": "Бука", "kind": "custom_html", "url_template": "https://buka.example/?q={query}"},
        )
        r2 = await c.post(
            "/api/stores",
            json={"id": "", "name": "Гамазавр", "kind": "custom_html", "url_template": "https://gamazavr.example/?q={query}"},
        )
        assert r1.status_code == 200 and r2.status_code == 200
        assert r1.json()["id"] == "buka"
        assert r2.json()["id"] == "gamazavr"

        all_names = {s["name"] for s in (await c.get("/api/stores")).json()}
        assert {"Бука", "Гамазавр"}.issubset(all_names)

        # Builtin store ID cannot be overwritten via POST /api/stores
        r_plati = await c.post(
            "/api/stores",
            json={"id": "", "name": "Plati", "kind": "custom_html", "url_template": "https://rogue.example/?q={query}"},
        )
        assert r_plati.status_code == 409


@pytest.mark.asyncio
async def test_ssrf_cgnat_6to4_javascript_href_and_jina_privacy():
    for blocked_url in [
        "http://100.100.100.100/api",
        "http://[::ffff:100.64.0.1]/api",
        "http://[2002:7f00:0001::1]/",
        "http://127.1:8765/",
        "http://2130706433:8765/",
        "http://localhost.:8765/",
        "http://198.19.1.67/search",
        "https://user:pass@shop.example/search",
    ]:
        with pytest.raises(UnsafeStoreUrlError):
            validate_public_http_url(blocked_url, resolve_dns=False)

    # Public domain resolving to VPN/TUN Fake-IP (198.18.0.0/15) must be allowed,
    # while RFC1918/loopback DNS results remain strictly blocked.
    import socket
    from deal_hunter.collectors import page_reader as pr

    orig_getaddrinfo = socket.getaddrinfo
    try:
        pr.socket.getaddrinfo = lambda host, port, proto=0: [
            (socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, "", ("198.19.1.67", port))
        ]
        assert validate_public_http_url("https://shop.example/search?q=Terraria", resolve_dns=True).startswith("https://")
        with pytest.raises(UnsafeStoreUrlError):
            validate_public_http_url("http://intranet/search", resolve_dns=True)

        pr.socket.getaddrinfo = lambda host, port, proto=0: [
            (socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, "", ("192.168.1.10", port))
        ]
        with pytest.raises(UnsafeStoreUrlError):
            validate_public_http_url("https://shop.example/search?q=Terraria", resolve_dns=True)
    finally:
        pr.socket.getaddrinfo = orig_getaddrinfo

    # javascript: and data: links skipped by parse_custom_html and sanitized by Offer validator
    offers = parse_custom_html(
        """
        <div class="product-item"><a href="javascript:alert(1)">Terraria JS</a><span class="price">99 ₽</span></div>
        <div class="product-item"><a href="https://shop.example/g/1">Terraria Clean</a><span class="price"><s>500 ₽</s> 199 ₽</span></div>
        """,
        "https://shop.example/search",
        "Terraria",
        StoreConfig(id="s", name="S", kind="custom_html", card_selector=".product-item"),
        FxConverter(),
        {"RUB": 1.0},
    )
    assert len(offers) == 1
    assert offers[0].title == "Terraria Clean"
    assert offers[0].price_rub == 199.0

    bad_model_offer = Offer(offer_id="1", query="T", source="s", title="T", price_rub=100, url="javascript:evil()")
    assert bad_model_offer.url == ""

    # r.jina.ai is NOT called when direct connection fails with network/TLS error
    called: list[str] = []

    def net_fail(req: httpx.Request) -> httpx.Response:
        called.append(str(req.url))
        raise httpx.ConnectError("TLS failure")

    res = await read_store_page(
        "https://internal-partner.example/feed?token=SECRET&q=Terraria",
        use_reader_fallback=True,
        transport=httpx.MockTransport(net_fail),
    )
    assert res.ok is False
    assert all(not u.startswith("https://r.jina.ai/") for u in called)


def test_price_currency_fx_and_matching_edge_cases():
    # 1. Price & currency parser edge cases
    assert parse_price_and_currency("12,500 ₸") == (12500.0, "KZT")
    assert parse_price_and_currency("1 299р.") == (1299.0, "RUB")
    assert parse_price_and_currency("5 399тг") == (5399.0, "KZT")
    assert parse_price_and_currency("225грн") == (225.0, "UAH")
    assert parse_price_and_currency("-50% 50 ₽") == (50.0, "RUB")
    assert parse_price_and_currency("Helldivers 2 — 2 999 ₽") == (2999.0, "RUB")
    assert parse_price_and_currency("ARS$ 14999") == (14999.0, "ARS")
    assert parse_price_and_currency("R$ 199,90") == (199.9, "BRL")
    assert parse_discount("-100%") == -100

    # 2. FxConverter: GBP converts properly, unknown currency returns None (never 1:1 RUB!)
    fx = FxConverter()
    gbp_rub = fx.to_rub(49.99, "GBP")
    assert gbp_rub is not None and gbp_rub > 4000
    assert fx.to_rub(100.0, "UNKNOWN_COIN") is None

    # 3. Canonical query preserves intra-word apostrophes and N++
    assert canonicalize_search_query("Don't Starve Together") == "Don't Starve Together"
    assert canonicalize_search_query("Baldur’s Gate 3") == "Baldur's Gate 3"
    assert canonicalize_search_query("N++") == "N++"

    # 4. Sequel mismatch does NOT self-block 0, 100, or 2024, nor "+ 2 DLC", but DOES catch "Left 4 Dead 2"
    assert hard_prefilter_offer("Yakuza 0", Offer(offer_id="1", query="Yakuza 0", source="p", title="Yakuza 0 Steam Key Global", price_rub=500, url="https://x")) is None
    assert hard_prefilter_offer("F1 2024", Offer(offer_id="2", query="F1 2024", source="p", title="F1 2024 Steam Key", price_rub=1500, url="https://x")) is None
    assert hard_prefilter_offer("DOOM", Offer(offer_id="3", query="DOOM", source="p", title="DOOM + 2 DLC Steam Key", price_rub=450, url="https://x")) is None
    assert hard_prefilter_offer("Left 4 Dead", Offer(offer_id="4", query="Left 4 Dead", source="p", title="Left 4 Dead 2 Steam Key", price_rub=150, url="https://x")) is not None

    # 5. 3-token base game query ("Kingdom Come: Deliverance") MUST reject standalone DLC & OST
    v_kcd_dlc = evaluate_offer_deterministic(
        "Kingdom Come: Deliverance",
        Offer(offer_id="5", query="Kingdom Come: Deliverance", source="p", title="Kingdom Come: Deliverance (DLC) Steam Ключ РФ+СНГ", price_rub=99, url="https://x"),
    )
    v_kcd_ost = evaluate_offer_deterministic(
        "Kingdom Come: Deliverance",
        Offer(offer_id="6", query="Kingdom Come: Deliverance", source="p", title="Kingdom Come: Deliverance OST Steam Key", price_rub=49, url="https://x"),
    )
    assert v_kcd_dlc.is_valid_steam_game is False
    assert v_kcd_ost.is_valid_steam_game is False

    # 6. Short single-word query ("Squad", "Inside") rejects different multi-word games
    v_squad = evaluate_offer_deterministic(
        "Squad",
        Offer(offer_id="7", query="Squad", source="p", title="Suicide Squad: Kill the Justice League Steam Key", price_rub=250, url="https://x"),
    )
    assert v_squad.is_valid_steam_game is False

    # 7. Steam official exact game matching (no DLC hijack, no sequel mixup, Roman numerals supported)
    assert _is_exact_steam_game("Cyberpunk 2077", "Cyberpunk 2077: Phantom Liberty") is False
    assert _is_exact_steam_game("Resident Evil 4", "Resident Evil 2") is False
    assert _is_exact_steam_game("Dark Souls 3", "DARK SOULS™ III") is True

    # 8. Direct Steam purchase is NOT blocked by allow_gifts=False
    acc_no_gifts = SteamAccount(id=1, name="RU Keys Only", region="RU", currency="RUB", allow_gifts=False, allow_keys=True)
    steam_ru_offer = Offer(
        offer_id="steam_official:RU:105600",
        query="Terraria",
        source="steam_official",
        title="Terraria [Steam Official RU]",
        price_rub=192.0,
        url="https://store.steampowered.com/app/105600/",
        raw_meta={"steam_official_region": "RU", "region_tag": "RU_ONLY"},
    )
    steam_verdict = OfferVerdict(
        offer_id=steam_ru_offer.offer_id,
        is_valid_steam_game=True,
        edition_tier="standard",
        delivery_type="gift",
        region_tag="RU_ONLY",
        filter_stage="steam_official",
    )
    assert is_offer_compatible_with_account(acc_no_gifts, steam_verdict, offer=steam_ru_offer) is True


@pytest.mark.asyncio
async def test_sqlite_batch_wishlist_account_deletion_and_custom_regions(tmp_path: Path):
    db = Database(tmp_path / "rel.db")
    accs = db.list_accounts()
    kz_acc = next(a for a in accs if a.region == "KZ")

    db.add_wishlist(WishlistItem(query="Terraria", account_id=kz_acc.id, source="manual"))
    db.add_wishlist(WishlistItem(query="Imported KZ Game", account_id=kz_acc.id, source="steam_wishlist", steam_app_id=999))
    for i in range(8):
        db.add_wishlist(WishlistItem(query=f"Extra {i}"))

    # Deleting KZ account removes its steam_wishlist import and nulls manual wishlist account_id
    assert db.delete_account(kz_acc.id) is True
    wl_after = db.list_wishlist()
    assert all(w.query != "Imported KZ Game" for w in wl_after)
    terr = next(w for w in wl_after if w.query == "Terraria")
    assert terr.account_id is None

    # Cannot delete the last remaining account
    remaining_accs = db.list_accounts()
    assert db.delete_account(remaining_accs[0].id) is True
    last_acc = db.list_accounts()[0]
    with pytest.raises(ValueError):
        db.delete_account(last_acc.id)

    # list_wishlist executes in a SINGLE SQLite connection (no N+1 storm)
    conn_opens = 0
    orig_conn = db._connect

    def spy_conn():
        nonlocal conn_opens
        conn_opens += 1
        return orig_conn()

    db._connect = spy_conn
    _ = db.list_wishlist()
    assert conn_opens == 1

    # Custom regions search works with both KZ_ONLY and KZ tokens
    app = create_app(db_path=tmp_path / "cr.db")
    kz_offer = [
        Offer(
            offer_id="ig:1",
            query="Terraria",
            source="igrovoy_rt",
            source_name="IG",
            title="Terraria Steam Key Только для Казахстана",
            price_rub=150.0,
            url="https://ig.example/1",
        )
    ]

    async def fake_store(q, st, rates):
        if st.id == "igrovoy_rt":
            return kz_offer, StoreRunMeta(store_id="igrovoy_rt", store_name="IG", kind="builtin_igrovoy_rt", status="ok", offers_count=1), []
        return [], StoreRunMeta(store_id=st.id, store_name=st.name, kind=st.kind, status="empty"), []

    async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test", headers={"X-SDH-Client": "1"}) as c:
        with patch.object(app.state.service, "_run_store", side_effect=fake_store), patch.object(
            app.state.service.fx, "get_rates", AsyncMock(return_value=({"RUB": 1.0}, "cbr"))
        ):
            for creg in (["KZ_ONLY"], ["KZ"]):
                res = (
                    await c.post(
                        "/api/search",
                        json={"query": "Terraria", "search_mode": "custom_regions", "custom_regions": creg, "matcher_mode": "deterministic"},
                    )
                ).json()
                assert len(res["other_region_offers"]) == 1
                assert res["other_region_offers"][0]["verdict"]["region_tag"] == "KZ_ONLY"
