from __future__ import annotations

import re
import time
from urllib.parse import quote, quote_plus, urlencode, urljoin

import httpx
from bs4 import BeautifulSoup

from deal_hunter.collectors.base import (
    DEFAULT_HEADERS,
    detect_antibot_challenge,
    parse_discount,
    parse_price_and_currency,
)
from deal_hunter.matchers.rules import canonicalize_search_query
from deal_hunter.models import Offer, StoreConfig, StoreRunMeta


def _slug_platform_hint(href: str, img_src: str) -> str | None:
    text = f"{href} {img_src}".lower()
    for token, label in [
        ("gog-com", "GOG"),
        ("-gog", "GOG"),
        ("epic-games", "Epic Games"),
        ("vk-play", "VK Play"),
        ("rockstar", "Rockstar Social Club"),
        ("ubisoft", "Ubisoft Connect"),
        ("ea-app", "EA App"),
        ("origin", "EA App"),
        ("battle-net", "Battle.net"),
        ("xbox", "Xbox"),
        ("playstation", "PlayStation"),
        ("-ps4", "PlayStation"),
        ("-ps5", "PlayStation"),
        ("nintendo", "Nintendo"),
        ("microsoft-store", "Microsoft Store"),
        ("steam", "Steam"),
    ]:
        if token in text:
            return label
    return None


