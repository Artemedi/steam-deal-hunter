from __future__ import annotations

import asyncio
import ipaddress
import json
import re
import socket
import time
from dataclasses import dataclass, field
from typing import Any
from urllib.parse import parse_qsl, quote, quote_plus, urlencode, urljoin, urlparse, urlunparse

import httpx
from bs4 import BeautifulSoup, Comment, Tag

from deal_hunter.collectors.base import DEFAULT_HEADERS, detect_antibot_challenge, parse_price_and_currency
from deal_hunter.models import SUPPORTED_CURRENCIES

MAX_FETCH_BYTES = 2_500_000
MAX_REDIRECTS = 5

PRICE_HINT_RE = re.compile(
    r"(?:\d[\d\s.,]{0,12}\s*(?:₽|руб\.?|rur|rub|₸|kzt|₴|uah|₺|try|\$|usd|€|eur|£|gbp|zł|pln|chf)|(?:₽|₸|₴|₺|\$|€|£|\b(?:usd|eur|rub|rur|kzt|uah|try|gbp|pln|chf))\s*\d[\d\s.,]{0,12})",
    re.I,
)
NOISE_TAGS = ("script", "style", "svg", "noscript", "iframe", "canvas", "template")
SEARCH_PARAM_KEYS = ("q", "query", "search", "term", "name", "s", "keyword", "keywords", "productname")


# RFC 2544 benchmarking block is used by local TUN/VPN clients (Clash, sing-box,
# Mihomo, Nekoray, v2rayN, Hiddify, Amnezia) as synthetic Fake-IPs for public DNS names.
VPN_FAKE_IP_NETWORK = ipaddress.ip_network("198.18.0.0/15")


class UnsafeStoreUrlError(ValueError):
    """Raised when a custom store URL targets non-HTTP schemes or private/loopback networks."""


def _check_ip_obj(
    ip_obj: ipaddress.IPv4Address | ipaddress.IPv6Address,
    *,
    allow_vpn_fake_ip: bool = False,
) -> None:
    if isinstance(ip_obj, ipaddress.IPv6Address):
        if ip_obj.ipv4_mapped is not None:
            _check_ip_obj(ip_obj.ipv4_mapped, allow_vpn_fake_ip=allow_vpn_fake_ip)
            return
        if ip_obj.sixtofour is not None:
            _check_ip_obj(ip_obj.sixtofour, allow_vpn_fake_ip=False)
        if ip_obj.teredo is not None:
            _check_ip_obj(ip_obj.teredo[0], allow_vpn_fake_ip=False)
            _check_ip_obj(ip_obj.teredo[1], allow_vpn_fake_ip=False)

    if allow_vpn_fake_ip and isinstance(ip_obj, ipaddress.IPv4Address) and ip_obj in VPN_FAKE_IP_NETWORK:
        return

    if (
        not ip_obj.is_global
        or ip_obj.is_private
        or ip_obj.is_loopback
        or ip_obj.is_link_local
        or ip_obj.is_multicast
        or ip_obj.is_reserved
        or ip_obj.is_unspecified
    ):
        raise UnsafeStoreUrlError(f"Доступ к непубличному IP ({ip_obj}) запрещён.")


def _validate_url_syntax_and_literal_ip(url: str) -> tuple[str, str, int]:
    raw = (url or "").strip()
    parsed = urlparse(raw)
    if parsed.scheme.lower() not in ("http", "https"):
        raise UnsafeStoreUrlError("Разрешены только URL со схемой http:// или https://.")
    if parsed.username or parsed.password:
        raise UnsafeStoreUrlError("Авторизационные данные (user:pass@) в URL площадки запрещены.")
    host = (parsed.hostname or "").strip().lower().rstrip(".")
    if not host:
        raise UnsafeStoreUrlError("В URL отсутствует имя хоста.")
    if host.isdigit() or re.fullmatch(r"0x[0-9a-f]+", host):
        raise UnsafeStoreUrlError("Числовая запись IP-хоста запрещена.")
    if (
        host in ("localhost", "localhost.localdomain")
        or host.endswith((".local", ".internal", ".localhost", ".home.arpa"))
        or re.fullmatch(r"127(?:\.\d+){1,3}", host)
    ):
        raise UnsafeStoreUrlError(f"Доступ к локальному хосту '{host}' запрещён.")

    port = parsed.port or (443 if parsed.scheme.lower() == "https" else 80)
    try:
        ip_obj = ipaddress.ip_address(host)
    except ValueError:
        return raw, host, port
    _check_ip_obj(ip_obj, allow_vpn_fake_ip=False)
    return raw, "", port


