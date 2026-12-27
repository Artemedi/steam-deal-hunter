from __future__ import annotations

import json
import re
import xml.etree.ElementTree as ET
from urllib.parse import quote, urlparse

import httpx

from deal_hunter.collectors.base import DEFAULT_HEADERS
from deal_hunter.fx import FxConverter

STEAM_API_BASE = "https://api.steampowered.com"
STEAM_STORE_APPDETAILS = "https://store.steampowered.com/api/appdetails"

ROMAN_MAP = {
    "ii": "2",
    "iii": "3",
    "iv": "4",
    "v": "5",
    "vi": "6",
    "vii": "7",
    "viii": "8",
    "ix": "9",
    "x": "10",
    "xi": "11",
    "xii": "12",
    "xiii": "13",
    "xiv": "14",
    "xv": "15",
    "xvi": "16",
    "xvii": "17",
    "xviii": "18",
    "xix": "19",
    "xx": "20",
}

REGION_TO_CC = {
    "RU": "RU",
    "KZ": "KZ",
    "UA": "UA",
    "CIS": "KZ",
    "TR": "TR",
    "AR": "AR",
    "US": "US",
    "EU": "DE",
    "CH": "CH",
    "GLOBAL": "US",
}

CC_DEFAULT_CURRENCY = {
    "RU": "RUB",
    "KZ": "KZT",
    "UA": "UAH",
    "TR": "USD",
    "AR": "USD",
    "US": "USD",
    "DE": "EUR",
    "CH": "CHF",
}


class SteamProfileError(RuntimeError):
    """Raised when Steam profile/library/wishlist cannot be fetched or is private."""


def normalize_game_title(title: str) -> str:
    s = re.sub(r"[®™©]", "", (title or "").lower())
    s = re.sub(r"[:\-—–/·•|+_.,!?()\[\]{}\"']", " ", s)
    s = re.sub(r"\bthe\b", " ", s)
    return " ".join(ROMAN_MAP.get(tok, tok) for tok in s.split())


def region_to_steam_cc(region: str) -> str:
    return REGION_TO_CC.get((region or "RU").upper(), "RU")


def parse_profile_input(profile_url: str) -> tuple[str | None, str | None]:
    raw = (profile_url or "").strip()
    if not raw:
        raise SteamProfileError("Укажите ссылку на профиль Steam в настройках аккаунта.")
    if re.fullmatch(r"\d{17}", raw):
        return raw, None

    if not raw.startswith(("http://", "https://")):
        if "/" not in raw:
            return None, raw
        raw = "https://" + raw

    parsed = urlparse(raw)
    parts = [p for p in parsed.path.split("/") if p]
    if len(parts) >= 2 and parts[0].lower() == "profiles" and re.fullmatch(r"\d{17}", parts[1]):
        return parts[1], None
    if len(parts) >= 2 and parts[0].lower() == "id" and parts[1]:
        return None, parts[1]

    raise SteamProfileError(
        "Не удалось распознать ссылку профиля Steam. Используйте формат "
        "https://steamcommunity.com/id/<ник>/ или https://steamcommunity.com/profiles/<steamid64>/"
    )


async def resolve_steam_id64(
    profile_url: str,
    steam_api_key: str = "",
    client: httpx.AsyncClient | None = None,
    timeout: float = 15.0,
) -> str:
    steam_id64, vanity = parse_profile_input(profile_url)
    if steam_id64:
        return steam_id64
    assert vanity is not None

    own_client = client is None
    http = client or httpx.AsyncClient(timeout=timeout, headers=DEFAULT_HEADERS, follow_redirects=True)
    try:
        key = (steam_api_key or "").strip()
        if key:
            resp = await http.get(
                f"{STEAM_API_BASE}/ISteamUser/ResolveVanityURL/v1/",
                params={"key": key, "vanityurl": vanity},
            )
            if resp.status_code == 200:
                payload = resp.json().get("response") or {}
                if payload.get("success") == 1 and payload.get("steamid"):
                    return str(payload["steamid"])

        # Public XML fallback (works without Steam Web API key)
        xml_url = f"https://steamcommunity.com/id/{quote(vanity)}/?xml=1"
        resp = await http.get(xml_url)
        if resp.status_code != 200:
            raise SteamProfileError(f"Steam вернул HTTP {resp.status_code} при поиске профиля '{vanity}'.")
        try:
            root = ET.fromstring(resp.text)
        except ET.ParseError as exc:
            raise SteamProfileError(f"Не удалось разобрать ответ Steam для профиля '{vanity}'.") from exc

        err_el = root.find("error")
        if err_el is not None and (err_el.text or "").strip():
            raise SteamProfileError(f"Профиль Steam не найден: {(err_el.text or '').strip()}")

        sid_el = root.find("steamID64")
        if sid_el is None or not (sid_el.text or "").strip():
            raise SteamProfileError(f"Не удалось определить SteamID64 для '{vanity}'.")
        return sid_el.text.strip()
    finally:
        if own_client:
            await http.aclose()