async def collect_plati(query: str, store: StoreConfig, timeout: float = 15.0) -> tuple[list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    params = urlencode(
        {
            "query": search_term,
            "pagesize": store.limit,
            "pagenum": 1,
            "visibleOnly": "true",
            "response": "json",
        }
    )
    headers = {**DEFAULT_HEADERS, "Accept": "application/json"}
    last_err: str | None = None
    last_status: int | None = None

    async with httpx.AsyncClient(timeout=timeout, follow_redirects=True, headers=headers) as client:
        for base in ("https://plati.io/api/search.ashx", "https://plati.market/api/search.ashx"):
            try:
                resp = await client.get(f"{base}?{params}")
                last_status = resp.status_code
                if resp.status_code != 200:
                    marker = detect_antibot_challenge(resp.status_code, resp.text)
                    if marker:
                        return [], StoreRunMeta(
                            store_id=store.id,
                            store_name=store.name,
                            kind=store.kind,
                            status="blocked_antibot",
                            http_status=resp.status_code,
                            latency_ms=round((time.perf_counter() - started) * 1000, 1),
                            error_detail=marker,
                        )
                    last_err = f"HTTP {resp.status_code}"
                    continue

                items = resp.json().get("items") or []
                offers: list[Offer] = []
                for item in items[: store.limit]:
                    item_id = item.get("id")
                    name = (item.get("name") or item.get("name_eng") or "").strip()
                    desc = (item.get("description") or item.get("description_eng") or "").strip()
                    price_raw = item.get("price_rur")
                    try:
                        price_rub = float(price_raw) if price_raw is not None else None
                    except (TypeError, ValueError):
                        price_rub = None
                    try:
                        s_rating = float(item["seller_rating"]) if item.get("seller_rating") not in (None, "") else None
                    except (TypeError, ValueError):
                        s_rating = None
                    try:
                        n_sold = int(float(item["numsold"])) if item.get("numsold") not in (None, "") else None
                    except (TypeError, ValueError):
                        n_sold = None
                    offers.append(
                        Offer(
                            offer_id=f"{store.id}:{item_id}",
                            query=query,
                            source=store.id,
                            source_name=store.name,
                            title=name,
                            description=desc[:1400],
                            price_rub=price_rub,
                            native_price=price_rub,
                            native_currency="RUB",
                            url=item.get("url") or f"https://plati.market/itm/{item_id}",
                            seller=item.get("seller_name"),
                            seller_rating=s_rating,
                            num_sold=n_sold,
                        )
                    )
                return offers, StoreRunMeta(
                    store_id=store.id,
                    store_name=store.name,
                    kind=store.kind,
                    status="ok" if offers else "empty",
                    http_status=200,
                    latency_ms=round((time.perf_counter() - started) * 1000, 1),
                    offers_count=len(offers),
                )
            except Exception as exc:
                last_err = f"{type(exc).__name__}: {exc}"

    return [], StoreRunMeta(
        store_id=store.id,
        store_name=store.name,
        kind=store.kind,
        status="error",
        http_status=last_status,
        latency_ms=round((time.perf_counter() - started) * 1000, 1),
        error_detail=last_err,
    )


async def collect_igrovoy_rt(query: str, store: StoreConfig, timeout: float = 15.0) -> tuple[list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    base_url = "https://igrovoy.rt.ru"
    url = f"{base_url}/search?search={quote_plus(search_term)}"
    try:
        async with httpx.AsyncClient(timeout=timeout, follow_redirects=True, headers=DEFAULT_HEADERS) as client:
            resp = await client.get(url)
        latency = round((time.perf_counter() - started) * 1000, 1)
        marker = detect_antibot_challenge(resp.status_code, resp.text)
        if marker:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="blocked_antibot",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail=marker,
            )
        if resp.status_code != 200:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="error",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail=f"HTTP {resp.status_code}",
            )
        soup = BeautifulSoup(resp.text, "lxml")
        seen: set[str] = set()
        offers: list[Offer] = []
        for card in soup.select('[class*="productCardWrapper"]'):
            link = card.select_one('a[href^="/catalog/games/"]')
            if not link:
                continue
            href = link.get("href", "").strip()
            if not href or href in seen:
                continue
            seen.add(href)
            title = link.get_text(" ", strip=True)
            if not title:
                img = card.select_one("img[alt]")
                title = img.get("alt", "").strip() if img else ""
            if not title:
                continue
            price_el = card.select_one('[class*="productCardPrice"]')
            price_rub: float | None = None
            orig_rub: float | None = None
            if price_el:
                spans = [s.get_text(" ", strip=True) for s in price_el.select("span")]
                vals = [parse_price_and_currency(t, "RUB")[0] for t in spans if "₽" in t or "руб" in t.lower()]
                vals = [v for v in vals if v is not None]
                if vals:
                    price_rub = vals[0]
                    if len(vals) >= 2 and vals[1] > price_rub:
                        orig_rub = vals[1]
                if price_rub is None:
                    price_rub, _ = parse_price_and_currency(price_el.get_text(" ", strip=True), "RUB")
            marker_el = card.select_one('[class*="markerText"]')
            discount = parse_discount(marker_el.get_text(" ", strip=True) if marker_el else None)
            img_el = card.select_one("img[src]")
            plat_hint = _slug_platform_hint(href, img_el.get("src", "") if img_el else "")
            m_id = re.search(r"/catalog/games/(\d+)/", href)
            item_id = m_id.group(1) if m_id else href.rstrip("/").split("/")[-1]
            desc = f"Ростелеком Игры. Платформа (по карточке): {plat_hint or 'неизвестно'}."
            offers.append(
                Offer(
                    offer_id=f"{store.id}:{item_id}",
                    query=query,
                    source=store.id,
                    source_name=store.name,
                    title=title,
                    description=desc,
                    price_rub=price_rub,
                    native_price=price_rub,
                    native_currency="RUB",
                    original_price_rub=orig_rub,
                    discount_percent=discount,
                    url=urljoin(base_url, href),
                    seller="Ростелеком Игры",
                    raw_meta={"href": href, "slug_platform_hint": plat_hint},
                )
            )
            if len(offers) >= store.limit:
                break
        return offers, StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="ok" if offers else "empty",
            http_status=200,
            latency_ms=latency,
            offers_count=len(offers),
        )
    except Exception as exc:
        return [], StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="error",
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            error_detail=f"{type(exc).__name__}: {exc}",
        )


