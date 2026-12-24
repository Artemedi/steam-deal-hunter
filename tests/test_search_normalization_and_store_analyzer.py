from __future__ import annotations

import json
from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from deal_hunter.app import create_app
from deal_hunter.collectors.page_reader import (
    UnsafeStoreUrlError,
    infer_url_template_and_query,
    read_store_page,
    safe_fetch_url,
    validate_public_http_url,
)
from deal_hunter.collectors.steam_store import fetch_steam_regional_prices
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.openrouter import OpenRouterClient
from deal_hunter.matchers.rules import (
    canonicalize_search_query,
    evaluate_offer_deterministic,
    is_offer_compatible_with_account,
)
from deal_hunter.models import Offer, OfferVerdict, SteamAccount


def test_canonicalize_hyphen_and_dlc_matching():
    variants = [
        "Against the Storm - Keepers of the Stone",
        "Against the Storm — Keepers of the Stone",
        "Against the Storm – Keepers of the Stone",
        "Against the Storm: Keepers of the Stone",
        "«Against the Storm - Keepers of the Stone»",
        "Against the Storm Keepers of the Stone",
    ]
    normalized = {canonicalize_search_query(v) for v in variants}
    assert normalized == {"Against the Storm Keepers of the Stone"}

    dlc_offer = Offer(
        offer_id="plati:101",
        query="Against the Storm Keepers of the Stone",
        source="plati",
        title="Against the Storm - Keepers of the Stone (DLC) Steam Ключ РФ+СНГ",
        price_rub=313.0,
        url="https://plati.market/itm/101",
    )
    base_only_offer = Offer(
        offer_id="plati:102",
        query="Against the Storm Keepers of the Stone",
        source="plati",
        title="Against the Storm Steam Ключ РФ+СНГ",
        price_rub=499.0,
        url="https://plati.market/itm/102",
    )

    # 1. Searching explicitly for the DLC/subtitle accepts the DLC and rejects base-game-only listing
    for q in variants:
        v_dlc = evaluate_offer_deterministic(q, dlc_offer)
        assert v_dlc.is_valid_steam_game is True
        assert v_dlc.edition_tier == "standard"
        assert v_dlc.region_tag == "RU_CIS"

        v_base = evaluate_offer_deterministic(q, base_only_offer)
        assert v_base.is_valid_steam_game is False
        assert v_base.reason == "missing_query_subtitle"

    # 2. Searching for the base game ONLY rejects the standalone DLC
    v_dlc_when_base = evaluate_offer_deterministic("Against the Storm", dlc_offer)
    assert v_dlc_when_base.is_valid_steam_game is False
    assert v_dlc_when_base.edition_tier == "dlc"

    # 3. When LLM classifies an explicitly requested DLC as valid=True + edition_tier='dlc', account compatibility preserves it
    acc_ru = SteamAccount(id=1, name="RU", region="RU", currency="RUB")
    llm_dlc_verdict = OfferVerdict(
        offer_id="plati:101",
        is_valid_steam_game=True,
        edition_tier="dlc",
        delivery_type="key",
        region_tag="RU_CIS",
        filter_stage="llm",
        reason="ok_ru_cis_key",
    )
    assert is_offer_compatible_with_account(acc_ru, llm_dlc_verdict, allow_dlc=False) is False
    assert is_offer_compatible_with_account(acc_ru, llm_dlc_verdict, allow_dlc=True) is True


@pytest.mark.asyncio
async def test_steam_store_search_sends_identical_normalized_term():
    seen_terms: list[str] = []

    def handler(req: httpx.Request) -> httpx.Response:
        seen_terms.append(req.url.params.get("term", ""))
        return httpx.Response(
            200,
            json={
                "items": [
                    {
                        "id": 2784620,
                        "name": "Against the Storm - Keepers of the Stone",
                        "price": {"currency": "RUB", "initial": 64900, "final": 32400},
                    }
                ]
            },
        )

    fx = FxConverter()
    mock_transport = httpx.MockTransport(handler)
    rows1, _, _ = await fetch_steam_regional_prices(
        "Against the Storm - Keepers of the Stone", fx, {"RUB": 1.0}, regions=["RU"], transport=mock_transport
    )
    rows2, _, _ = await fetch_steam_regional_prices(
        "Against the Storm Keepers of the Stone", fx, {"RUB": 1.0}, regions=["RU"], transport=mock_transport
    )

    assert seen_terms[0] == seen_terms[1] == "Against the Storm Keepers of the Stone"
    assert rows1[0].price_rub == rows2[0].price_rub == 324.0


@pytest.mark.asyncio
async def test_ssrf_and_redirect_protection():
    for blocked in [
        "file:///etc/passwd",
        "http://127.0.0.1:8765/api/bootstrap",
        "http://localhost/admin",
        "http://169.254.169.254/latest/meta-data/",
        "http://192.168.1.1/router",
    ]:
        with pytest.raises(UnsafeStoreUrlError):
            validate_public_http_url(blocked, resolve_dns=False)

    # Redirect-hop SSRF blocked
    def redirect_to_loopback(req: httpx.Request) -> httpx.Response:
        return httpx.Response(302, headers={"Location": "http://127.0.0.1:8765/api/settings"})

    with pytest.raises(UnsafeStoreUrlError):
        await safe_fetch_url("https://public-shop.example/search?q=Terraria", transport=httpx.MockTransport(redirect_to_loopback))


