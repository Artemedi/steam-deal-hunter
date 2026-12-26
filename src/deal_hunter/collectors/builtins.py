from __future__ import annotations

import asyncio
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
from deal_hunter.matchers.rules import canonicalize_search_query, hard_prefilter_offer
from deal_hunter.models import Offer, StoreConfig, StoreRunMeta

DIGISELLER_ELASTIC_URL = "https://api.digiseller.com/api/cataloguer/front/products"
DIGISELLER_PRODUCT_URL = "https://api.digiseller.com/api/products/{product_id}/data"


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


def _pick_localized(val: object, preferred: str = "ru-RU") -> str:
    if isinstance(val, str):
        return val.strip()
    if isinstance(val, list):
        for loc in (preferred, "en-US"):
            for entry in val:
                if isinstance(entry, dict) and str(entry.get("locale", "")).lower() == loc.lower():
                    txt = str(entry.get("value") or "").strip()
                    if txt:
                        return txt
        for entry in val:
            if isinstance(entry, dict):
                txt = str(entry.get("value") or "").strip()
                if txt:
                    return txt
    return ""


def _strip_html(raw: str) -> str:
    if not raw:
        return ""
    if "<" not in raw:
        return re.sub(r"\s+", " ", raw).strip()
    return re.sub(r"\s+", " ", BeautifulSoup(raw, "lxml").get_text(" ", strip=True)).strip()


def _plati_match_rank(search_term: str, title: str, en_title: str = "") -> tuple[int, int, float]:
    """Prioritize exact token matches over Digiseller morphological stemming noise
    (e.g. 'Returnal' before 'Alice Madness Returns' / 'Shadowrun Returns')."""
    all_q_tokens = [t for t in re.findall(r"[a-zа-яё0-9]+", search_term.lower()) if t]
    non_stop = [t for t in all_q_tokens if t not in {"the", "a", "an", "of"}]
    q_tokens = non_stop if len(non_stop) >= 2 else [t for t in all_q_tokens if t != "the"]
    hay = f"{title} {en_title}".lower()
    h_tokens = set(re.findall(r"[a-zа-яё0-9]+", hay))
    if not q_tokens:
        return (1, 1, 0.0)
    all_exact = all(qt in h_tokens for qt in q_tokens)
    phrase_hit = " ".join(q_tokens) in " ".join(re.findall(r"[a-zа-яё0-9]+", hay))
    is_gift = 0 if re.search(r"\b(?:gift|гифт|подарок)\b", hay) else 1
    return (0 if all_exact else (1 if phrase_hit else 2), is_gift, 0.0)


_RU_NEG_RE = re.compile(r"\b(?:кроме|без|не\s+для|excl(?:uding|\.)?|no)\s+(?:рф|ру|росси\w*|ru|russia)\b", re.I)
_RU_POS_RE = re.compile(r"\b(?:росси\w*|рф|russia|ru)\b", re.I)


def _is_ru_variant_text(text: str) -> bool:
    t = (text or "").lower()
    if not t:
        return False
    # Remove negated RU mentions ("Казахстан (кроме РФ)") before checking positive RU match ("Для России")
    cleaned = _RU_NEG_RE.sub(" ", t)
    return _RU_POS_RE.search(cleaned) is not None


def _apply_digiseller_region_options(
    offer: Offer,
    product: dict,
) -> tuple[bool, str | None]:
    """Inspect Digiseller product detail JSON: return (is_available, updated_note)."""
    if product.get("is_available") in (0, False, "0"):
        return False, "unavailable"

    info_text = _strip_html(str(product.get("info") or ""))
    add_info = _strip_html(str(product.get("add_info") or ""))
    combined_desc = " ".join(p for p in (info_text, add_info) if p).strip()
    if combined_desc:
        offer.description = combined_desc[:1400]

    options = product.get("options")
    if not isinstance(options, list):
        return True, None

    notes: list[str] = []
    for opt in options:
        if not isinstance(opt, dict):
            continue
        label = str(opt.get("label") or "").lower()
        if not any(k in label for k in ("регион", "region", "страна", "выберите вариант", "издание")):
            continue
        variants = opt.get("variants")
        if not isinstance(variants, list):
            continue
        vis = [v for v in variants if isinstance(v, dict) and v.get("visible", 1) != 0]
        if not vis:
            continue
        if any(k in label for k in ("регион", "region", "страна", "выберите вариант")):
            var_texts = [str(v.get("text") or "").strip() for v in vis if v.get("text")]
            default_var = next((v for v in vis if v.get("default") in (1, True, "1")), vis[0])
            def_text = str(default_var.get("text") or "")
            ru_var = next((v for v in vis if _is_ru_variant_text(str(v.get("text") or ""))), None)
            if ru_var is not None:
                is_def_ru = _is_ru_variant_text(def_text)
                if not is_def_ru and offer.price_rub is not None:
                    try:
                        mod_val_raw = float(ru_var.get("modify_value") or 0.0)
                        mod_sign_str = str(ru_var.get("modify") or "+").strip()
                        mod_type = str(ru_var.get("modify_type") or "").strip().upper()
                        is_neg = mod_sign_str.startswith("-") or mod_val_raw < 0
                        abs_val = abs(mod_val_raw)
                        if abs_val > 0:
                            new_price: float | None = None
                            if mod_type in ("", "RUB", "RUR"):
                                delta = -abs_val if is_neg else abs_val
                                new_price = round(float(offer.price_rub) + delta, 2)
                                if new_price > 0:
                                    sign_disp = "-" if is_neg else "+"
                                    notes.append(f"Цена скорректирована под вариант РФ ({sign_disp}{abs_val:.0f} ₽).")
                            elif mod_type == "%":
                                factor = 1.0 + ((-abs_val if is_neg else abs_val) / 100.0)
                                new_price = round(float(offer.price_rub) * factor, 2)
                                if new_price > 0:
                                    sign_disp = "-" if is_neg else "+"
                                    notes.append(f"Цена скорректирована под вариант РФ ({sign_disp}{abs_val:.0f}%).")
                            if new_price is not None and new_price > 0:
                                offer.price_rub = new_price
                                offer.native_price = new_price
                    except (TypeError, ValueError):
                        pass
                notes.append(f"Варианты региона: {', '.join(var_texts[:6])}.")
            elif var_texts:
                notes.append(f"Варианты региона (без РФ): {', '.join(var_texts[:6])}.")
    if notes:
        offer.description = f"{' '.join(notes)} {offer.description}".strip()[:1400]
    return True, " ".join(notes) if notes else None