def validate_public_http_url(url: str, resolve_dns: bool = True) -> str:
    raw, host_to_resolve, port = _validate_url_syntax_and_literal_ip(url)
    if resolve_dns and host_to_resolve:
        allow_fake = "." in host_to_resolve
        try:
            infos = socket.getaddrinfo(host_to_resolve, port, proto=socket.IPPROTO_TCP)
        except socket.gaierror as exc:
            raise ValueError(f"Не удалось разрешить домен '{host_to_resolve}': {exc}") from exc
        for info in infos:
            sockaddr = info[4]
            if sockaddr and sockaddr[0]:
                _check_ip_obj(ipaddress.ip_address(str(sockaddr[0]).split("%")[0]), allow_vpn_fake_ip=allow_fake)
    return raw


async def async_validate_public_http_url(url: str, resolve_dns: bool = True) -> str:
    raw, host_to_resolve, port = _validate_url_syntax_and_literal_ip(url)
    if resolve_dns and host_to_resolve:
        allow_fake = "." in host_to_resolve
        loop = asyncio.get_running_loop()
        try:
            infos = await loop.getaddrinfo(host_to_resolve, port, proto=socket.IPPROTO_TCP)
        except socket.gaierror as exc:
            raise ValueError(f"Не удалось разрешить домен '{host_to_resolve}': {exc}") from exc
        for info in infos:
            sockaddr = info[4]
            if sockaddr and sockaddr[0]:
                _check_ip_obj(ipaddress.ip_address(str(sockaddr[0]).split("%")[0]), allow_vpn_fake_ip=allow_fake)
    return raw


async def safe_fetch_url(
    url: str,
    headers: dict[str, str] | None = None,
    timeout: float = 15.0,
    transport: httpx.AsyncBaseTransport | None = None,
    max_bytes: int = MAX_FETCH_BYTES,
) -> tuple[int, str, str, str]:
    """Fetch a public HTTP(S) URL with redirect-hop SSRF validation and bounded body size.

    Returns (status_code, final_url, content_type, body_text).
    """
    resolve_dns = transport is None
    cur_url = await async_validate_public_http_url(url, resolve_dns=resolve_dns)
    req_headers = {**DEFAULT_HEADERS, **(headers or {})}

    async with httpx.AsyncClient(
        timeout=timeout,
        follow_redirects=False,
        headers=req_headers,
        transport=transport,
    ) as client:
        for _ in range(MAX_REDIRECTS + 1):
            async with client.stream("GET", cur_url) as resp:
                if resp.status_code in (301, 302, 303, 307, 308):
                    loc = resp.headers.get("location")
                    if not loc:
                        return resp.status_code, str(resp.url), resp.headers.get("content-type", ""), ""
                    next_url = urljoin(str(resp.url), loc)
                    cur_url = await async_validate_public_http_url(next_url, resolve_dns=resolve_dns)
                    continue

                chunks: list[bytes] = []
                total = 0
                async for chunk in resp.aiter_bytes():
                    remaining = max_bytes - total
                    if remaining <= 0:
                        break
                    if len(chunk) > remaining:
                        chunks.append(chunk[:remaining])
                        total += remaining
                        break
                    chunks.append(chunk)
                    total += len(chunk)

                raw_bytes = b"".join(chunks)
                encoding = resp.encoding or "utf-8"
                try:
                    text = raw_bytes.decode(encoding, errors="replace")
                except LookupError:
                    text = raw_bytes.decode("utf-8", errors="replace")
                return (
                    resp.status_code,
                    str(resp.url),
                    resp.headers.get("content-type", ""),
                    text,
                )

    raise ValueError("Превышен лимит HTTP-редиректов.")


