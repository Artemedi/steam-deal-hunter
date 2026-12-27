from __future__ import annotations

import hashlib
import re
import time
from typing import Any
from urllib.parse import quote_plus, urljoin

import httpx
from bs4 import BeautifulSoup, Tag

import json
from deal_hunter.collectors.base import (
    DEFAULT_HEADERS,
    detect_antibot_challenge,
    parse_discount,
    parse_price_and_currency,
)
from deal_hunter.collectors.page_reader import UnsafeStoreUrlError, safe_fetch_url
from deal_hunter.fx import FxConverter
from deal_hunter.matchers.rules import canonicalize_search_query
from deal_hunter.models import Offer, StoreConfig, StoreRunMeta

AUTO_CARD_SELECTORS = [
    "a.catalog-item",
    ".product-item",
    ".product-card",
    ".game-card",
    ".catalog-item",
    ".goods-item",
    ".item-card",
    "article",
]

PRICE_TEXT_RE = re.compile(r"\d[\d\s.,]{0,12}\s*(?:₽|руб\.?|₸|₴|₺|\$|€|USD|EUR|KZT|UAH|RUB|£|GBP|zł|PLN|CHF)", re.I)


def _format_url(template: str, query: str) -> str:
    clean_q = canonicalize_search_query(query)
    if "{query}" in template:
        return template.replace("{query}", quote_plus(clean_q))
    return template


def _get_nested(obj: Any, path: str) -> Any:
    cur = obj
    if not path:
        return cur
    for part in path.split("."):
        if isinstance(cur, dict):
            cur = cur.get(part)
        elif isinstance(cur, list) and part.isdigit():
            idx = int(part)
            cur = cur[idx] if 0 <= idx < len(cur) else None
        else:
            return None
    return cur


def _extract_auto_cards(soup: BeautifulSoup, query: str) -> list[Tag]:
    # 1. Try common e-commerce card classes that actually contain a price token
    for sel in AUTO_CARD_SELECTORS:
        found = [el for el in soup.select(sel) if PRICE_TEXT_RE.search(el.get_text(" ", strip=True))]
        if found:
            return found

    # 2. Heuristic fallback: anchors whose own text or parent text contains a price
    q_first = (query or "").lower().split()[0] if query.strip() else ""
    cards: list[Tag] = []
    seen: set[int] = set()
    for a in soup.select("a[href]"):
        href = (a.get("href") or "").strip()
        if not href or href.startswith(("#", "javascript:", "mailto:")):
            continue
        text = a.get_text(" ", strip=True)
        if not text:
            continue
        container = a if PRICE_TEXT_RE.search(text) else (a.parent if a.parent and len(a.parent.get_text(" ", strip=True)) < 380 else None)
        if container is None or id(container) in seen:
            continue
        ctext = container.get_text(" ", strip=True)
        if not PRICE_TEXT_RE.search(ctext):
            continue
        if q_first and q_first not in ctext.lower() and q_first not in href.lower():
            continue
        seen.add(id(container))
        cards.append(container)
    return cards