async def collect_plati(
    query: str,
    store: StoreConfig,
    timeout: float = 15.0,
    transport: httpx.AsyncBaseTransport | None = None,
) -> tuple[list[Offer], StoreRunMeta]:
    started = time.perf_counter()
    search_term = canonicalize_search_query(query)
    headers = {**DEFAULT_HEADERS, "Accept": "application/json"}
    last_err: str | None = None
    last_status: int | None = None

    async with httpx.AsyncClient(timeout=timeout, follow_redirects=True, headers=headers, transport=transport) as client:
        # 1. Primary path: modern Digiseller Elastic API (parallel Keys/All + Gifts slices)
        raw_candidates: dict[str, dict] = {}
        elastic_ok = False
        elastic_antibot: StoreRunMeta | None = None

        async def _elastic_fetch(term: str) -> tuple[int, list[dict], str | None]:
            try:
                resp = await client.get(
                    DIGISELLER_ELASTIC_URL,
                    params={
                        "ownerId": "plati",
                        "productName": term,
                        "currency": "RUB",
                        "sortBy": "popular",
                        "getProductsRecursive": "true",
                        "lang": "ru-RU",
                        "page": 1,
                        "count": max(20, min(40, store.limit * 2)),
                    },
                )
                if resp.status_code != 200:
                    marker = detect_antibot_challenge(resp.status_code, resp.text)
                    return resp.status_code, [], marker
                payload = resp.json()
                items = ((payload.get("content") or {}).get("items") or []) if isinstance(payload, dict) else []
                return 200, items if isinstance(items, list) else [], None
            except Exception as exc:
                return 0, [], f"{type(exc).__name__}: {exc}"

        gift_term = search_term if re.search(r"\bgift\b", search_term, re.I) else f"{search_term} Steam Gift"
        steam_term = search_term if re.search(r"\bsteam\b", search_term, re.I) else f"{search_term} Steam"
        res_slices = list(await asyncio.gather(_elastic_fetch(steam_term), _elastic_fetch(gift_term)))

        def _merge_slice(status_code: int, items: list, err_msg: str | None) -> None:
            nonlocal elastic_ok, elastic_antibot, last_err, last_status
            if status_code == 200:
                elastic_ok = True
                for it in items:
                    if not isinstance(it, dict):
                        continue
                    pid = str(it.get("product_id") or "").strip()
                    if pid and pid.isdigit() and pid not in raw_candidates:
                        raw_candidates[pid] = it
            elif err_msg and status_code in (401, 403, 429, 503):
                elastic_antibot = StoreRunMeta(
                    store_id=store.id,
                    store_name=store.name,
                    kind=store.kind,
                    status="blocked_antibot",
                    http_status=status_code,
                    latency_ms=round((time.perf_counter() - started) * 1000, 1),
                    error_detail=err_msg,
                )
            elif err_msg:
                last_err = err_msg
                last_status = status_code or last_status

        for status_code, items, err_msg in res_slices:
            _merge_slice(status_code, items, err_msg)

        if elastic_ok and search_term != steam_term and search_term != gift_term:
            has_exact_clean = any(
                _plati_match_rank(
                    search_term,
                    _pick_localized(it.get("name"), "ru-RU"),
                    _pick_localized(it.get("name"), "en-US"),
                )[0] == 0
                for it in raw_candidates.values()
                if _pick_localized(it.get("name"), "ru-RU") or _pick_localized(it.get("name"), "en-US")
            )
            if not has_exact_clean:
                b_code, b_items, b_err = await _elastic_fetch(search_term)
                _merge_slice(b_code, b_items, b_err)

        offers: list[Offer] = []
        if elastic_ok and raw_candidates:
            parsed_pool: list[tuple[tuple[int, int, float], Offer]] = []
            for pid, it in raw_candidates.items():
                name_ru = _pick_localized(it.get("name"), "ru-RU")
                name_en = _pick_localized(it.get("name"), "en-US")
                name = name_ru or name_en
                if not name:
                    continue
                price_raw = it.get("price")
                try:
                    price_rub = round(float(price_raw), 2) if price_raw is not None else None
                except (TypeError, ValueError):
                    price_rub = None
                try:
                    s_rating = float(it["seller_rating"]) if it.get("seller_rating") not in (None, "") else None
                except (TypeError, ValueError):
                    s_rating = None
                try:
                    n_sold = int(float(it["total_sales"])) if it.get("total_sales") not in (None, "") else None
                except (TypeError, ValueError):
                    n_sold = None
                name_url = quote(str(it.get("name_url") or "").strip().strip("/"), safe="-_")
                url = f"https://plati.market/itm/{name_url}/{pid}" if name_url else f"https://plati.market/itm/{pid}"
                rank = _plati_match_rank(search_term, name_ru, name_en)
                price_sort = float(price_rub) if price_rub is not None else 1e12
                parsed_pool.append(
                    (
                        (rank[0], rank[1], price_sort),
                        Offer(
                            offer_id=f"{store.id}:{pid}",
                            query=query,
                            source=store.id,
                            source_name=store.name,
                            title=name,
                            description="",
                            price_rub=price_rub,
                            native_price=price_rub,
                            native_currency="RUB",
                            url=url,
                            seller=it.get("seller_name"),
                            seller_rating=s_rating,
                            num_sold=n_sold,
                            raw_meta={"digiseller_id": pid, "name_en": name_en[:160]},
                        ),
                    )
                )

            # Prioritize exact-title matches passing hard prefilter so offline accounts/rentals
            # never consume enrichment slots ahead of genuine gifts/keys.
            parsed_pool.sort(key=lambda x: x[0])
            clean_exact = [
                (r, o) for r, o in parsed_pool
                if r[0] == 0 and hard_prefilter_offer(query, o) is None
            ]
            remaining_noise = [
                (r, o) for r, o in parsed_pool
                if not (r[0] == 0 and hard_prefilter_offer(query, o) is None)
            ]
            ordered_pool = (clean_exact + remaining_noise)[: store.limit]
            offers = [o for _, o in ordered_pool]

            # 2. Quick parallel enrichment for all prefilter-clean exact-matching items within store.limit
            enrich_targets = [
                o for r, o in clean_exact[: store.limit]
                if str((o.raw_meta or {}).get("digiseller_id") or "").isdigit()
            ]
            if enrich_targets:
                enrich_sem = asyncio.Semaphore(6)

                async def _enrich(off: Offer) -> tuple[str, bool]:
                    pid = str((off.raw_meta or {}).get("digiseller_id") or "")
                    try:
                        async with enrich_sem:
                            rp = await client.get(
                                DIGISELLER_PRODUCT_URL.format(product_id=pid),
                                params={"currency": "RUR"},
                                timeout=4.0,
                            )
                        if rp.status_code != 200:
                            return off.offer_id, True
                        prod = (rp.json() or {}).get("product")
                        if not isinstance(prod, dict):
                            return off.offer_id, True
                        avail, _ = _apply_digiseller_region_options(off, prod)
                        return off.offer_id, avail
                    except Exception:
                        return off.offer_id, True

                enrich_results = await asyncio.gather(*(_enrich(o) for o in enrich_targets))
                unavailable_ids = {oid for oid, ok in enrich_results if not ok}
                if unavailable_ids:
                    offers = [o for o in offers if o.offer_id not in unavailable_ids]

            return offers, StoreRunMeta(
                store_id=store.id,
                store_name=store.name,
                kind=store.kind,
                status="ok" if offers else "empty",
                http_status=200,
                latency_ms=round((time.perf_counter() - started) * 1000, 1),
                offers_count=len(offers),
            )

        if elastic_antibot is not None and not elastic_ok:
            return [], elastic_antibot

        # 3. Fallback: legacy plati.io / plati.market search.ashx endpoint
        params = urlencode(
            {
                "query": search_term,
                "pagesize": max(20, store.limit),
                "pagenum": 1,
                "visibleOnly": "true",
                "response": "json",
            }
        )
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
                fallback_pool: list[tuple[tuple[int, int, float], Offer]] = []
                for item in items:
                    item_id = item.get("id")
                    name = (item.get("name") or item.get("name_eng") or "").strip()
                    name_en = (item.get("name_eng") or "").strip()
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
                    rank = _plati_match_rank(search_term, name, name_en)
                    price_sort = float(price_rub) if price_rub is not None else 1e12
                    fallback_pool.append(
                        (
                            (rank[0], rank[1], price_sort),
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
                            ),
                        )
                    )
                fallback_pool.sort(key=lambda x: x[0])
                offers = [o for _, o in fallback_pool[: store.limit]]
                if not offers and "plati.io" in base:
                    continue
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