def infer_url_template_and_query(url_input: str, sample_query: str = "Terraria") -> tuple[str, str, str]:
    """Return (url_template, resolved_fetch_url, effective_query) from user input."""
    raw = (url_input or "").strip()
    q = (sample_query or "Terraria").strip() or "Terraria"
    if not raw:
        return "", "", q

    if "{query}" in raw:
        return raw, raw.replace("{query}", quote_plus(q)), q

    parsed = urlparse(raw)
    pairs = parse_qsl(parsed.query, keep_blank_values=True)
    for idx, (k, v) in enumerate(pairs):
        if k.lower() in SEARCH_PARAM_KEYS and v.strip():
            eff_q = v.strip()
            # Build url_template preserving {query} literal
            other_parts: list[str] = []
            for j, (pk, pv) in enumerate(pairs):
                if j == idx:
                    other_parts.append(f"{urlencode({pk: ''})[:-1]}={{query}}")
                else:
                    other_parts.append(urlencode({pk: pv}))
            tmpl = urlunparse(parsed._replace(query="&".join(other_parts)))
            return tmpl, raw, eff_q

    # Check if sample_query itself appears in the URL path or query (never touch scheme/hostname!)
    for variant in (quote_plus(q), quote(q), q):
        if not variant:
            continue
        pat = re.compile(re.escape(variant), re.I)
        if parsed.path and pat.search(parsed.path):
            new_path = pat.sub("{query}", parsed.path, count=1)
            return urlunparse(parsed._replace(path=new_path)), raw, q
        if parsed.query and pat.search(parsed.query):
            new_query = pat.sub("{query}", parsed.query, count=1)
            return urlunparse(parsed._replace(query=new_query)), raw, q

    return raw, raw, q


def _css_token(tag: Tag) -> str:
    classes = [
        c
        for c in (tag.get("class") or [])
        if isinstance(c, str)
        and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_-]{1,48}", c)
        and not re.search(r"^(?:active|hover|focus|selected|first|last|odd|even|col-\d+|p-\d+|m-\d+|flex|grid)$", c)
    ]
    if classes:
        return f"{tag.name}.{classes[0]}"
    return tag.name


def _clean_snippet_html(node: Tag, max_len: int = 680) -> str:
    clone = BeautifulSoup(str(node), "lxml")
    root = clone.body.find(True) if clone.body else clone.find(True)
    if root is None:
        return ""
    for bad in root.find_all(list(NOISE_TAGS)):
        bad.decompose()
    for c in root.find_all(string=lambda t: isinstance(t, Comment)):
        c.extract()
    allowed_attrs = {"class", "id", "href", "alt", "title", "data-price", "data-id", "itemprop"}
    for el in [root, *root.find_all(True)]:
        for attr in list(el.attrs.keys()):
            if attr not in allowed_attrs:
                del el.attrs[attr]
            elif attr == "href":
                el.attrs["href"] = str(el.attrs["href"])[:120]
            elif attr == "class":
                cls = el.attrs["class"]
                if isinstance(cls, list):
                    el.attrs["class"] = cls[:4]
    out = re.sub(r"\s+", " ", str(root)).strip()
    return out[:max_len]


@dataclass
class DistilledPage:
    detected_kind: str = "custom_html"  # "custom_html" | "custom_json"
    site_title: str = ""
    detected_currency: str = "RUB"
    candidate_groups: list[dict[str, Any]] = field(default_factory=list)
    json_sample: dict[str, Any] | None = None
    dom_excerpt: str = ""
    heuristic_config: dict[str, Any] = field(default_factory=dict)
    is_empty_spa_shell: bool = False


def _find_json_array_paths(obj: Any, prefix: str = "", depth: int = 0) -> list[tuple[str, list[dict[str, Any]]]]:
    found: list[tuple[str, list[dict[str, Any]]]] = []
    if depth > 4:
        return found
    if isinstance(obj, list):
        dict_items = [x for x in obj if isinstance(x, dict)]
        if dict_items:
            found.append((prefix, dict_items))
    elif isinstance(obj, dict):
        for k, v in obj.items():
            sub = f"{prefix}.{k}" if prefix else str(k)
            found.extend(_find_json_array_paths(v, sub, depth + 1))
    return found