async def fetch_owned_games(
    steam_id64: str,
    steam_api_key: str = "",
    client: httpx.AsyncClient | None = None,
    timeout: float = 20.0,
) -> list[dict]:
    own_client = client is None
    http = client or httpx.AsyncClient(timeout=timeout, headers=DEFAULT_HEADERS, follow_redirects=True)
    try:
        key = (steam_api_key or "").strip()
        if key:
            resp = await http.get(
                f"{STEAM_API_BASE}/IPlayerService/GetOwnedGames/v1/",
                params={
                    "key": key,
                    "steamid": steam_id64,
                    "include_appinfo": "1",
                    "include_played_free_games": "1",
                    "format": "json",
                },
            )
            if resp.status_code == 200:
                body = resp.json().get("response") or {}
                games = body.get("games")
                if isinstance(games, list):
                    return [
                        {
                            "app_id": int(g["appid"]),
                            "name": str(g.get("name", "")).strip() or f"App {g['appid']}",
                            "name_norm": normalize_game_title(str(g.get("name", ""))),
                        }
                        for g in games
                        if g.get("appid")
                    ]
                raise SteamProfileError(
                    "Список игр пуст или скрыт настройками приватности Steam "
                    "(откройте «Доступ к игровой информации» -> «Открытый»)."
                )

        # Public XML feed fallback (may redirect to /login on newer Steam rollouts)
        xml_url = f"https://steamcommunity.com/profiles/{steam_id64}/games/?tab=all&xml=1"
        resp = await http.get(xml_url)
        if resp.status_code != 200:
            raise SteamProfileError(f"Steam вернул HTTP {resp.status_code} при загрузке библиотеки.")
        if '"route":"/login"' in resp.text or resp.text.lstrip().lower().startswith("<!doctype html"):
            raise SteamProfileError(
                "Steam закрыл анонимный доступ к списку игр. Для синхронизации библиотеки укажите "
                "бесплатный Steam Web API Key во вкладке «5. Настройки» (получить: https://steamcommunity.com/dev/apikey)."
            )
        try:
            root = ET.fromstring(resp.text)
        except ET.ParseError as exc:
            raise SteamProfileError(
                "Не удалось прочитать библиотеку Steam. Укажите Steam Web API Key в настройках "
                "и проверьте, что «Доступ к игровой информации» открыт."
            ) from exc

        err_el = root.find("error")
        if err_el is not None and (err_el.text or "").strip():
            raise SteamProfileError(
                f"Steam не отдал библиотеку: {(err_el.text or '').strip()}. "
                "Проверьте, что «Мой профиль» и «Доступ к игровой информации» открыты."
            )

        games_el = root.find("games")
        if games_el is None:
            raise SteamProfileError(
                "Библиотека игр скрыта настройками приватности Steam "
                "(откройте «Доступ к игровой информации» -> «Открытый»)."
            )

        out: list[dict] = []
        for g in games_el.findall("game"):
            aid_el = g.find("appID")
            name_el = g.find("name")
            if aid_el is None or not (aid_el.text or "").strip().isdigit():
                continue
            app_id = int(aid_el.text.strip())
            name = (name_el.text or "").strip() if name_el is not None else f"App {app_id}"
            out.append(
                {
                    "app_id": app_id,
                    "name": name,
                    "name_norm": normalize_game_title(name),
                }
            )
        return out
    finally:
        if own_client:
            await http.aclose()


def _detect_currency_from_formatted(formatted: str, cc: str) -> str:
    txt = formatted or ""
    low = txt.lower()
    if "₽" in txt or "pуб" in low or "руб" in low:
        return "RUB"
    if "₸" in txt or "kzt" in low:
        return "KZT"
    if "₴" in txt or "uah" in low:
        return "UAH"
    if "€" in txt:
        return "EUR"
    if "£" in txt:
        return "GBP"
    if "zł" in low or "pln" in low:
        return "PLN"
    if "₺" in txt or "tl" in low:
        return "TRY"
    if "ars$" in low or "ars $" in low:
        return "ARS"
    if "r$" in low:
        return "BRL"
    if "hk$" in low:
        return "HKD"
    if "nt$" in low:
        return "TWD"
    if "cdn$" in low or "ca$" in low:
        return "CAD"
    if "a$" in low or "au$" in low:
        return "AUD"
    if "mex$" in low or "mx$" in low:
        return "MXN"
    if "$" in txt:
        return "USD"
    return CC_DEFAULT_CURRENCY.get(cc.upper(), "USD")


