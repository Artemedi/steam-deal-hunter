from __future__ import annotations

import contextlib
import json
import sqlite3
import threading
from collections.abc import Iterator
from datetime import datetime, timezone
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

from deal_hunter.collectors.page_reader import UnsafeStoreUrlError, validate_public_http_url
from deal_hunter.collectors.steam_profile import normalize_game_title
from deal_hunter.models import (
    AppSettingsPublic,
    AppSettingsUpdate,
    LlmProfileCreate,
    LlmProfilePublic,
    OwnedOnAccount,
    SearchHistoryItem,
    SearchResponse,
    SteamAccount,
    StoreConfig,
    WishlistItem,
)

DEFAULT_MODEL = "nvidia/nemotron-3.5-super-vl:free"
DEFAULT_FALLBACK_MODELS: list[str] = []

SEED_ACCOUNTS: list[dict[str, Any]] = [
    {
        "name": "Основной (РФ)",
        "region": "RU",
        "currency": "RUB",
        "allow_gifts": 1,
        "allow_keys": 1,
        "steam_profile_url": "",
        "notes": "Российский регион Steam. Принимает РФ, РФ+СНГ и Global без исключения РФ.",
        "is_default": 1,
    },
    {
        "name": "Твинк (Казахстан)",
        "region": "KZ",
        "currency": "KZT",
        "allow_gifts": 1,
        "allow_keys": 1,
        "steam_profile_url": "",
        "notes": "Часто дешевле на играх издателей, ушедших из РФ (Helldivers 2, Cyberpunk и т.д.).",
        "is_default": 0,
    },
    {
        "name": "Аккаунт (Украина)",
        "region": "UA",
        "currency": "UAH",
        "allow_gifts": 1,
        "allow_keys": 1,
        "steam_profile_url": "",
        "notes": "Украинский регион Steam для сравнения цен в гривнах.",
        "is_default": 0,
    },
]

PROTECTED_STORE_ID = "steam_official"

SEED_STORES: list[dict[str, Any]] = [
    {
        "id": "steam_official",
        "name": "Steam Store (Официальный)",
        "kind": "builtin_steam",
        "enabled": 1,
        "is_builtin": 1,
        "url_template": "https://store.steampowered.com/api/storesearch/?term={query}&l=russian&cc={cc}",
        "default_currency": "RUB",
        "limit_count": 4,
        "notes": "Проверяет официальные цены Steam по регионам RU, KZ, UA и US с пересчётом в ₽.",
    },
    {
        "id": "plati",
        "name": "Plati.Market",
        "kind": "builtin_plati",
        "enabled": 1,
        "is_builtin": 1,
        "url_template": "https://plati.io/api/search.ashx?query={query}",
        "default_currency": "RUB",
        "limit_count": 14,
        "notes": "Официальный JSON API без браузера. Много шума (оффлайн-аккаунты, GOG/Xbox, СНГ без РФ), отлично фильтруется LLM.",
    },
    {
        "id": "steampay",
        "name": "Steampay",
        "kind": "custom_html",
        "enabled": 1,
        "is_builtin": 0,
        "url_template": "https://steampay.com/search?q={query}",
        "default_currency": "RUB",
        "limit_count": 8,
        "card_selector": "a.catalog-item",
        "title_selector": ".catalog-item__name",
        "price_selector": ".catalog-item__price",
        "link_selector": "",
        "desc_selector": ".catalog-item__info",
        "notes": "Предустановленная кастомная HTML-площадка (пример готового CSS-парсера).",
    },
    {
        "id": "igrovoy_rt",
        "name": "Ростелеком Игры",
        "kind": "builtin_igrovoy_rt",
        "enabled": 1,
        "is_builtin": 1,
        "url_template": "https://igrovoy.rt.ru/search?search={query}",
        "default_currency": "RUB",
        "limit_count": 6,
        "notes": "SSR HTML. Поиск шумный (до 88% мусора и krome-rf в slug), поэтому проходит через LLM.",
    },
    {
        "id": "iwillplay",
        "name": "iWillPlay (Агрегатор)",
        "kind": "builtin_iwillplay",
        "enabled": 1,
        "is_builtin": 1,
        "url_template": "https://iwillplay.ru/games?search={query}",
        "default_currency": "RUB",
        "limit_count": 6,
        "notes": "Агрегатор Steam-цен и скидок. Помогает быстро увидеть ориентир рынка и издания.",
    },
    {
        "id": "ggsel",
        "name": "GGSel",
        "kind": "builtin_ggsel",
        "enabled": 0,
        "is_builtin": 1,
        "url_template": "https://ggsel.net/search/{query}",
        "default_currency": "RUB",
        "limit_count": 8,
        "notes": "По умолчанию выключен: защищён Qrator anti-bot challenge (HTTP 401).",
    },
    {
        "id": "keysforgamers",
        "name": "KeysForGamers",
        "kind": "builtin_keysforgamers",
        "enabled": 0,
        "is_builtin": 1,
        "url_template": "https://keysforgamers.com/ru/buy-game-keys?name={query}",
        "default_currency": "RUB",
        "limit_count": 8,
        "notes": "По умолчанию выключен: защищён Cloudflare Turnstile после загрузки Vue SPA.",
    },
]


def mask_api_key(key: str) -> str:
    k = (key or "").strip()
    if not k:
        return ""
    if len(k) <= 12:
        return "*" * len(k)
    return f"{k[:7]}...{k[-4:]}"