def distill_json_for_llm(data: Any, base_url: str) -> DistilledPage:
    host = (urlparse(base_url).hostname or "Custom JSON Store").replace("www.", "")
    arrays = _find_json_array_paths(data)
    best_path = ""
    best_items: list[dict[str, Any]] = []

    def _score_arr(item_list: list[dict[str, Any]]) -> int:
        sample = item_list[0]
        keys = {k.lower() for k in sample.keys()}
        score = min(len(item_list), 20)
        if keys & {"title", "name", "product_name", "game_name"}:
            score += 30
        if keys & {"price", "price_rub", "price_rur", "final_price", "min_price", "cost", "amount"}:
            score += 30
        if keys & {"url", "link", "href", "slug", "id"}:
            score += 15
        return score

    if arrays:
        arrays.sort(key=lambda pair: _score_arr(pair[1]), reverse=True)
        best_path, best_items = arrays[0]

    title_f = price_f = url_f = desc_f = ""
    curr = "RUB"
    if best_items:
        first = best_items[0]
        for k in ("title", "name", "product_name", "caption"):
            if k in first:
                title_f = k
                break
        for k in ("price_rur", "price_rub", "price", "final_price", "min_price", "cost"):
            if k in first:
                price_f = k
                val = first.get(k)
                if isinstance(val, str):
                    _, curr = parse_price_and_currency(val, "RUB")
                break
        if isinstance(first.get("currency"), str) and first["currency"].upper() in SUPPORTED_CURRENCIES:
            curr = first["currency"].upper()
        for k in ("url", "link", "href", "permalink"):
            if k in first:
                url_f = k
                break
        for k in ("description", "desc", "info", "subtitle"):
            if k in first:
                desc_f = k
                break

    trimmed_samples = []
    for item in best_items[:2]:
        trimmed_samples.append(
            {
                str(k): (str(v)[:140] if isinstance(v, str) else v)
                for k, v in list(item.items())[:16]
                if not isinstance(v, (list, dict)) or len(str(v)) < 160
            }
        )

    return DistilledPage(
        detected_kind="custom_json",
        site_title=host.split(".")[0].capitalize(),
        detected_currency=curr,
        json_sample={
            "detected_array_path": best_path,
            "total_items_in_array": len(best_items),
            "sample_items": trimmed_samples,
        },
        heuristic_config={
            "kind": "custom_json",
            "name": host.split(".")[0].capitalize(),
            "default_currency": curr,
            "items_path": best_path,
            "title_field": title_f,
            "price_field": price_f,
            "url_field": url_f,
            "desc_field": desc_f,
        },
    )