def parse_custom_html(
    html: str,
    base_url: str,
    query: str,
    store: StoreConfig,
    fx: FxConverter,
    rates: dict[str, float],
) -> list[Offer]:
    soup = BeautifulSoup(html, "lxml")
    if store.card_selector:
        candidates = soup.select(store.card_selector)
    else:
        candidates = _extract_auto_cards(soup, query)

    offers: list[Offer] = []
    seen_urls: set[str] = set()

    for node in candidates:
        link: Tag | None
        if store.link_selector:
            link = node.select_one(store.link_selector)
        elif node.name == "a" and node.get("href"):
            link = node
        else:
            link = node.select_one("a[href]")

        href = (link.get("href", "") if link else "").strip()
        if href and href.lower().startswith(("javascript:", "data:", "vbscript:", "mailto:", "file:")):
            continue
        full_url = urljoin(base_url, href) if href else base_url
        if not full_url.lower().startswith(("http://", "https://")):
            continue
        if full_url in seen_urls and href:
            continue
        if href:
            seen_urls.add(full_url)

        title = ""
        title_el: Tag | None = None
        if store.title_selector:
            title_el = node.select_one(store.title_selector)
        if title_el is None:
            title_el = node.select_one("h1, h2, h3, h4, h5, [class*='name'], [class*='title']")
        if title_el is not None:
            # Strip nested info/genre/activation descendants (e.g. Steampay nests .catalog-item__info inside .catalog-item__name)
            t_clone = BeautifulSoup(str(title_el), "lxml")
            root_el = t_clone.body.find(recursive=False) if t_clone.body else None
            if root_el is not None:
                if store.desc_selector:
                    for nested in root_el.select(store.desc_selector):
                        if nested is not root_el:
                            nested.decompose()
                else:
                    for nested in root_el.select("[class*='genre'], [class*='activation']"):
                        if nested is not root_el:
                            nested.decompose()
                title = root_el.get_text(" ", strip=True)
            if not title:
                title = title_el.get_text(" ", strip=True)
        if not title and link:
            title = link.get_text(" ", strip=True)
        title = re.sub(r"\s+", " ", title).strip()
        # Strip trailing price text if title captured the entire card
        if len(title) > 140:
            title = title[:140]
        if not title or len(title) < 2:
            continue

        price_el: Tag | None = None
        if store.price_selector:
            price_el = node.select_one(store.price_selector)
        if price_el is None:
            price_el = node.select_one("[class*='price'], [class*='cost']")

        target_for_price = price_el if price_el is not None else node
        # Ignore struck-through old prices (<s>, <del>, <strike>) when extracting current price
        price_clone = BeautifulSoup(str(target_for_price), "lxml")
        for old_tag in price_clone.find_all(["s", "del", "strike"]):
            old_tag.decompose()
        price_text = price_clone.get_text(" ", strip=True)

        native_price, native_curr = parse_price_and_currency(price_text, store.default_currency)
        price_rub = fx.to_rub(native_price, native_curr, rates)
        discount = parse_discount(node.get_text(" ", strip=True))

        desc = ""
        if store.desc_selector:
            del_el = node.select_one(store.desc_selector)
            if del_el:
                d_imgs = [img.get("alt", "").strip() for img in del_el.select("img[alt]") if img.get("alt", "").strip()]
                d_text = del_el.get_text(" ", strip=True)
                desc = " · ".join([p for p in (*d_imgs[:3], d_text) if p])
        if not desc:
            imgs = [img.get("alt", "") for img in node.select("img[alt]") if img.get("alt")]
            desc_parts = [p for p in imgs if p and p != title]
            if desc_parts:
                desc = f"Теги карточки: {', '.join(desc_parts[:5])}. "
            desc += node.get_text(" ", strip=True)[:350]

        uid = hashlib.md5(f"{store.id}:{full_url}:{title}".encode("utf-8")).hexdigest()[:10]
        offers.append(
            Offer(
                offer_id=f"{store.id}:{uid}",
                query=query,
                source=store.id,
                source_name=store.name,
                title=title,
                description=desc[:700],
                price_rub=price_rub,
                native_price=native_price,
                native_currency=native_curr,
                discount_percent=discount,
                url=full_url,
                seller=store.name,
                raw_meta={"slug": full_url.split("://", 1)[-1].split("/", 1)[-1][:120]},
            )
        )
        if len(offers) >= store.limit:
            break
    return offers