def test_infer_url_template_from_search_url():
    tmpl, fetch_url, q = infer_url_template_and_query("https://steampay.com/search?q=Terraria&sort=price")
    assert tmpl == "https://steampay.com/search?q={query}&sort=price"
    assert fetch_url == "https://steampay.com/search?q=Terraria&sort=price"
    assert q == "Terraria"


@pytest.mark.asyncio
async def test_page_reader_spa_fallback_and_antibot_stop():
    # 1. Empty SPA shell triggers reader layer
    def spa_handler(req: httpx.Request) -> httpx.Response:
        url = str(req.url)
        if url.startswith("https://r.jina.ai/"):
            return httpx.Response(
                200,
                headers={"content-type": "text/html"},
                text="""
                <html><body><main>
                  <article class="game-lot"><a href="/g/1"><h3 class="lot-title">Terraria</h3><span class="lot-price">199 ₽</span></a></article>
                  <article class="game-lot"><a href="/g/2"><h3 class="lot-title">Terraria 4-Pack</h3><span class="lot-price">549 ₽</span></a></article>
                </main></body></html>
                """,
            )
        return httpx.Response(200, text="<html><body><div id='root'></div><script src='/app.js'></script></body></html>")

    res = await read_store_page(
        "https://spa-shop.example/search?query=Terraria",
        use_reader_fallback=True,
        transport=httpx.MockTransport(spa_handler),
    )
    assert res.ok is True
    assert res.layer_used == "jina_reader"
    assert res.url_template == "https://spa-shop.example/search?query={query}"
    assert res.distilled is not None
    assert res.distilled.heuristic_config["card_selector"] == "article.game-lot"

    # 2. Anti-bot page stops immediately and NEVER calls reader fallback
    called_urls: list[str] = []

    def antibot_handler(req: httpx.Request) -> httpx.Response:
        called_urls.append(str(req.url))
        return httpx.Response(403, text="<html><head><title>Just a moment...</title></head><body><div class='cf-turnstile'></div></body></html>")

    ab = await read_store_page(
        "https://gated-shop.example/search?q=Terraria",
        use_reader_fallback=True,
        transport=httpx.MockTransport(antibot_handler),
    )
    assert ab.ok is False
    assert ab.antibot_marker is not None
    assert len(called_urls) == 1  # Reader relay was never called


@pytest.mark.asyncio
async def test_api_stores_analyze_with_llm_and_self_healing(tmp_path: Path):
    def llm_handler(req: httpx.Request) -> httpx.Response:
        if req.url.path.endswith("/models"):
            return httpx.Response(
                200,
                json={"data": [{"id": "nvidia/nemotron-3.5-super-vl:free", "supported_parameters": ["response_format"], "pricing": {"prompt": "0", "completion": "0"}}]},
            )
        suggestion = {
            "name": "KeyVault",
            "kind": "custom_html",
            "default_currency": "RUB",
            "card_selector": "div.vault-card",
            "title_selector": "h4.vault-title",
            "price_selector": "span.vault-cost",
            "link_selector": "a.vault-link",
            "desc_selector": "span.vault-region",
            "confidence": "high",
            "explanation": "Обнаружены карточки div.vault-card с ценами в рублях.",
        }
        return httpx.Response(
            200,
            json={"model": "nvidia/nemotron-3.5-super-vl:free", "choices": [{"message": {"content": json.dumps(suggestion)}}]},
        )

    or_client = OpenRouterClient(transport=httpx.MockTransport(llm_handler))
    app = create_app(db_path=tmp_path / "test.db", openrouter_client=or_client)
    transport = httpx.ASGITransport(app=app)

    sample_html = """
    <html><body>
      <div class="catalog">
        <div class="vault-card">
          <a class="vault-link" href="/item/terraria-ru">
            <h4 class="vault-title">Terraria Steam Key</h4>
            <span class="vault-region">РФ + СНГ</span>
            <span class="vault-cost">189 ₽</span>
          </a>
        </div>
        <div class="vault-card">
          <a class="vault-link" href="/item/terraria-gift">
            <h4 class="vault-title">Terraria Steam Gift</h4>
            <span class="vault-region">Global</span>
            <span class="vault-cost">245 ₽</span>
          </a>
        </div>
      </div>
    </body></html>
    """

    async with httpx.AsyncClient(transport=transport, base_url="http://test", headers={"X-SDH-Client": "1"}) as client:
        await client.put("/api/settings", json={"api_key": "sk-or-test-key"})

        resp = await client.post(
            "/api/stores/analyze",
            json={
                "url": "https://keyvault.example/search?q=Terraria",
                "query": "Terraria",
                "raw_content": sample_html,
            },
        )
        assert resp.status_code == 200
        body = resp.json()
        assert body["ok"] is True
        assert body["source_engine"] == "llm"
        assert body["url_template"] == "https://keyvault.example/search?q={query}"
        assert body["suggested_store"]["card_selector"] == "div.vault-card"
        assert body["suggested_store"]["price_selector"] == "span.vault-cost"
        assert body["offers_extracted"] == 2
        assert body["sample_offers"][0]["price_rub"] == 189.0

        # SSRF URL rejected on POST /api/stores
        bad_store = await client.post(
            "/api/stores",
            json={
                "id": "ssrf",
                "name": "Bad",
                "kind": "custom_html",
                "url_template": "http://127.0.0.1:8765/api?q={query}",
            },
        )
        assert bad_store.status_code == 400