def distill_html_for_llm(html: str, base_url: str) -> DistilledPage:
    work = BeautifulSoup(html or "", "lxml")
    host = (urlparse(base_url).hostname or "Store").replace("www.", "")
    title_tag = work.title.get_text(" ", strip=True) if work.title else ""
    brand = host.split(".")[0].capitalize()

    for bad in work.find_all(list(NOISE_TAGS)):
        bad.decompose()
    for c in work.find_all(string=lambda t: isinstance(t, Comment)):
        c.extract()

    body_text = work.body.get_text(" ", strip=True) if work.body else work.get_text(" ", strip=True)

    # Group elements by (tag.first_class) signature that contain both a link and a price pattern
    sig_buckets: dict[str, list[Tag]] = {}
    for el in work.find_all(["a", "article", "div", "li", "tr"]):
        classes = el.get("class") or []
        if not classes and el.name not in ("article", "tr"):
            continue
        txt = el.get_text(" ", strip=True)
        if len(txt) < 6 or len(txt) > 650:
            continue
        if not PRICE_HINT_RE.search(txt):
            continue
        has_link = (el.name == "a" and bool(el.get("href"))) or (el.find("a", href=True) is not None)
        if not has_link:
            continue
        sig = _css_token(el)
        if sig in ("div", "li", "a"):
            continue
        sig_buckets.setdefault(sig, []).append(el)

    ranked_groups: list[dict[str, Any]] = []
    detected_curr = "RUB"

    for sig, nodes in sig_buckets.items():
        # Filter out outer wrapper containers in O(K * depth) using object id() without Tag.__eq__ recursion
        node_ids = {id(x) for x in nodes}
        leaf_nodes = [n for n in nodes if not any(id(p) in node_ids for p in n.parents)]
        if not leaf_nodes:
            continue

        sample_node = leaf_nodes[0]
        # Guess child selectors inside sample_node
        title_sel = ""
        for cand in sample_node.select("h1, h2, h3, h4, h5, h6, [class*='name'], [class*='title']"):
            ct = cand.get_text(" ", strip=True)
            if 2 <= len(ct) <= 140 and not PRICE_HINT_RE.fullmatch(ct):
                title_sel = _css_token(cand)
                break

        price_sel = ""
        for cand in sample_node.select("[class*='price'], [class*='cost'], [class*='amount'], [data-price]"):
            pt = cand.get_text(" ", strip=True)
            val, curr = parse_price_and_currency(pt, "RUB")
            if val is not None:
                price_sel = _css_token(cand)
                detected_curr = curr
                break

        link_sel = ""
        if sample_node.name != "a":
            a_el = sample_node.find("a", href=True)
            if a_el:
                link_sel = _css_token(a_el)

        desc_sel = ""
        for cand in sample_node.select("[class*='info'], [class*='desc'], [class*='platform'], [class*='region'], [class*='tag']"):
            if _css_token(cand) not in (title_sel, price_sel):
                desc_sel = _css_token(cand)
                break

        score = len(leaf_nodes) * 4 + (15 if title_sel else 0) + (20 if price_sel else 0)
        if any(k in sig.lower() for k in ("item", "card", "product", "game", "good", "lot", "offer", "row")):
            score += 18

        ranked_groups.append(
            {
                "card_selector": sig,
                "count": len(leaf_nodes),
                "score": score,
                "guessed_title_selector": title_sel,
                "guessed_price_selector": price_sel,
                "guessed_link_selector": link_sel,
                "guessed_desc_selector": desc_sel,
                "samples_html": [_clean_snippet_html(n) for n in leaf_nodes[:2]],
            }
        )

    ranked_groups.sort(key=lambda g: g["score"], reverse=True)
    top_groups = ranked_groups[:4]

    heur: dict[str, Any] = {
        "kind": "custom_html",
        "name": brand,
        "default_currency": detected_curr,
        "card_selector": "",
        "title_selector": "",
        "price_selector": "",
        "link_selector": "",
        "desc_selector": "",
    }
    if top_groups:
        best = top_groups[0]
        heur.update(
            {
                "card_selector": best["card_selector"],
                "title_selector": best["guessed_title_selector"],
                "price_selector": best["guessed_price_selector"],
                "link_selector": best["guessed_link_selector"],
                "desc_selector": best["guessed_desc_selector"],
            }
        )

    # Compact general DOM excerpt in case custom classes didn't match standard heuristics
    main_area = work.select_one("main, [role='main'], #content, .content, .catalog, .search-results") or work.body or work
    dom_excerpt = _clean_snippet_html(main_area, max_len=2400) if isinstance(main_area, Tag) else ""

    is_empty_spa = (len(top_groups) == 0) and (
        (
            len(body_text) < 420
            and bool(re.search(r'id=["\'](?:app|root|__next|__nuxt)["\']', html or "", re.I))
        )
        or bool(
            re.search(
                r'class=["\'][^"\']*(?:price[^"\']*(?:placeholder|skeleton)|(?:placeholder|skeleton)[^"\']*price|product-skeleton|card-skeleton)[^"\']*["\']',
                html or "",
                re.I,
            )
        )
    )

    return DistilledPage(
        detected_kind="custom_html",
        site_title=title_tag[:100] or brand,
        detected_currency=detected_curr,
        candidate_groups=top_groups,
        dom_excerpt=dom_excerpt,
        heuristic_config=heur,
        is_empty_spa_shell=is_empty_spa,
    )