def parse_custom_json(
    data: Any,
    base_url: str,
    query: str,
    store: StoreConfig,
    fx: FxConverter,
    rates: dict[str, float],
) -> list[Offer]:
    items = _get_nested(data, store.items_path) if store.items_path else data
    if isinstance(items, dict):
        for candidate_key in ("items", "results", "data", "products", "games", "content"):
            if isinstance(items.get(candidate_key), list):
                items = items[candidate_key]
                break
    if not isinstance(items, list):
        return []

    offers: list[Offer] = []
    for idx, item in enumerate(items[: store.limit]):
        if not isinstance(item, dict):
            continue
        title = str(
            (_get_nested(item, store.title_field) if store.title_field else None)
            or item.get("title")
            or item.get("name")
            or ""
        ).strip()
        if not title:
            continue
        raw_price = (
            _get_nested(item, store.price_field) if store.price_field else None
        )
        if raw_price is None:
            for pk in ("price_rur", "price_rub", "price", "min_price", "final_price"):
                if item.get(pk) is not None:
                    raw_price = item[pk]
                    break
        if isinstance(raw_price, str):
            native_price, native_curr = parse_price_and_currency(raw_price, store.default_currency)
        else:
            try:
                native_price = float(raw_price) if raw_price is not None else None
            except (TypeError, ValueError):
                native_price = None
            native_curr = str(item.get("currency") or store.default_currency).upper()
        price_rub = fx.to_rub(native_price, native_curr, rates)

        raw_url = str(
            (_get_nested(item, store.url_field) if store.url_field else None)
            or item.get("url")
            or item.get("link")
            or ""
        ).strip()
        if raw_url.lower().startswith(("javascript:", "data:", "vbscript:", "file:")):
            continue
        full_url = urljoin(base_url, raw_url) if raw_url else base_url
        if not full_url.lower().startswith(("http://", "https://")):
            continue
        desc = str(
            (_get_nested(item, store.desc_field) if store.desc_field else None)
            or item.get("description")
            or ""
        ).strip()
        raw_id = re.sub(r"[^A-Za-z0-9_.-]+", "_", str(item.get("id") or ""))[:48].strip("_")
        item_id = raw_id or hashlib.md5(f"{title}:{idx}".encode("utf-8")).hexdigest()[:8]
        offers.append(
            Offer(
                offer_id=f"{store.id}:{item_id}",
                query=query,
                source=store.id,
                source_name=store.name,
                title=title,
                description=desc[:900],
                price_rub=price_rub,
                native_price=native_price,
                native_currency=native_curr,
                url=full_url,
                seller=str(item.get("seller_name") or item.get("seller") or store.name),
            )
        )
    return offers


async def collect_custom_store(
    query: str,
    store: StoreConfig,
    fx: FxConverter,
    rates: dict[str, float],
    timeout: float = 15.0,
) -> tuple[list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    url = _format_url(store.url_template, query)
    headers = dict(DEFAULT_HEADERS)
    if store.kind == "custom_json":
        headers["Accept"] = "application/json"

    try:
        status_code, final_url, _, body_text = await safe_fetch_url(
            url,
            headers=headers,
            timeout=timeout,
        )
        latency = round((time.perf_counter() - started) * 1000, 1)
        marker = detect_antibot_challenge(status_code, body_text)
        if marker:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="blocked_antibot",
                http_status=status_code,
                latency_ms=latency,
                error_detail=marker,
            )
        if status_code != 200:
            return [], StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="error",
                http_status=status_code,
                latency_ms=latency,
                error_detail=f"HTTP {status_code}",
            )

        if store.kind == "custom_json":
            offers = parse_custom_json(json.loads(body_text), final_url, query, store, fx, rates)
        else:
            offers = parse_custom_html(body_text, final_url, query, store, fx, rates)

        return offers, StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="ok" if offers else "empty",
            http_status=200,
            latency_ms=latency,
            offers_count=len(offers),
            error_detail=None if offers else "Карточки товаров не найдены. Укажите CSS-селекторы или JSON-поля.",
        )
    except UnsafeStoreUrlError as exc:
        return [], StoreRunMeta(
            store_id=store.id,
            store_name=store.name,
            kind=store.kind,
            status="error",
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            error_detail=str(exc),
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