async def _fetch_store_items_metadata(
    app_ids: list[int],
    cc: str,
    fx: FxConverter,
    rates: dict[str, float],
    http: httpx.AsyncClient,
) -> dict[int, dict]:
    meta: dict[int, dict] = {}
    chunk_size = 50
    for i in range(0, len(app_ids), chunk_size):
        chunk = app_ids[i : i + chunk_size]
        input_json = json.dumps(
            {
                "ids": [{"appid": aid} for aid in chunk],
                "context": {"language": "russian", "country_code": cc},
                "data_request": {"include_basic_info": True, "include_assets": False},
            },
            separators=(",", ":"),
        )
        try:
            resp = await http.get(
                f"{STEAM_API_BASE}/IStoreBrowseService/GetItems/v1/",
                params={"input_json": input_json},
            )
            if resp.status_code != 200:
                continue
            items = (resp.json().get("response") or {}).get("store_items") or []
            for it in items:
                aid = it.get("appid")
                if not aid:
                    continue
                name = str(it.get("name", "")).strip()
                bpo = it.get("best_purchase_option") or {}
                price_rub: float | None = None
                disc: int | None = None
                if bpo and bpo.get("final_price_in_cents") is not None:
                    try:
                        final_val = float(bpo["final_price_in_cents"]) / 100.0
                        curr = _detect_currency_from_formatted(str(bpo.get("formatted_final_price", "")), cc)
                        price_rub = fx.to_rub(final_val, curr, rates)
                    except (ValueError, TypeError):
                        price_rub = None
                if bpo and bpo.get("discount_pct"):
                    try:
                        d = int(bpo["discount_pct"])
                        if d > 0:
                            disc = -d
                    except (ValueError, TypeError):
                        pass
                meta[int(aid)] = {
                    "name": name,
                    "price_rub": price_rub,
                    "discount_pct": disc,
                }
        except Exception:
            continue

    # Fallback for missing names via store appdetails (small batches)
    missing = [aid for aid in app_ids if aid not in meta or not meta[aid].get("name")]
    for aid in missing[:25]:
        try:
            resp = await http.get(
                STEAM_STORE_APPDETAILS,
                params={"appids": str(aid), "cc": cc, "l": "russian"},
            )
            if resp.status_code != 200:
                continue
            entry = resp.json().get(str(aid)) or {}
            if not entry.get("success"):
                continue
            data = entry.get("data") or {}
            name = str(data.get("name", "")).strip()
            po = data.get("price_overview") or {}
            price_rub = None
            disc = None
            if po and po.get("final") is not None:
                curr = str(po.get("currency", CC_DEFAULT_CURRENCY.get(cc, "USD"))).upper()
                price_rub = fx.to_rub(float(po["final"]) / 100.0, curr, rates)
                if po.get("discount_percent"):
                    disc = -abs(int(po["discount_percent"]))
            meta[aid] = {"name": name, "price_rub": price_rub, "discount_pct": disc}
        except Exception:
            continue

    return meta


async def fetch_steam_wishlist(
    steam_id64: str,
    region: str = "RU",
    fx: FxConverter | None = None,
    rates: dict[str, float] | None = None,
    steam_api_key: str = "",
    client: httpx.AsyncClient | None = None,
    timeout: float = 20.0,
) -> list[dict]:
    own_client = client is None
    http = client or httpx.AsyncClient(timeout=timeout, headers=DEFAULT_HEADERS, follow_redirects=True)
    converter = fx or FxConverter()
    cc = region_to_steam_cc(region)
    try:
        if rates is None:
            rates, _ = await converter.get_rates()

        params: dict[str, str] = {"steamid": steam_id64}
        if (steam_api_key or "").strip():
            params["key"] = steam_api_key.strip()

        resp = await http.get(f"{STEAM_API_BASE}/IWishlistService/GetWishlist/v1/", params=params)
        if resp.status_code != 200:
            raise SteamProfileError(
                f"Steam вернул HTTP {resp.status_code} при загрузке вишлиста. "
                "Убедитесь, что профиль и «Доступ к игровой информации» открыты."
            )

        body = resp.json().get("response") or {}
        raw_items = body.get("items") or []
        if not raw_items:
            return []

        # Sort by priority (lower positive priority first, 0 at end)
        def _prio_key(item: dict) -> tuple[int, int]:
            p = int(item.get("priority") or 0)
            return (0 if p > 0 else 1, p if p > 0 else 999999)

        raw_items.sort(key=_prio_key)
        app_ids = [int(it["appid"]) for it in raw_items if it.get("appid")]
        meta_map = await _fetch_store_items_metadata(app_ids, cc=cc, fx=converter, rates=rates, http=http)

        results: list[dict] = []
        for aid in app_ids:
            info = meta_map.get(aid) or {}
            name = str(info.get("name") or "").strip()
            if not name:
                continue
            results.append(
                {
                    "app_id": aid,
                    "name": name,
                    "steam_price_rub": info.get("price_rub"),
                    "steam_discount_pct": info.get("discount_pct"),
                }
            )
        return results
    finally:
        if own_client:
            await http.aclose()