async def collect_iwillplay(query: str, store: StoreConfig, timeout: float = 15.0) -> tuple[list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    url = f"https://iwillplay.ru/games?search={quote_plus(search_term)}"
    try:
        async with httpx.AsyncClient(timeout=timeout, follow_redirects=True, headers=DEFAULT_HEADERS) as client:
            resp = await client.get(url)
        latency = round((time.perf_counter() - started) * 1000, 1)
        marker = detect_antibot_challenge(resp.status_code, resp.text)
        if marker:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="blocked_antibot",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail=marker,
            )
        if resp.status_code != 200:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="error",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail=f"HTTP {resp.status_code}",
            )
        soup = BeautifulSoup(resp.text, "lxml")
        seen: set[str] = set()
        offers: list[Offer] = []
        for card in soup.select(".iwp-card"):
            link = card.select_one('a[href*="/game/"]')
            if not link:
                continue
            href = link.get("href", "").strip()
            if not href or href in seen:
                continue
            seen.add(href)
            title_el = card.select_one("h6")
            title = title_el.get_text(" ", strip=True) if title_el else link.get_text(" ", strip=True)
            if not title:
                continue
            price_div = card.select_one(".price")
            price_rub: float | None = None
            orig_rub: float | None = None
            discount: int | None = None
            if price_div:
                disc_el = price_div.select_one(".bg-warning")
                discount = parse_discount(disc_el.get_text(" ", strip=True) if disc_el else None)
                orig_el = price_div.select_one("s")
                orig_rub, _ = parse_price_and_currency(orig_el.get_text(" ", strip=True) if orig_el else None, "RUB")
                cur_el = price_div.select_one("span.text-dark")
                price_rub, _ = parse_price_and_currency(cur_el.get_text(" ", strip=True) if cur_el else None, "RUB")
                if price_rub is None:
                    price_rub, _ = parse_price_and_currency(price_div.get_text(" ", strip=True), "RUB")
            slug = href.rstrip("/").split("/")[-1]
            parts = ["Агрегатор цен iwillplay.ru (Steam)."]
            if orig_rub:
                parts.append(f"База Steam: {int(orig_rub)} ₽.")
            if discount is not None:
                parts.append(f"Скидка: {discount}%.")
            if price_rub:
                parts.append(f"От {int(price_rub)} ₽.")
            offers.append(
                Offer(
                    offer_id=f"{store.id}:{slug}",
                    query=query,
                    source=store.id,
                    source_name=store.name,
                    title=title,
                    description=" ".join(parts),
                    price_rub=price_rub,
                    native_price=price_rub,
                    native_currency="RUB",
                    original_price_rub=orig_rub,
                    discount_percent=discount,
                    url=urljoin("https://iwillplay.ru", href),
                    seller="iwillplay.ru (агрегатор)",
                    raw_meta={"slug": slug, "slug_platform_hint": "Steam"},
                )
            )
            if len(offers) >= store.limit:
                break
        return offers, StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="ok" if offers else "empty",
            http_status=200,
            latency_ms=latency,
            offers_count=len(offers),
        )
    except Exception as exc:
        return [], StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="error",
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            error_detail=f"{type(exc).__name__}: {exc}",
        )


async def collect_antibot_probe(query: str, store: StoreConfig, timeout: float = 10.0) -> tuple[list[Offer], StoreRunMeta]:
    """Single polite GET probe for ggsel / keysforgamers. Never bypasses anti-bot."""
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    if store.kind == "builtin_ggsel":
        url = f"https://ggsel.net/search/{quote(search_term)}"
    else:
        url = f"https://keysforgamers.com/ru/buy-game-keys?name={quote_plus(search_term)}"
    try:
        async with httpx.AsyncClient(timeout=timeout, follow_redirects=True, headers=DEFAULT_HEADERS) as client:
            resp = await client.get(url)
        latency = round((time.perf_counter() - started) * 1000, 1)
        marker = detect_antibot_challenge(resp.status_code, resp.text)
        if marker:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="blocked_antibot",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail=marker,
            )
        if store.kind == "builtin_keysforgamers":
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="blocked_antibot",
                http_status=resp.status_code,
                latency_ms=latency,
                error_detail="Vue SPA защищён Cloudflare Turnstile после загрузки JS.",
            )
        return [], StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="empty",
            http_status=resp.status_code,
            latency_ms=latency,
            error_detail="Антибот-проверка пройдена, но встроенный парсер для этой площадки отключён.",
        )
    except Exception as exc:
        return [], StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="error",
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            error_detail=f"{type(exc).__name__}: {exc}",
        )