@dataclass
class PageReadResult:
    ok: bool
    layer_used: str  # "pasted_content" | "direct_httpx" | "jina_reader"
    status_code: int | None
    final_url: str
    url_template: str
    sample_query: str
    content_type: str
    raw_body: str
    distilled: DistilledPage | None = None
    antibot_marker: str | None = None
    error: str | None = None
    latency_ms: float = 0.0
    notes: list[str] = field(default_factory=list)


async def read_store_page(
    url_input: str,
    sample_query: str = "Terraria",
    raw_content: str | None = None,
    use_reader_fallback: bool = False,
    timeout: float = 16.0,
    transport: httpx.AsyncBaseTransport | None = None,
) -> PageReadResult:
    """Multi-layer storefront page reader with SSRF guard, anti-bot respect, and DOM/JSON distillation."""
    started = time.perf_counter()
    url_template, fetch_url, eff_query = infer_url_template_and_query(url_input, sample_query)

    # Layer 0: User-pasted HTML or JSON snippet (works even if site requires browser session)
    if raw_content and raw_content.strip():
        body = raw_content.strip()[:MAX_FETCH_BYTES]
        base_for_parse = fetch_url or "https://custom-store.example/"
        try:
            parsed_json = json.loads(body)
            distilled = distill_json_for_llm(parsed_json, base_for_parse)
            ctype = "application/json"
        except Exception:
            distilled = await asyncio.to_thread(distill_html_for_llm, body, base_for_parse)
            ctype = "text/html"
        return PageReadResult(
            ok=True,
            layer_used="pasted_content",
            status_code=200,
            final_url=base_for_parse,
            url_template=url_template or "https://example.com/search?q={query}",
            sample_query=eff_query,
            content_type=ctype,
            raw_body=body,
            distilled=distilled,
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            notes=["Анализ выполнен по вставленному коду страницы/JSON."],
        )

    if not fetch_url:
        return PageReadResult(
            ok=False,
            layer_used="direct_httpx",
            status_code=None,
            final_url="",
            url_template="",
            sample_query=eff_query,
            content_type="",
            raw_body="",
            error="Укажите URL страницы поиска магазина (или вставьте HTML/JSON вручную).",
        )

    notes: list[str] = []
    status_code: int | None = None
    final_url = fetch_url
    ctype = ""
    body = ""
    direct_err: str | None = None

    # Layer 1: Direct polite HTTP fetch with SSRF validation
    try:
        status_code, final_url, ctype, body = await safe_fetch_url(
            fetch_url,
            headers={"Accept": "text/html,application/json;q=0.9,*/*;q=0.8"},
            timeout=timeout,
            transport=transport,
        )
    except UnsafeStoreUrlError as exc:
        return PageReadResult(
            ok=False,
            layer_used="direct_httpx",
            status_code=None,
            final_url=fetch_url,
            url_template=url_template,
            sample_query=eff_query,
            content_type="",
            raw_body="",
            error=str(exc),
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
        )
    except Exception as exc:
        direct_err = f"{type(exc).__name__}: {exc}"
        notes.append(f"Прямой запрос не удался ({direct_err}).")

    # Strict anti-bot check: NEVER attempt to bypass CAPTCHA / Turnstile / Qrator / DDoS-Guard
    if body or status_code is not None:
        marker = detect_antibot_challenge(status_code, body)
        if marker:
            return PageReadResult(
                ok=False,
                layer_used="direct_httpx",
                status_code=status_code,
                final_url=final_url,
                url_template=url_template,
                sample_query=eff_query,
                content_type=ctype,
                raw_body="",
                antibot_marker=marker,
                error=(
                    f"Площадка защищена антибот-шлюзом ({marker}). Автоматический обход отключён. "
                    "Вы можете открыть поиск площадки в обычном браузере и вставить HTML/JSON в поле ручного анализа ниже."
                ),
                latency_ms=round((time.perf_counter() - started) * 1000, 1),
                notes=notes,
            )

    distilled: DistilledPage | None = None
    if status_code == 200 and body.strip():
        stripped = body.lstrip()
        if "json" in ctype.lower() or stripped.startswith(("{", "[")):
            try:
                parsed_json = json.loads(body)
                distilled = distill_json_for_llm(parsed_json, final_url)
                return PageReadResult(
                    ok=True,
                    layer_used="direct_httpx",
                    status_code=status_code,
                    final_url=final_url,
                    url_template=url_template,
                    sample_query=eff_query,
                    content_type=ctype or "application/json",
                    raw_body=body,
                    distilled=distilled,
                    latency_ms=round((time.perf_counter() - started) * 1000, 1),
                    notes=["Обнаружен JSON-ответ напрямую."],
                )
            except Exception:
                pass

        distilled = await asyncio.to_thread(distill_html_for_llm, body, final_url)
        if url_template and "{query}" not in url_template:
            notes.append(
                "В URL не найден параметр поиска ({query}) — при поиске будет открываться одна и та же страница. Укажите URL страницы поиска или подставьте {query} вручную."
            )
        needs_js = distilled.is_empty_spa_shell or not distilled.candidate_groups
        if not needs_js:
            return PageReadResult(
                ok=True,
                layer_used="direct_httpx",
                status_code=status_code,
                final_url=final_url,
                url_template=url_template,
                sample_query=eff_query,
                content_type=ctype or "text/html",
                raw_body=body,
                distilled=distilled,
                latency_ms=round((time.perf_counter() - started) * 1000, 1),
                notes=notes or ["Страница успешно прочитана прямым HTTP-запросом."],
            )
        if distilled.is_empty_spa_shell:
            notes.append("Прямой HTML содержит пустую оболочку SPA или скелетоны загрузки (клиентский JS-рендер).")
        else:
            notes.append(
                "В исходном HTML не найдены карточки товаров с ценами (возможно, каталог подгружается через JS/AJAX). Попробуйте Reader-прослойку, URL JSON API из Network (DevTools) или ручную вставку HTML/JSON."
            )

    # Layer 2: Explicit opt-in Reader Proxy fallback when direct HTTP 200 returned an empty SPA/skeleton or no cards
    # (Never forward URLs that failed DNS/TLS, preventing accidental disclosure of private/internal URLs)
    if use_reader_fallback and direct_err is None and distilled and (distilled.is_empty_spa_shell or not distilled.candidate_groups):
        reader_url = f"https://r.jina.ai/{fetch_url}"
        try:
            r_status, _, r_ctype, r_body = await safe_fetch_url(
                reader_url,
                headers={"X-Return-Format": "html", "Accept": "text/html"},
                timeout=timeout,
                transport=transport,
            )
            r_marker = detect_antibot_challenge(r_status, r_body)
            if r_status == 200 and r_body.strip() and not r_marker:
                r_distilled = await asyncio.to_thread(distill_html_for_llm, r_body, final_url)
                notes.append("Использована Reader-прослойка (JS-рендер HTML) для анализа структуры.")
                return PageReadResult(
                    ok=True,
                    layer_used="jina_reader",
                    status_code=r_status,
                    final_url=final_url,
                    url_template=url_template,
                    sample_query=eff_query,
                    content_type=r_ctype or "text/html",
                    raw_body=r_body,
                    distilled=r_distilled,
                    latency_ms=round((time.perf_counter() - started) * 1000, 1),
                    notes=notes,
                )
        except Exception as exc:
            notes.append(f"Reader-прослойка недоступна ({type(exc).__name__}).")

    if distilled is not None:
        return PageReadResult(
            ok=True,
            layer_used="direct_httpx",
            status_code=status_code,
            final_url=final_url,
            url_template=url_template,
            sample_query=eff_query,
            content_type=ctype or "text/html",
            raw_body=body,
            distilled=distilled,
            latency_ms=round((time.perf_counter() - started) * 1000, 1),
            notes=notes,
        )

    return PageReadResult(
        ok=False,
        layer_used="direct_httpx",
        status_code=status_code,
        final_url=final_url,
        url_template=url_template,
        sample_query=eff_query,
        content_type=ctype,
        raw_body="",
        error=direct_err or f"HTTP {status_code}: не удалось прочитать страницу.",
        latency_ms=round((time.perf_counter() - started) * 1000, 1),
        notes=notes,
    )