class Database:
    def __init__(self, db_path: Path) -> None:
        self.db_path = db_path
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self._init_db()

    @contextlib.contextmanager
    def _connect(self) -> Iterator[sqlite3.Connection]:
        conn = sqlite3.connect(str(self.db_path), timeout=15.0)
        conn.row_factory = sqlite3.Row
        try:
            conn.execute("PRAGMA busy_timeout = 15000;")
            conn.execute("PRAGMA foreign_keys = ON;")
            yield conn
        except Exception:
            conn.rollback()
            raise
        finally:
            conn.close()

    def _init_db(self) -> None:
        with self._lock, self._connect() as conn:
            conn.execute("PRAGMA journal_mode = WAL;")
            conn.execute("PRAGMA synchronous = NORMAL;")
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS steam_accounts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    region TEXT NOT NULL,
                    currency TEXT NOT NULL,
                    allow_gifts INTEGER NOT NULL DEFAULT 1,
                    allow_keys INTEGER NOT NULL DEFAULT 1,
                    steam_profile_url TEXT NOT NULL DEFAULT '',
                    steam_id64 TEXT NOT NULL DEFAULT '',
                    library_synced_at TEXT,
                    notes TEXT NOT NULL DEFAULT '',
                    is_default INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS account_owned_games (
                    account_id INTEGER NOT NULL,
                    app_id INTEGER NOT NULL,
                    name TEXT NOT NULL,
                    name_norm TEXT NOT NULL,
                    synced_at TEXT NOT NULL,
                    PRIMARY KEY (account_id, app_id)
                );
                CREATE INDEX IF NOT EXISTS idx_owned_appid ON account_owned_games(app_id);
                CREATE INDEX IF NOT EXISTS idx_owned_name ON account_owned_games(name_norm);
                CREATE TABLE IF NOT EXISTS stores (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    is_builtin INTEGER NOT NULL DEFAULT 0,
                    url_template TEXT NOT NULL DEFAULT '',
                    default_currency TEXT NOT NULL DEFAULT 'RUB',
                    limit_count INTEGER NOT NULL DEFAULT 10,
                    card_selector TEXT NOT NULL DEFAULT '',
                    title_selector TEXT NOT NULL DEFAULT '',
                    price_selector TEXT NOT NULL DEFAULT '',
                    link_selector TEXT NOT NULL DEFAULT '',
                    desc_selector TEXT NOT NULL DEFAULT '',
                    items_path TEXT NOT NULL DEFAULT '',
                    title_field TEXT NOT NULL DEFAULT '',
                    price_field TEXT NOT NULL DEFAULT '',
                    url_field TEXT NOT NULL DEFAULT '',
                    desc_field TEXT NOT NULL DEFAULT '',
                    notes TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS wishlist (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    query TEXT NOT NULL,
                    account_id INTEGER,
                    steam_app_id INTEGER,
                    source TEXT NOT NULL DEFAULT 'manual',
                    target_price_rub REAL,
                    last_best_price_rub REAL,
                    prev_best_price_rub REAL,
                    last_best_store TEXT NOT NULL DEFAULT '',
                    last_best_seller TEXT NOT NULL DEFAULT '',
                    last_best_delivery TEXT NOT NULL DEFAULT '',
                    last_best_url TEXT NOT NULL DEFAULT '',
                    last_best_region TEXT NOT NULL DEFAULT '',
                    last_steam_price_rub REAL,
                    last_steam_discount_pct INTEGER,
                    last_checked_at TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_wishlist_acc_app ON wishlist(account_id, steam_app_id);
                CREATE INDEX IF NOT EXISTS idx_wishlist_acc_query ON wishlist(account_id, LOWER(query));
                CREATE TABLE IF NOT EXISTS search_history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    query TEXT NOT NULL,
                    account_name TEXT NOT NULL,
                    account_region TEXT NOT NULL,
                    search_mode TEXT NOT NULL,
                    matcher_mode TEXT NOT NULL,
                    best_account_price_rub REAL,
                    best_account_store TEXT NOT NULL DEFAULT '',
                    best_other_price_rub REAL,
                    best_other_region TEXT NOT NULL DEFAULT '',
                    total_offers INTEGER NOT NULL DEFAULT 0,
                    response_json TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS steam_price_history_cache (
                    app_id INTEGER NOT NULL,
                    country TEXT NOT NULL,
                    payload_json TEXT NOT NULL,
                    updated_at REAL NOT NULL,
                    PRIMARY KEY (app_id, country)
                );
                CREATE TABLE IF NOT EXISTS llm_profiles (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL UNIQUE,
                    api_provider TEXT NOT NULL DEFAULT 'openrouter',
                    api_base_url TEXT NOT NULL DEFAULT 'https://openrouter.ai/api/v1',
                    api_key TEXT NOT NULL DEFAULT '',
                    model TEXT NOT NULL DEFAULT '',
                    fallback_models TEXT NOT NULL DEFAULT '[]',
                    free_only INTEGER NOT NULL DEFAULT 1,
                    created_at TEXT NOT NULL
                );
                """
            )
            # Soft-migrate existing databases
            def _ensure_col(table: str, col: str, ddl: str) -> None:
                cols = {r["name"] for r in conn.execute(f"PRAGMA table_info({table})").fetchall()}
                if col not in cols:
                    conn.execute(f"ALTER TABLE {table} ADD COLUMN {col} {ddl}")

            _ensure_col("steam_accounts", "steam_id64", "TEXT NOT NULL DEFAULT ''")
            _ensure_col("steam_accounts", "library_synced_at", "TEXT")
            _ensure_col("wishlist", "steam_app_id", "INTEGER")
            _ensure_col("wishlist", "source", "TEXT NOT NULL DEFAULT 'manual'")
            _ensure_col("wishlist", "last_best_seller", "TEXT NOT NULL DEFAULT ''")
            _ensure_col("wishlist", "last_best_delivery", "TEXT NOT NULL DEFAULT ''")
            _ensure_col("wishlist", "last_steam_price_rub", "REAL")
            _ensure_col("wishlist", "last_steam_discount_pct", "INTEGER")
            _ensure_col("wishlist", "last_check_fallback", "INTEGER NOT NULL DEFAULT 0")

            # Seed accounts if empty
            if conn.execute("SELECT COUNT(*) FROM steam_accounts").fetchone()[0] == 0:
                for acc in SEED_ACCOUNTS:
                    conn.execute(
                        """
                        INSERT INTO steam_accounts
                        (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default)
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            acc["name"],
                            acc["region"],
                            acc["currency"],
                            acc["allow_gifts"],
                            acc["allow_keys"],
                            acc["steam_profile_url"],
                            acc["notes"],
                            acc["is_default"],
                        ),
                    )
            # Seed stores if empty
            if conn.execute("SELECT COUNT(*) FROM stores").fetchone()[0] == 0:
                for st in SEED_STORES:
                    conn.execute(
                        """
                        INSERT INTO stores
                        (id, name, kind, enabled, is_builtin, url_template, default_currency, limit_count,
                         card_selector, title_selector, price_selector, link_selector, desc_selector,
                         items_path, title_field, price_field, url_field, desc_field, notes)
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            st["id"],
                            st["name"],
                            st["kind"],
                            st["enabled"],
                            st["is_builtin"],
                            st["url_template"],
                            st["default_currency"],
                            st["limit_count"],
                            st.get("card_selector", ""),
                            st.get("title_selector", ""),
                            st.get("price_selector", ""),
                            st.get("link_selector", ""),
                            st.get("desc_selector", ""),
                            st.get("items_path", ""),
                            st.get("title_field", ""),
                            st.get("price_field", ""),
                            st.get("url_field", ""),
                            st.get("desc_field", ""),
                            st.get("notes", ""),
                        ),
                    )
            # Seed default settings if absent
            defaults = {
                "api_key": "",
                "api_provider": "openrouter",
                "api_base_url": "https://openrouter.ai/api/v1",
                "steam_api_key": "",
                "model": DEFAULT_MODEL,
                "fallback_models": json.dumps(DEFAULT_FALLBACK_MODELS),
                "free_only": "1",
                "edition_delta_pct": "15",
                "default_matcher_mode": "hybrid_all",
                "default_search_mode": "account_only",
                "show_debug_info": "0",
                "show_price_scale": "1",
                "history_limit": "50",
                "wishlist_concurrency": "3",
            }
            for k, v in defaults.items():
                conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES (?, ?)", (k, v))
            conn.commit()

    # ---------- Settings ----------
    def get_raw_settings(self) -> dict[str, Any]:
        with self._lock, self._connect() as conn:
            rows = conn.execute("SELECT key, value FROM settings").fetchall()
            data = {r["key"]: r["value"] for r in rows}
        try:
            fallbacks = json.loads(data.get("fallback_models", "[]"))
            if not isinstance(fallbacks, list):
                fallbacks = DEFAULT_FALLBACK_MODELS
        except Exception:
            fallbacks = DEFAULT_FALLBACK_MODELS
        try:
            delta_pct = max(0, min(100, int(data.get("edition_delta_pct", "15"))))
        except (TypeError, ValueError):
            delta_pct = 15
        try:
            history_limit = max(10, min(500, int(data.get("history_limit", "50"))))
        except (TypeError, ValueError):
            history_limit = 50
        try:
            wishlist_concurrency = max(1, min(8, int(data.get("wishlist_concurrency", "3"))))
        except (TypeError, ValueError):
            wishlist_concurrency = 3
        return {
            "api_key": str(data.get("api_key", "")).strip(),
            "api_provider": str(data.get("api_provider", "openrouter")).strip() or "openrouter",
            "api_base_url": (str(data.get("api_base_url", "https://openrouter.ai/api/v1")).strip() or "https://openrouter.ai/api/v1").rstrip("/"),
            "steam_api_key": str(data.get("steam_api_key", "")).strip(),
            "model": str(data.get("model", DEFAULT_MODEL)).strip() or DEFAULT_MODEL,
            "fallback_models": [str(m).strip() for m in fallbacks if str(m).strip()],
            "free_only": data.get("free_only", "1") == "1",
            "edition_delta_pct": delta_pct,
            "default_matcher_mode": data.get("default_matcher_mode", "hybrid_all"),
            "default_search_mode": data.get("default_search_mode", "account_only"),
            "show_debug_info": data.get("show_debug_info", "0") == "1",
            "show_price_scale": data.get("show_price_scale", "1") == "1",
            "history_limit": history_limit,
            "wishlist_concurrency": wishlist_concurrency,
        }

    def get_public_settings(self) -> AppSettingsPublic:
        raw = self.get_raw_settings()
        return AppSettingsPublic(
            has_api_key=bool(raw["api_key"]),
            api_key_masked=mask_api_key(raw["api_key"]),
            api_provider=raw["api_provider"],
            api_base_url=raw["api_base_url"],
            has_steam_api_key=bool(raw["steam_api_key"]),
            steam_api_key_masked=mask_api_key(raw["steam_api_key"]),
            model=raw["model"],
            fallback_models=raw["fallback_models"],
            free_only=raw["free_only"],
            edition_delta_pct=raw["edition_delta_pct"],
            default_matcher_mode=raw["default_matcher_mode"],
            default_search_mode=raw["default_search_mode"],
            show_debug_info=raw["show_debug_info"],
            show_price_scale=raw["show_price_scale"],
            history_limit=raw["history_limit"],
            wishlist_concurrency=raw["wishlist_concurrency"],
        )

    @staticmethod
    def _url_origin(url: str) -> tuple[str, str, int | None]:
        p = urlparse((url or "").strip())
        return (p.scheme.lower(), (p.hostname or "").lower(), p.port)

    def update_settings(self, upd: AppSettingsUpdate) -> AppSettingsPublic:
        with self._lock, self._connect() as conn:
            cur_base_row = conn.execute("SELECT value FROM settings WHERE key = 'api_base_url'").fetchone()
            cur_base = str(cur_base_row["value"]).strip() if cur_base_row else "https://openrouter.ai/api/v1"

            new_base: str | None = None
            if upd.api_base_url is not None and upd.api_base_url.strip():
                candidate_base = upd.api_base_url.strip().rstrip("/")
                parsed_base = urlparse(candidate_base)
                if parsed_base.scheme.lower() not in ("http", "https") or not parsed_base.hostname:
                    raise ValueError("Base URL должен начинаться с http:// или https:// и содержать имя хоста.")
                if parsed_base.fragment or parsed_base.query or parsed_base.username or parsed_base.password:
                    raise ValueError("Base URL не должен содержать query-параметры, #-фрагмент или user:pass@.")
                host_l = (parsed_base.hostname or "").lower()
                if host_l not in ("127.0.0.1", "localhost", "::1", "host.docker.internal"):
                    validate_public_http_url(candidate_base, resolve_dns=False)
                new_base = candidate_base
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_base_url', ?)",
                    (new_base,),
                )

            has_new_key = bool(upd.api_key is not None and upd.api_key.strip())
            origin_changed = new_base is not None and self._url_origin(new_base) != self._url_origin(cur_base)

            if upd.clear_api_key or (origin_changed and not has_new_key):
                conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', '')")
            elif has_new_key:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', ?)",
                    (upd.api_key.strip(),),  # type: ignore[union-attr]
                )
            if upd.api_provider is not None and upd.api_provider.strip():
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_provider', ?)",
                    (upd.api_provider.strip(),),
                )
            if upd.clear_steam_api_key:
                conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', '')")
            elif upd.steam_api_key is not None and upd.steam_api_key.strip():
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', ?)",
                    (upd.steam_api_key.strip(),),
                )
            if upd.model is not None and upd.model.strip():
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('model', ?)",
                    (upd.model.strip(),),
                )
            if upd.fallback_models is not None:
                clean = [m.strip() for m in upd.fallback_models if m.strip()]
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('fallback_models', ?)",
                    (json.dumps(clean),),
                )
            if upd.free_only is not None:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('free_only', ?)",
                    ("1" if upd.free_only else "0",),
                )
            if upd.edition_delta_pct is not None:
                val = max(0, min(100, int(upd.edition_delta_pct)))
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('edition_delta_pct', ?)",
                    (str(val),),
                )
            if upd.default_matcher_mode is not None:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('default_matcher_mode', ?)",
                    (upd.default_matcher_mode,),
                )
            if upd.default_search_mode is not None:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('default_search_mode', ?)",
                    (upd.default_search_mode,),
                )
            if upd.show_debug_info is not None:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('show_debug_info', ?)",
                    ("1" if upd.show_debug_info else "0",),
                )
            if upd.show_price_scale is not None:
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('show_price_scale', ?)",
                    ("1" if upd.show_price_scale else "0",),
                )
            if upd.history_limit is not None:
                h_val = max(10, min(500, int(upd.history_limit)))
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('history_limit', ?)",
                    (str(h_val),),
                )
            if upd.wishlist_concurrency is not None:
                c_val = max(1, min(8, int(upd.wishlist_concurrency)))
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('wishlist_concurrency', ?)",
                    (str(c_val),),
                )
            conn.commit()
        return self.get_public_settings()

    # ---------- LLM Profiles ----------
    @staticmethod
    def _validate_llm_base_url(raw_url: str) -> str:
        candidate = (raw_url or "").strip().rstrip("/")
        parsed = urlparse(candidate)
        if parsed.scheme.lower() not in ("http", "https") or not parsed.hostname:
            raise ValueError("Base URL должен начинаться с http:// или https:// и содержать имя хоста.")
        if parsed.fragment or parsed.query or parsed.username or parsed.password:
            raise ValueError("Base URL не должен содержать query-параметры, #-фрагмент или user:pass@.")
        host_l = (parsed.hostname or "").lower()
        if host_l not in ("127.0.0.1", "localhost", "::1", "host.docker.internal"):
            validate_public_http_url(candidate, resolve_dns=False)
        return candidate

    @staticmethod
    def _row_to_llm_profile(row: sqlite3.Row) -> LlmProfilePublic:
        try:
            fbs = json.loads(row["fallback_models"] or "[]")
            if not isinstance(fbs, list):
                fbs = []
        except Exception:
            fbs = []
        raw_key = str(row["api_key"] or "").strip()
        return LlmProfilePublic(
            id=int(row["id"]),
            name=str(row["name"]),
            api_provider=str(row["api_provider"] or "openrouter"),
            api_base_url=str(row["api_base_url"] or "https://openrouter.ai/api/v1"),
            has_api_key=bool(raw_key),
            api_key_masked=mask_api_key(raw_key),
            model=str(row["model"] or DEFAULT_MODEL),
            fallback_models=[str(m).strip() for m in fbs if str(m).strip()],
            free_only=bool(row["free_only"]),
            created_at=str(row["created_at"] or ""),
        )

    def list_llm_profiles(self) -> list[LlmProfilePublic]:
        with self._lock, self._connect() as conn:
            rows = conn.execute("SELECT * FROM llm_profiles ORDER BY id ASC").fetchall()
            return [self._row_to_llm_profile(r) for r in rows]

    def save_llm_profile(self, prof: LlmProfileCreate) -> LlmProfilePublic:
        name = (prof.name or "").strip()[:64]
        if not name:
            raise ValueError("Укажите название профиля LLM.")
        provider = (prof.api_provider or "openrouter").strip() or "openrouter"
        base_url = self._validate_llm_base_url(prof.api_base_url or "https://openrouter.ai/api/v1")
        model = (prof.model or "").strip() or DEFAULT_MODEL
        fallbacks = [str(m).strip() for m in (prof.fallback_models or []) if str(m).strip()]
        free_only = bool(prof.free_only) if provider == "openrouter" else False

        explicit_key = (prof.api_key or "").strip() if prof.api_key is not None else ""
        now = datetime.now(timezone.utc).isoformat()

        with self._lock, self._connect() as conn:
            existing = conn.execute("SELECT * FROM llm_profiles WHERE LOWER(name) = LOWER(?)", (name,)).fetchone()
            if explicit_key:
                final_key = explicit_key
            else:
                inherited_key = ""
                if prof.use_current_key:
                    cur_base_row = conn.execute("SELECT value FROM settings WHERE key = 'api_base_url'").fetchone()
                    cur_key_row = conn.execute("SELECT value FROM settings WHERE key = 'api_key'").fetchone()
                    cur_base = str(cur_base_row["value"]).strip() if cur_base_row else ""
                    cur_key = str(cur_key_row["value"]).strip() if cur_key_row else ""
                    if cur_key and self._url_origin(cur_base) == self._url_origin(base_url):
                        inherited_key = cur_key
                if inherited_key:
                    final_key = inherited_key
                elif existing is not None and self._url_origin(str(existing["api_base_url"])) == self._url_origin(base_url):
                    final_key = str(existing["api_key"] or "").strip()
                else:
                    final_key = ""

            if existing is not None:
                pid = int(existing["id"])
                conn.execute(
                    """
                    UPDATE llm_profiles
                    SET name=?, api_provider=?, api_base_url=?, api_key=?, model=?, fallback_models=?, free_only=?
                    WHERE id=?
                    """,
                    (name, provider, base_url, final_key, model, json.dumps(fallbacks), 1 if free_only else 0, pid),
                )
            else:
                cnt = conn.execute("SELECT COUNT(*) FROM llm_profiles").fetchone()[0]
                if cnt >= 30:
                    raise ValueError("Достигнут лимит профилей LLM (макс. 30).")
                cur = conn.execute(
                    """
                    INSERT INTO llm_profiles
                    (name, api_provider, api_base_url, api_key, model, fallback_models, free_only, created_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (name, provider, base_url, final_key, model, json.dumps(fallbacks), 1 if free_only else 0, now),
                )
                pid = int(cur.lastrowid)
            conn.commit()
            row = conn.execute("SELECT * FROM llm_profiles WHERE id = ?", (pid,)).fetchone()
            return self._row_to_llm_profile(row)

    def activate_llm_profile(self, profile_id: int) -> AppSettingsPublic | None:
        with self._lock, self._connect() as conn:
            row = conn.execute("SELECT * FROM llm_profiles WHERE id = ?", (int(profile_id),)).fetchone()
            if not row:
                return None
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_provider', ?)", (str(row["api_provider"]),))
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_base_url', ?)", (str(row["api_base_url"]),))
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', ?)", (str(row["api_key"] or ""),))
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('model', ?)", (str(row["model"]),))
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('fallback_models', ?)", (str(row["fallback_models"] or "[]"),))
            conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('free_only', ?)", ("1" if row["free_only"] else "0",))
            conn.commit()
        return self.get_public_settings()

    def delete_llm_profile(self, profile_id: int) -> bool:
        with self._lock, self._connect() as conn:
            cur = conn.execute("DELETE FROM llm_profiles WHERE id = ?", (int(profile_id),))
            conn.commit()
            return bool(cur.rowcount)

    # ---------- Steam Accounts ----------
    @staticmethod
    def _row_to_account(row: sqlite3.Row) -> SteamAccount:
        keys = row.keys()
        return SteamAccount(
            id=row["id"],
            name=row["name"],
            region=row["region"],
            currency=row["currency"],
            allow_gifts=bool(row["allow_gifts"]),
            allow_keys=bool(row["allow_keys"]),
            steam_profile_url=row["steam_profile_url"],
            steam_id64=row["steam_id64"] if "steam_id64" in keys else "",
            owned_games_count=int(row["owned_games_count"]) if "owned_games_count" in keys else 0,
            library_synced_at=row["library_synced_at"] if "library_synced_at" in keys else None,
            notes=row["notes"],
            is_default=bool(row["is_default"]),
        )

    def _select_account_sql(self, where: str = "") -> str:
        return (
            "SELECT a.*, "
            "(SELECT COUNT(*) FROM account_owned_games g WHERE g.account_id = a.id) AS owned_games_count "
            f"FROM steam_accounts a {where}"
        )

    def list_accounts(self) -> list[SteamAccount]:
        with self._lock, self._connect() as conn:
            rows = conn.execute(
                self._select_account_sql("ORDER BY a.is_default DESC, a.id ASC")
            ).fetchall()
            return [self._row_to_account(r) for r in rows]

    def get_account_by_id(self, account_id: int) -> SteamAccount | None:
        with self._lock, self._connect() as conn:
            row = conn.execute(self._select_account_sql("WHERE a.id = ?"), (account_id,)).fetchone()
            return self._row_to_account(row) if row else None

    def get_account(self, account_id: int | None) -> SteamAccount:
        accounts = self.list_accounts()
        if account_id is not None:
            for a in accounts:
                if a.id == account_id:
                    return a
        for a in accounts:
            if a.is_default:
                return a
        if accounts:
            return accounts[0]
        return SteamAccount(id=None, name="Основной (РФ)", region="RU", currency="RUB", is_default=True)

    def create_account(self, acc: SteamAccount) -> SteamAccount:
        with self._lock, self._connect() as conn:
            if acc.is_default:
                conn.execute("UPDATE steam_accounts SET is_default = 0")
            cur = conn.execute(
                """
                INSERT INTO steam_accounts
                (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    acc.name.strip(),
                    acc.region,
                    acc.currency,
                    1 if acc.allow_gifts else 0,
                    1 if acc.allow_keys else 0,
                    acc.steam_profile_url.strip(),
                    acc.notes.strip(),
                    1 if acc.is_default else 0,
                ),
            )
            new_id = int(cur.lastrowid)
            conn.commit()
            row = conn.execute(self._select_account_sql("WHERE a.id = ?"), (new_id,)).fetchone()
            return self._row_to_account(row)

    def update_account(self, account_id: int, acc: SteamAccount) -> SteamAccount | None:
        with self._lock, self._connect() as conn:
            exists = conn.execute(
                "SELECT id, steam_profile_url FROM steam_accounts WHERE id = ?", (account_id,)
            ).fetchone()
            if not exists:
                return None
            if acc.is_default:
                conn.execute("UPDATE steam_accounts SET is_default = 0")
            new_url = acc.steam_profile_url.strip()
            url_changed = new_url != (exists["steam_profile_url"] or "").strip()
            if url_changed:
                conn.execute(
                    """
                    UPDATE steam_accounts
                    SET name=?, region=?, currency=?, allow_gifts=?, allow_keys=?,
                        steam_profile_url=?, steam_id64='', library_synced_at=NULL, notes=?, is_default=?
                    WHERE id=?
                    """,
                    (
                        acc.name.strip(),
                        acc.region,
                        acc.currency,
                        1 if acc.allow_gifts else 0,
                        1 if acc.allow_keys else 0,
                        new_url,
                        acc.notes.strip(),
                        1 if acc.is_default else 0,
                        account_id,
                    ),
                )
                conn.execute("DELETE FROM account_owned_games WHERE account_id = ?", (account_id,))
            else:
                conn.execute(
                    """
                    UPDATE steam_accounts
                    SET name=?, region=?, currency=?, allow_gifts=?, allow_keys=?,
                        steam_profile_url=?, notes=?, is_default=?
                    WHERE id=?
                    """,
                    (
                        acc.name.strip(),
                        acc.region,
                        acc.currency,
                        1 if acc.allow_gifts else 0,
                        1 if acc.allow_keys else 0,
                        new_url,
                        acc.notes.strip(),
                        1 if acc.is_default else 0,
                        account_id,
                    ),
                )
            conn.commit()
            row = conn.execute(self._select_account_sql("WHERE a.id = ?"), (account_id,)).fetchone()
            return self._row_to_account(row)

    def delete_account(self, account_id: int) -> bool:
        with self._lock, self._connect() as conn:
            total_accounts = int(conn.execute("SELECT COUNT(*) FROM steam_accounts").fetchone()[0])
            target = conn.execute("SELECT id FROM steam_accounts WHERE id = ?", (account_id,)).fetchone()
            if not target:
                return False
            if total_accounts <= 1:
                raise ValueError("Нельзя удалить единственный оставшийся аккаунт.")
            conn.execute("DELETE FROM account_owned_games WHERE account_id = ?", (account_id,))
            conn.execute("DELETE FROM wishlist WHERE account_id = ? AND source = 'steam_wishlist'", (account_id,))
            conn.execute("UPDATE wishlist SET account_id = NULL WHERE account_id = ?", (account_id,))
            cur = conn.execute("DELETE FROM steam_accounts WHERE id = ?", (account_id,))
            if cur.rowcount and conn.execute("SELECT COUNT(*) FROM steam_accounts WHERE is_default = 1").fetchone()[0] == 0:
                first = conn.execute("SELECT id FROM steam_accounts ORDER BY id ASC LIMIT 1").fetchone()
                if first:
                    conn.execute("UPDATE steam_accounts SET is_default = 1 WHERE id = ?", (first["id"],))
            conn.commit()
            return bool(cur.rowcount)

    # ---------- Owned Games Cache ----------
    def replace_owned_games(self, account_id: int, steam_id64: str, games: list[dict[str, Any]]) -> SteamAccount | None:
        now = datetime.now(timezone.utc).isoformat()
        with self._lock, self._connect() as conn:
            exists = conn.execute("SELECT id FROM steam_accounts WHERE id = ?", (account_id,)).fetchone()
            if not exists:
                return None
            conn.execute("DELETE FROM account_owned_games WHERE account_id = ?", (account_id,))
            if games:
                conn.executemany(
                    """
                    INSERT OR REPLACE INTO account_owned_games
                    (account_id, app_id, name, name_norm, synced_at)
                    VALUES (?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            account_id,
                            int(g["app_id"]),
                            str(g.get("name", "")).strip(),
                            str(g.get("name_norm") or normalize_game_title(str(g.get("name", "")))),
                            now,
                        )
                        for g in games
                        if g.get("app_id")
                    ],
                )
            conn.execute(
                "UPDATE steam_accounts SET steam_id64 = ?, library_synced_at = ? WHERE id = ?",
                (steam_id64, now, account_id),
            )
            conn.commit()
            row = conn.execute(self._select_account_sql("WHERE a.id = ?"), (account_id,)).fetchone()
            return self._row_to_account(row)

    def save_account_steam_id64(self, account_id: int, steam_id64: str) -> None:
        with self._lock, self._connect() as conn:
            conn.execute("UPDATE steam_accounts SET steam_id64 = ? WHERE id = ?", (steam_id64, account_id))
            conn.commit()

    def find_owned_accounts(self, app_id: int | None, query: str) -> list[OwnedOnAccount]:
        found: dict[int, OwnedOnAccount] = {}
        with self._lock, self._connect() as conn:
            if app_id:
                rows = conn.execute(
                    """
                    SELECT a.id, a.name, a.region
                    FROM account_owned_games g
                    JOIN steam_accounts a ON a.id = g.account_id
                    WHERE g.app_id = ?
                    ORDER BY a.is_default DESC, a.id ASC
                    """,
                    (int(app_id),),
                ).fetchall()
                for r in rows:
                    found[int(r["id"])] = OwnedOnAccount(
                        account_id=int(r["id"]),
                        account_name=r["name"],
                        account_region=r["region"],
                        matched_by="app_id",
                    )

            qnorm = normalize_game_title(query)
            if qnorm:
                rows = conn.execute(
                    """
                    SELECT a.id, a.name, a.region
                    FROM account_owned_games g
                    JOIN steam_accounts a ON a.id = g.account_id
                    WHERE g.name_norm = ?
                    ORDER BY a.is_default DESC, a.id ASC
                    """,
                    (qnorm,),
                ).fetchall()
                for r in rows:
                    aid = int(r["id"])
                    if aid not in found:
                        found[aid] = OwnedOnAccount(
                            account_id=aid,
                            account_name=r["name"],
                            account_region=r["region"],
                            matched_by="title",
                        )
        return list(found.values())

    # ---------- Stores ----------
    @staticmethod
    def _row_to_store(row: sqlite3.Row) -> StoreConfig:
        return StoreConfig(
            id=row["id"],
            name=row["name"],
            kind=row["kind"],
            enabled=bool(row["enabled"]),
            is_builtin=bool(row["is_builtin"]),
            url_template=row["url_template"],
            default_currency=row["default_currency"],
            limit=row["limit_count"],
            card_selector=row["card_selector"],
            title_selector=row["title_selector"],
            price_selector=row["price_selector"],
            link_selector=row["link_selector"],
            desc_selector=row["desc_selector"],
            items_path=row["items_path"],
            title_field=row["title_field"],
            price_field=row["price_field"],
            url_field=row["url_field"],
            desc_field=row["desc_field"],
            notes=row["notes"],
        )

    def list_stores(self) -> list[StoreConfig]:
        with self._lock, self._connect() as conn:
            rows = conn.execute("SELECT * FROM stores ORDER BY is_builtin DESC, rowid ASC").fetchall()
            return [self._row_to_store(r) for r in rows]

    def get_store(self, store_id: str) -> StoreConfig | None:
        with self._lock, self._connect() as conn:
            row = conn.execute("SELECT * FROM stores WHERE id = ?", (store_id,)).fetchone()
            return self._row_to_store(row) if row else None

    def upsert_store(self, st: StoreConfig) -> StoreConfig:
        with self._lock, self._connect() as conn:
            conn.execute(
                """
                INSERT OR REPLACE INTO stores
                (id, name, kind, enabled, is_builtin, url_template, default_currency, limit_count,
                 card_selector, title_selector, price_selector, link_selector, desc_selector,
                 items_path, title_field, price_field, url_field, desc_field, notes)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    st.id.strip(),
                    st.name.strip(),
                    st.kind,
                    1 if st.enabled else 0,
                    1 if st.is_builtin else 0,
                    st.url_template.strip(),
                    st.default_currency,
                    max(1, min(30, int(st.limit))),
                    st.card_selector.strip(),
                    st.title_selector.strip(),
                    st.price_selector.strip(),
                    st.link_selector.strip(),
                    st.desc_selector.strip(),
                    st.items_path.strip(),
                    st.title_field.strip(),
                    st.price_field.strip(),
                    st.url_field.strip(),
                    st.desc_field.strip(),
                    st.notes.strip(),
                ),
            )
            conn.commit()
            row = conn.execute("SELECT * FROM stores WHERE id = ?", (st.id.strip(),)).fetchone()
            return self._row_to_store(row)

    def delete_store(self, store_id: str) -> bool:
        sid = store_id.strip()
        if sid == PROTECTED_STORE_ID:
            raise ValueError(
                "Нельзя удалить Steam Store — он используется как опорная цена. Вы можете отключить его переключателем."
            )
        with self._lock, self._connect() as conn:
            cur = conn.execute("DELETE FROM stores WHERE id = ?", (sid,))
            conn.commit()
            return bool(cur.rowcount)

    def restore_builtin_stores(self) -> tuple[int, list[StoreConfig]]:
        restored = 0
        with self._lock, self._connect() as conn:
            for st in SEED_STORES:
                if not st.get("is_builtin"):
                    continue
                exists = conn.execute(
                    "SELECT 1 FROM stores WHERE id = ?", (st["id"],)
                ).fetchone()
                if exists is None:
                    conn.execute(
                        """
                        INSERT INTO stores
                        (id, name, kind, enabled, is_builtin, url_template, default_currency, limit_count,
                         card_selector, title_selector, price_selector, link_selector, desc_selector,
                         items_path, title_field, price_field, url_field, desc_field, notes)
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            st["id"],
                            st["name"],
                            st["kind"],
                            st["enabled"],
                            st["is_builtin"],
                            st["url_template"],
                            st["default_currency"],
                            st["limit_count"],
                            st.get("card_selector", ""),
                            st.get("title_selector", ""),
                            st.get("price_selector", ""),
                            st.get("link_selector", ""),
                            st.get("desc_selector", ""),
                            st.get("items_path", ""),
                            st.get("title_field", ""),
                            st.get("price_field", ""),
                            st.get("url_field", ""),
                            st.get("desc_field", ""),
                            st.get("notes", ""),
                        ),
                    )
                    restored += 1
            conn.commit()
        return restored, self.list_stores()

    # ---------- Wishlist ----------
    @staticmethod
    def _row_to_wishlist(row: sqlite3.Row) -> WishlistItem:
        keys = row.keys()
        return WishlistItem(
            id=row["id"],
            query=row["query"],
            account_id=row["account_id"],
            steam_app_id=row["steam_app_id"] if "steam_app_id" in keys else None,
            source=(row["source"] if "source" in keys and row["source"] else "manual"),
            target_price_rub=row["target_price_rub"],
            last_best_price_rub=row["last_best_price_rub"],
            prev_best_price_rub=row["prev_best_price_rub"],
            last_best_store=row["last_best_store"],
            last_best_seller=row["last_best_seller"] if "last_best_seller" in keys else "",
            last_best_delivery=row["last_best_delivery"] if "last_best_delivery" in keys else "",
            last_best_url=row["last_best_url"],
            last_best_region=row["last_best_region"],
            last_steam_price_rub=row["last_steam_price_rub"] if "last_steam_price_rub" in keys else None,
            last_steam_discount_pct=row["last_steam_discount_pct"] if "last_steam_discount_pct" in keys else None,
            last_checked_at=row["last_checked_at"],
            last_check_fallback=bool(row["last_check_fallback"]) if "last_check_fallback" in keys else False,
        )

    def _attach_owned_accounts_batch(self, conn: sqlite3.Connection, items: list[WishlistItem]) -> None:
        if not items:
            return
        app_ids = sorted({int(it.steam_app_id) for it in items if it.steam_app_id})
        norm_names = sorted({n for n in (normalize_game_title(it.query) for it in items) if n})

        by_app: dict[int, list[OwnedOnAccount]] = {}
        by_name: dict[str, list[OwnedOnAccount]] = {}

        if app_ids:
            ph = ",".join("?" for _ in app_ids)
            rows = conn.execute(
                f"""
                SELECT g.app_id, a.id, a.name, a.region
                FROM account_owned_games g
                JOIN steam_accounts a ON a.id = g.account_id
                WHERE g.app_id IN ({ph})
                ORDER BY a.is_default DESC, a.id ASC
                """,
                app_ids,
            ).fetchall()
            for r in rows:
                by_app.setdefault(int(r["app_id"]), []).append(
                    OwnedOnAccount(
                        account_id=int(r["id"]),
                        account_name=r["name"],
                        account_region=r["region"],
                        matched_by="app_id",
                    )
                )

        if norm_names:
            ph = ",".join("?" for _ in norm_names)
            rows = conn.execute(
                f"""
                SELECT g.name_norm, a.id, a.name, a.region
                FROM account_owned_games g
                JOIN steam_accounts a ON a.id = g.account_id
                WHERE g.name_norm IN ({ph})
                ORDER BY a.is_default DESC, a.id ASC
                """,
                norm_names,
            ).fetchall()
            for r in rows:
                by_name.setdefault(str(r["name_norm"]), []).append(
                    OwnedOnAccount(
                        account_id=int(r["id"]),
                        account_name=r["name"],
                        account_region=r["region"],
                        matched_by="title",
                    )
                )

        for it in items:
            merged: dict[int, OwnedOnAccount] = {}
            if it.steam_app_id and int(it.steam_app_id) in by_app:
                for oa in by_app[int(it.steam_app_id)]:
                    merged[oa.account_id] = oa
            qnorm = normalize_game_title(it.query)
            if qnorm and qnorm in by_name:
                for oa in by_name[qnorm]:
                    if oa.account_id not in merged:
                        merged[oa.account_id] = oa
            it.owned_on_accounts = list(merged.values())

    def list_wishlist(self) -> list[WishlistItem]:
        with self._lock, self._connect() as conn:
            rows = conn.execute("SELECT * FROM wishlist ORDER BY id DESC").fetchall()
            items = [self._row_to_wishlist(r) for r in rows]
            self._attach_owned_accounts_batch(conn, items)
            return items

    def get_wishlist_item(self, item_id: int) -> WishlistItem | None:
        with self._lock, self._connect() as conn:
            row = conn.execute("SELECT * FROM wishlist WHERE id = ?", (item_id,)).fetchone()
            if not row:
                return None
            items = [self._row_to_wishlist(row)]
            self._attach_owned_accounts_batch(conn, items)
            return items[0]

    def add_wishlist(self, item: WishlistItem) -> WishlistItem:
        q_norm = normalize_game_title(item.query)
        with self._lock, self._connect() as conn:
            existing = None
            if item.steam_app_id:
                existing = conn.execute(
                    "SELECT * FROM wishlist WHERE COALESCE(account_id, -1) = COALESCE(?, -1) AND steam_app_id = ?",
                    (item.account_id, int(item.steam_app_id)),
                ).fetchone()
            if not existing:
                candidates = conn.execute(
                    "SELECT * FROM wishlist WHERE COALESCE(account_id, -1) = COALESCE(?, -1)",
                    (item.account_id,),
                ).fetchall()
                for cand in candidates:
                    if cand["query"].strip().lower() == item.query.strip().lower() or (
                        q_norm and normalize_game_title(cand["query"]) == q_norm
                    ):
                        existing = cand
                        break
            if existing:
                conn.execute(
                    """
                    UPDATE wishlist SET account_id=?, target_price_rub=COALESCE(?, target_price_rub),
                    steam_app_id=COALESCE(?, steam_app_id),
                    last_best_price_rub=COALESCE(?, last_best_price_rub),
                    last_best_store=CASE WHEN ?!='' THEN ? ELSE last_best_store END,
                    last_best_seller=CASE WHEN ?!='' THEN ? ELSE last_best_seller END,
                    last_best_delivery=CASE WHEN ?!='' THEN ? ELSE last_best_delivery END,
                    last_best_url=CASE WHEN ?!='' THEN ? ELSE last_best_url END,
                    last_best_region=CASE WHEN ?!='' THEN ? ELSE last_best_region END,
                    last_steam_price_rub=COALESCE(?, last_steam_price_rub),
                    last_steam_discount_pct=COALESCE(?, last_steam_discount_pct),
                    last_checked_at=COALESCE(?, last_checked_at),
                    last_check_fallback=CASE WHEN ? IS NOT NULL THEN ? ELSE last_check_fallback END
                    WHERE id=?
                    """,
                    (
                        item.account_id,
                        item.target_price_rub,
                        item.steam_app_id,
                        item.last_best_price_rub,
                        item.last_best_store,
                        item.last_best_store,
                        item.last_best_seller,
                        item.last_best_seller,
                        item.last_best_delivery,
                        item.last_best_delivery,
                        item.last_best_url,
                        item.last_best_url,
                        item.last_best_region,
                        item.last_best_region,
                        item.last_steam_price_rub,
                        item.last_steam_discount_pct,
                        item.last_checked_at,
                        item.last_checked_at,
                        1 if item.last_check_fallback else 0,
                        existing["id"],
                    ),
                )
                conn.commit()
                row = conn.execute("SELECT * FROM wishlist WHERE id = ?", (existing["id"],)).fetchone()
                out = self._row_to_wishlist(row)
            else:
                cur = conn.execute(
                    """
                    INSERT INTO wishlist
                    (query, account_id, steam_app_id, source, target_price_rub, last_best_price_rub, prev_best_price_rub,
                     last_best_store, last_best_seller, last_best_delivery, last_best_url, last_best_region,
                     last_steam_price_rub, last_steam_discount_pct, last_checked_at, last_check_fallback)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (
                        item.query.strip(),
                        item.account_id,
                        item.steam_app_id,
                        item.source,
                        item.target_price_rub,
                        item.last_best_price_rub,
                        item.prev_best_price_rub,
                        item.last_best_store,
                        item.last_best_seller,
                        item.last_best_delivery,
                        item.last_best_url,
                        item.last_best_region,
                        item.last_steam_price_rub,
                        item.last_steam_discount_pct,
                        item.last_checked_at,
                        1 if item.last_check_fallback else 0,
                    ),
                )
                new_id = int(cur.lastrowid)
                conn.commit()
                row = conn.execute("SELECT * FROM wishlist WHERE id = ?", (new_id,)).fetchone()
                out = self._row_to_wishlist(row)
        out.owned_on_accounts = self.find_owned_accounts(out.steam_app_id, out.query)
        return out

    def upsert_wishlist_from_steam(self, account_id: int, entries: list[dict[str, Any]]) -> dict[str, int]:
        added = 0
        updated = 0
        duplicates_skipped = 0
        seen_app_ids: set[int] = set()
        with self._lock, self._connect() as conn:
            for e in entries:
                aid = int(e["app_id"])
                name = str(e["name"]).strip()
                if not name:
                    continue
                if aid in seen_app_ids:
                    duplicates_skipped += 1
                    continue
                seen_app_ids.add(aid)
                steam_price = e.get("steam_price_rub")
                steam_disc = e.get("steam_discount_pct")
                existing = conn.execute(
                    """
                    SELECT id FROM wishlist
                    WHERE account_id = ? AND (steam_app_id = ? OR LOWER(query) = LOWER(?))
                    """,
                    (account_id, aid, name),
                ).fetchone()
                if existing:
                    conn.execute(
                        """
                        UPDATE wishlist
                        SET steam_app_id = COALESCE(steam_app_id, ?),
                            last_steam_price_rub = COALESCE(?, last_steam_price_rub),
                            last_steam_discount_pct = ?,
                            last_checked_at = CASE WHEN source = 'steam_wishlist' THEN NULL ELSE last_checked_at END,
                            last_check_fallback = CASE WHEN source = 'steam_wishlist' THEN 0 ELSE last_check_fallback END
                        WHERE id = ?
                        """,
                        (aid, steam_price, steam_disc, existing["id"]),
                    )
                    updated += 1
                else:
                    conn.execute(
                        """
                        INSERT INTO wishlist
                        (query, account_id, steam_app_id, source, last_steam_price_rub, last_steam_discount_pct)
                        VALUES (?, ?, ?, 'steam_wishlist', ?, ?)
                        """,
                        (name, account_id, aid, steam_price, steam_disc),
                    )
                    added += 1
            conn.commit()
        return {
            "added": added,
            "updated": updated,
            "duplicates_skipped": duplicates_skipped,
            "total": len(seen_app_ids),
        }

    def clear_wishlist(self, account_id: int | None = None) -> int:
        with self._lock, self._connect() as conn:
            if account_id is not None:
                cur = conn.execute("DELETE FROM wishlist WHERE account_id = ?", (int(account_id),))
            else:
                cur = conn.execute("DELETE FROM wishlist")
            conn.commit()
            return int(cur.rowcount)

    def update_wishlist_price(
        self,
        item_id: int,
        best_price: float | None,
        store: str,
        url: str,
        region: str,
        steam_price_rub: float | None = None,
        steam_discount_pct: int | None = None,
        steam_app_id: int | None = None,
        seller: str = "",
        delivery: str = "",
        check_fallback: bool = False,
    ) -> None:
        now = datetime.now(timezone.utc).isoformat()
        with self._lock, self._connect() as conn:
            row = conn.execute("SELECT last_best_price_rub FROM wishlist WHERE id = ?", (item_id,)).fetchone()
            if not row:
                return
            prev = row["last_best_price_rub"]
            conn.execute(
                """
                UPDATE wishlist
                SET prev_best_price_rub=?, last_best_price_rub=?, last_best_store=?,
                    last_best_seller=?, last_best_delivery=?,
                    last_best_url=?, last_best_region=?,
                    last_steam_price_rub=COALESCE(?, last_steam_price_rub),
                    last_steam_discount_pct=CASE WHEN ? IS NOT NULL THEN ? ELSE last_steam_discount_pct END,
                    steam_app_id=COALESCE(?, steam_app_id),
                    last_checked_at=?,
                    last_check_fallback=?
                WHERE id=?
                """,
                (
                    prev,
                    best_price,
                    store,
                    seller,
                    delivery,
                    url,
                    region,
                    steam_price_rub,
                    steam_price_rub,
                    steam_discount_pct,
                    steam_app_id,
                    now,
                    1 if check_fallback else 0,
                    item_id,
                ),
            )
            conn.commit()

    # ---------- Steam Price History Cache ----------
    def get_steam_history_cache(self, app_id: int, country: str, max_age_sec: float = 43200.0) -> dict[str, Any] | None:
        now_ts = datetime.now(timezone.utc).timestamp()
        with self._lock, self._connect() as conn:
            row = conn.execute(
                "SELECT payload_json, updated_at FROM steam_price_history_cache WHERE app_id = ? AND country = ?",
                (int(app_id), str(country).upper()),
            ).fetchone()
            if not row:
                return None
            if (now_ts - float(row["updated_at"])) > max_age_sec:
                return None
            try:
                data = json.loads(row["payload_json"])
                return data if isinstance(data, dict) else None
            except Exception:
                return None

    def set_steam_history_cache(self, app_id: int, country: str, payload: dict[str, Any]) -> None:
        now_ts = datetime.now(timezone.utc).timestamp()
        with self._lock, self._connect() as conn:
            conn.execute(
                """
                INSERT OR REPLACE INTO steam_price_history_cache
                (app_id, country, payload_json, updated_at)
                VALUES (?, ?, ?, ?)
                """,
                (int(app_id), str(country).upper(), json.dumps(payload, ensure_ascii=False), now_ts),
            )
            conn.execute("DELETE FROM steam_price_history_cache WHERE updated_at < ?", (now_ts - 86400.0,))
            conn.commit()

    def delete_wishlist(self, item_id: int) -> bool:
        with self._lock, self._connect() as conn:
            cur = conn.execute("DELETE FROM wishlist WHERE id = ?", (item_id,))
            conn.commit()
            return bool(cur.rowcount)

    # ---------- Search History ----------
    def save_search_history(self, resp: SearchResponse) -> int:
        candidates = [x for x in (resp.best_standard, resp.best_expanded) if x and x.offer.price_rub is not None]
        best_acc = min(candidates, key=lambda x: float(x.offer.price_rub)) if candidates else None
        best_acc_price = best_acc.offer.price_rub if best_acc else None
        best_acc_store = best_acc.offer.source_name if best_acc else ""
        best_other_price = resp.best_other_region.offer.price_rub if resp.best_other_region else None
        best_other_region = resp.best_other_region.verdict.region_tag if resp.best_other_region else ""
        total = len(resp.account_offers) + len(resp.other_region_offers) + len(resp.rejected_offers)
        with self._lock, self._connect() as conn:
            cur = conn.execute(
                """
                INSERT INTO search_history
                (query, account_name, account_region, search_mode, matcher_mode,
                 best_account_price_rub, best_account_store, best_other_price_rub,
                 best_other_region, total_offers, response_json, created_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    resp.query,
                    resp.account.name,
                    resp.account.region,
                    resp.search_mode,
                    resp.effective_matcher,
                    best_acc_price,
                    best_acc_store,
                    best_other_price,
                    best_other_region,
                    total,
                    json.dumps(resp.model_dump(), ensure_ascii=False),
                    resp.created_at,
                ),
            )
            lim_row = conn.execute("SELECT value FROM settings WHERE key = 'history_limit'").fetchone()
            try:
                keep_limit = max(10, min(500, int(lim_row["value"]))) if lim_row else 50
            except (TypeError, ValueError):
                keep_limit = 50
            conn.execute(
                "DELETE FROM search_history WHERE id NOT IN (SELECT id FROM search_history ORDER BY id DESC LIMIT ?)",
                (keep_limit,),
            )
            conn.commit()
            return int(cur.lastrowid)

    def list_history(self, limit: int | None = None) -> list[SearchHistoryItem]:
        eff_limit = max(1, min(500, int(limit))) if limit is not None else self.get_raw_settings()["history_limit"]
        with self._lock, self._connect() as conn:
            rows = conn.execute(
                """
                SELECT id, query, account_name, account_region, search_mode, matcher_mode,
                       best_account_price_rub, best_account_store, best_other_price_rub,
                       best_other_region, total_offers, created_at
                FROM search_history ORDER BY id DESC LIMIT ?
                """,
                (eff_limit,),
            ).fetchall()
            return [SearchHistoryItem(**dict(r)) for r in rows]

    def get_history_detail(self, search_id: int) -> SearchResponse | None:
        with self._lock, self._connect() as conn:
            row = conn.execute(
                "SELECT response_json FROM search_history WHERE id = ?", (search_id,)
            ).fetchone()
            if not row:
                return None
            return SearchResponse.model_validate(json.loads(row["response_json"]))

    # ---------- Config Export / Import ----------
    def export_config(self, include_keys: bool = False) -> dict[str, Any]:
        raw = self.get_raw_settings()
        settings_out: dict[str, Any] = {
            "api_provider": raw["api_provider"],
            "api_base_url": raw["api_base_url"],
            "model": raw["model"],
            "fallback_models": raw["fallback_models"],
            "free_only": raw["free_only"],
            "edition_delta_pct": raw["edition_delta_pct"],
            "default_matcher_mode": raw["default_matcher_mode"],
            "default_search_mode": raw["default_search_mode"],
            "show_debug_info": raw["show_debug_info"],
            "show_price_scale": raw["show_price_scale"],
            "history_limit": raw["history_limit"],
            "wishlist_concurrency": raw["wishlist_concurrency"],
        }
        if include_keys:
            settings_out["api_key"] = raw["api_key"]
            settings_out["steam_api_key"] = raw["steam_api_key"]

        accounts_out = [
            {
                "name": a.name,
                "region": a.region,
                "currency": a.currency,
                "allow_gifts": a.allow_gifts,
                "allow_keys": a.allow_keys,
                "steam_profile_url": a.steam_profile_url,
                "notes": a.notes,
                "is_default": a.is_default,
            }
            for a in self.list_accounts()
        ]
        stores_out = [s.model_dump() for s in self.list_stores()]
        with self._lock, self._connect() as conn:
            prof_rows = conn.execute("SELECT * FROM llm_profiles ORDER BY id ASC").fetchall()
        profiles_out = []
        for r in prof_rows:
            try:
                fbs = json.loads(r["fallback_models"] or "[]")
            except Exception:
                fbs = []
            entry: dict[str, Any] = {
                "name": str(r["name"]),
                "api_provider": str(r["api_provider"]),
                "api_base_url": str(r["api_base_url"]),
                "model": str(r["model"]),
                "fallback_models": fbs if isinstance(fbs, list) else [],
                "free_only": bool(r["free_only"]),
            }
            if include_keys and str(r["api_key"] or "").strip():
                entry["api_key"] = str(r["api_key"]).strip()
            profiles_out.append(entry)
        return {
            "schema_version": 1,
            "app": "steam-deal-hunter",
            "exported_at": datetime.now(timezone.utc).isoformat(),
            "includes_keys": bool(include_keys),
            "settings": settings_out,
            "accounts": accounts_out,
            "stores": stores_out,
            "llm_profiles": profiles_out,
        }

    def import_config(self, payload: dict[str, Any], import_keys: bool = True) -> dict[str, Any]:
        if not isinstance(payload, dict):
            raise ValueError("Файл конфигурации должен быть JSON-объектом.")
        if not any(k in payload for k in ("settings", "accounts", "stores", "llm_profiles")):
            raise ValueError("В файле не найдены разделы settings, accounts, stores или llm_profiles.")

        # 1. Pre-validate EVERYTHING before opening a single atomic SQLite transaction
        upd_settings: AppSettingsUpdate | None = None
        keys_imported = False
        raw_settings = payload.get("settings")
        if raw_settings is not None:
            if not isinstance(raw_settings, dict):
                raise ValueError("Раздел settings должен быть объектом.")
            upd_kwargs: dict[str, Any] = {}
            for field in (
                "api_provider",
                "api_base_url",
                "model",
                "fallback_models",
                "free_only",
                "edition_delta_pct",
                "default_matcher_mode",
                "default_search_mode",
                "show_debug_info",
                "show_price_scale",
                "history_limit",
                "wishlist_concurrency",
            ):
                if field in raw_settings and raw_settings[field] is not None:
                    upd_kwargs[field] = raw_settings[field]
            if import_keys:
                if isinstance(raw_settings.get("api_key"), str) and raw_settings["api_key"].strip():
                    upd_kwargs["api_key"] = raw_settings["api_key"].strip()
                    keys_imported = True
                if isinstance(raw_settings.get("steam_api_key"), str) and raw_settings["steam_api_key"].strip():
                    upd_kwargs["steam_api_key"] = raw_settings["steam_api_key"].strip()
                    keys_imported = True
            if upd_kwargs:
                upd_settings = AppSettingsUpdate(**upd_kwargs)
                if upd_settings.api_base_url is not None and upd_settings.api_base_url.strip():
                    cand = upd_settings.api_base_url.strip().rstrip("/")
                    pb = urlparse(cand)
                    if pb.scheme.lower() not in ("http", "https") or not pb.hostname:
                        raise ValueError("Base URL должен начинаться с http:// или https:// и содержать имя хоста.")
                    if pb.fragment or pb.query or pb.username or pb.password:
                        raise ValueError("Base URL не должен содержать query-параметры, #-фрагмент или user:pass@.")
                    if (pb.hostname or "").lower() not in ("127.0.0.1", "localhost", "::1", "host.docker.internal"):
                        validate_public_http_url(cand, resolve_dns=False)

        validated_stores: list[StoreConfig] = []
        raw_stores = payload.get("stores")
        if raw_stores is not None:
            if not isinstance(raw_stores, list):
                raise ValueError("Раздел stores должен быть списком.")
            if len(raw_stores) > 50:
                raise ValueError("Слишком много площадок в файле конфигурации (макс. 50).")
            for st_raw in raw_stores:
                if not isinstance(st_raw, dict):
                    raise ValueError("Каждая площадка должна быть объектом.")
                st = StoreConfig.model_validate(st_raw)
                st_id = st.id.strip()
                if not st_id or not st.name.strip():
                    raise ValueError("Каждая площадка должна содержать непустые id и name.")
                st.id = st_id
                existing_st = self.get_store(st.id)
                builtin_kinds = {s["id"]: s["kind"] for s in SEED_STORES if s.get("is_builtin")}
                if (existing_st and existing_st.is_builtin) or (
                    st.id in builtin_kinds and st.kind == builtin_kinds[st.id]
                ):
                    st.is_builtin = True
                    st.kind = existing_st.kind if (existing_st and existing_st.is_builtin) else builtin_kinds[st.id]
                else:
                    if st.id in builtin_kinds:
                        raise ValueError(f"Идентификатор '{st.id}' зарезервирован встроенной площадкой.")
                    st.is_builtin = False
                    if st.kind not in ("custom_html", "custom_json"):
                        raise ValueError(f"Для пользовательской площадки '{st.id}' допустим только custom_html или custom_json.")
                    if not st.url_template.strip():
                        raise ValueError(f"Для площадки '{st.id}' отсутствует url_template.")
                    validate_public_http_url(st.url_template.replace("{query}", "Terraria"), resolve_dns=False)
                validated_stores.append(st)

        validated_accounts: list[SteamAccount] = []
        raw_accounts = payload.get("accounts")
        if raw_accounts is not None:
            if not isinstance(raw_accounts, list):
                raise ValueError("Раздел accounts должен быть списком.")
            if len(raw_accounts) > 30:
                raise ValueError("Слишком много аккаунтов в файле конфигурации (макс. 30).")
            for acc_raw in raw_accounts:
                if not isinstance(acc_raw, dict):
                    raise ValueError("Каждый аккаунт должен быть объектом.")
                acc = SteamAccount.model_validate({k: v for k, v in acc_raw.items() if k != "id"})
                if not acc.name.strip():
                    raise ValueError("Название аккаунта не может быть пустым.")
                validated_accounts.append(acc)

        validated_profiles: list[tuple[str, str, str, str, str, list[str], bool]] = []
        raw_profiles = payload.get("llm_profiles")
        if raw_profiles is not None:
            if not isinstance(raw_profiles, list):
                raise ValueError("Раздел llm_profiles должен быть списком.")
            if len(raw_profiles) > 30:
                raise ValueError("Слишком много профилей LLM в файле конфигурации (макс. 30).")
            for pr_raw in raw_profiles:
                if not isinstance(pr_raw, dict):
                    raise ValueError("Каждый профиль LLM должен быть объектом.")
                pr = LlmProfileCreate.model_validate(pr_raw)
                pname = pr.name.strip()[:64]
                if not pname:
                    raise ValueError("Название профиля LLM не может быть пустым.")
                pbase = self._validate_llm_base_url(pr.api_base_url or "https://openrouter.ai/api/v1")
                pprov = (pr.api_provider or "openrouter").strip() or "openrouter"
                pmodel = (pr.model or "").strip() or DEFAULT_MODEL
                pfbs = [str(m).strip() for m in (pr.fallback_models or []) if str(m).strip()]
                pfree = bool(pr.free_only) if pprov == "openrouter" else False
                pkey = (pr.api_key or "").strip() if (import_keys and isinstance(pr.api_key, str)) else ""
                if pkey:
                    keys_imported = True
                validated_profiles.append((pname, pprov, pbase, pkey, pmodel, pfbs, pfree))

        # 2. Apply everything atomically inside ONE SQLite transaction
        settings_updated = False
        accounts_imported = 0
        stores_imported = 0
        profiles_imported = 0

        with self._lock, self._connect() as conn:
            if upd_settings is not None:
                cur_base_row = conn.execute("SELECT value FROM settings WHERE key = 'api_base_url'").fetchone()
                cur_base = str(cur_base_row["value"]).strip() if cur_base_row else "https://openrouter.ai/api/v1"
                new_base: str | None = None
                if upd_settings.api_base_url is not None and upd_settings.api_base_url.strip():
                    new_base = upd_settings.api_base_url.strip().rstrip("/")
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_base_url', ?)", (new_base,))
                has_new_key = bool(upd_settings.api_key is not None and upd_settings.api_key.strip())
                origin_changed = new_base is not None and self._url_origin(new_base) != self._url_origin(cur_base)
                if upd_settings.clear_api_key or (origin_changed and not has_new_key):
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', '')")
                elif has_new_key:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', ?)", (upd_settings.api_key.strip(),))  # type: ignore[union-attr]
                if upd_settings.api_provider is not None and upd_settings.api_provider.strip():
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('api_provider', ?)", (upd_settings.api_provider.strip(),))
                if upd_settings.clear_steam_api_key:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', '')")
                elif upd_settings.steam_api_key is not None and upd_settings.steam_api_key.strip():
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', ?)", (upd_settings.steam_api_key.strip(),))
                if upd_settings.model is not None and upd_settings.model.strip():
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('model', ?)", (upd_settings.model.strip(),))
                if upd_settings.fallback_models is not None:
                    clean = [m.strip() for m in upd_settings.fallback_models if m.strip()]
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('fallback_models', ?)", (json.dumps(clean),))
                if upd_settings.free_only is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('free_only', ?)", ("1" if upd_settings.free_only else "0",))
                if upd_settings.edition_delta_pct is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('edition_delta_pct', ?)", (str(max(0, min(100, int(upd_settings.edition_delta_pct)))),))
                if upd_settings.default_matcher_mode is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('default_matcher_mode', ?)", (upd_settings.default_matcher_mode,))
                if upd_settings.default_search_mode is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('default_search_mode', ?)", (upd_settings.default_search_mode,))
                if upd_settings.show_debug_info is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('show_debug_info', ?)", ("1" if upd_settings.show_debug_info else "0",))
                if upd_settings.show_price_scale is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('show_price_scale', ?)", ("1" if upd_settings.show_price_scale else "0",))
                if upd_settings.history_limit is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('history_limit', ?)", (str(max(10, min(500, int(upd_settings.history_limit)))),))
                if upd_settings.wishlist_concurrency is not None:
                    conn.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('wishlist_concurrency', ?)", (str(max(1, min(8, int(upd_settings.wishlist_concurrency)))),))
                settings_updated = True

            for st in validated_stores:
                conn.execute(
                    """
                    INSERT OR REPLACE INTO stores
                    (id, name, kind, enabled, is_builtin, url_template, default_currency, limit_count,
                     card_selector, title_selector, price_selector, link_selector, desc_selector,
                     items_path, title_field, price_field, url_field, desc_field, notes)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (
                        st.id,
                        st.name.strip(),
                        st.kind,
                        1 if st.enabled else 0,
                        1 if st.is_builtin else 0,
                        st.url_template.strip(),
                        st.default_currency,
                        max(1, min(30, int(st.limit))),
                        st.card_selector.strip(),
                        st.title_selector.strip(),
                        st.price_selector.strip(),
                        st.link_selector.strip(),
                        st.desc_selector.strip(),
                        st.items_path.strip(),
                        st.title_field.strip(),
                        st.price_field.strip(),
                        st.url_field.strip(),
                        st.desc_field.strip(),
                        st.notes.strip(),
                    ),
                )
                stores_imported += 1

            if validated_accounts:
                existing_rows = conn.execute("SELECT id, name, steam_profile_url FROM steam_accounts").fetchall()
                existing_by_name = {str(r["name"]).strip().lower(): r for r in existing_rows}
                for acc in validated_accounts:
                    if acc.is_default:
                        conn.execute("UPDATE steam_accounts SET is_default = 0")
                    prev = existing_by_name.get(acc.name.strip().lower())
                    if prev is not None:
                        aid = int(prev["id"])
                        new_url = acc.steam_profile_url.strip()
                        if new_url != str(prev["steam_profile_url"] or "").strip():
                            conn.execute(
                                """
                                UPDATE steam_accounts
                                SET name=?, region=?, currency=?, allow_gifts=?, allow_keys=?,
                                    steam_profile_url=?, steam_id64='', library_synced_at=NULL, notes=?, is_default=?
                                WHERE id=?
                                """,
                                (acc.name.strip(), acc.region, acc.currency, 1 if acc.allow_gifts else 0, 1 if acc.allow_keys else 0, new_url, acc.notes.strip(), 1 if acc.is_default else 0, aid),
                            )
                            conn.execute("DELETE FROM account_owned_games WHERE account_id = ?", (aid,))
                        else:
                            conn.execute(
                                """
                                UPDATE steam_accounts
                                SET name=?, region=?, currency=?, allow_gifts=?, allow_keys=?,
                                    steam_profile_url=?, notes=?, is_default=?
                                WHERE id=?
                                """,
                                (acc.name.strip(), acc.region, acc.currency, 1 if acc.allow_gifts else 0, 1 if acc.allow_keys else 0, new_url, acc.notes.strip(), 1 if acc.is_default else 0, aid),
                            )
                    else:
                        cur = conn.execute(
                            """
                            INSERT INTO steam_accounts
                            (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default)
                            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                            """,
                            (acc.name.strip(), acc.region, acc.currency, 1 if acc.allow_gifts else 0, 1 if acc.allow_keys else 0, acc.steam_profile_url.strip(), acc.notes.strip(), 1 if acc.is_default else 0),
                        )
                        existing_by_name[acc.name.strip().lower()] = {"id": int(cur.lastrowid), "name": acc.name.strip(), "steam_profile_url": acc.steam_profile_url.strip()}
                    accounts_imported += 1

            if validated_profiles:
                now_iso = datetime.now(timezone.utc).isoformat()
                for pname, pprov, pbase, pkey, pmodel, pfbs, pfree in validated_profiles:
                    prev_p = conn.execute("SELECT id, api_key, api_base_url FROM llm_profiles WHERE LOWER(name) = LOWER(?)", (pname,)).fetchone()
                    if prev_p is not None:
                        keep_key = pkey if pkey else (
                            str(prev_p["api_key"] or "") if self._url_origin(str(prev_p["api_base_url"])) == self._url_origin(pbase) else ""
                        )
                        conn.execute(
                            """
                            UPDATE llm_profiles
                            SET name=?, api_provider=?, api_base_url=?, api_key=?, model=?, fallback_models=?, free_only=?
                            WHERE id=?
                            """,
                            (pname, pprov, pbase, keep_key, pmodel, json.dumps(pfbs), 1 if pfree else 0, int(prev_p["id"])),
                        )
                    else:
                        cnt = int(conn.execute("SELECT COUNT(*) FROM llm_profiles").fetchone()[0])
                        if cnt >= 30:
                            raise ValueError("Достигнут лимит профилей LLM (макс. 30).")
                        conn.execute(
                            """
                            INSERT INTO llm_profiles
                            (name, api_provider, api_base_url, api_key, model, fallback_models, free_only, created_at)
                            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                            """,
                            (pname, pprov, pbase, pkey, pmodel, json.dumps(pfbs), 1 if pfree else 0, now_iso),
                        )
                    profiles_imported += 1

            conn.commit()

        return {
            "ok": True,
            "settings_updated": settings_updated,
            "keys_imported": keys_imported,
            "accounts_imported": accounts_imported,
            "stores_imported": stores_imported,
            "profiles_imported": profiles_imported,
        }
