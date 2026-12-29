//! Persistent SQLite WAL database layer compatible 1:1 with Python `deal_hunter.db`.

pub mod accounts;
pub mod history_and_io;
pub mod profiles;
pub mod settings;
pub mod stores;
pub mod templates;
pub mod wishlist;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use url::Url;

use crate::models::DEFAULT_MODEL;
use crate::security::validate_public_http_url_syntax;

/// Seeded default Steam accounts matching Python `SEED_ACCOUNTS`.
pub const SEED_ACCOUNTS: &[(&str, &str, &str, &str, i64)] = &[
    (
        "Основной (РФ)",
        "RU",
        "RUB",
        "Российский регион Steam. Принимает РФ, РФ+СНГ и Global без исключения РФ.",
        1,
    ),
    (
        "Твинк (Казахстан)",
        "KZ",
        "KZT",
        "Часто дешевле на играх издателей, ушедших из РФ (Helldivers 2, Cyberpunk и т.д.).",
        0,
    ),
    (
        "Аккаунт (Украина)",
        "UA",
        "UAH",
        "Украинский регион Steam для сравнения цен в гривнах.",
        0,
    ),
];

/// Canonical built-in store kind mapping used during config import validation.
pub fn builtin_store_kind(store_id: &str) -> Option<&'static str> {
    match store_id {
        "steam_official" => Some("builtin_steam"),
        "plati" => Some("builtin_plati"),
        "igrovoy_rt" => Some("builtin_igrovoy_rt"),
        "iwillplay" => Some("builtin_iwillplay"),
        "ggsel" => Some("builtin_ggsel"),
        "keysforgamers" => Some("builtin_keysforgamers"),
        _ => None,
    }
}

/// Mask an API key for UI display while keeping prefix/suffix hints.
///
/// ```
/// assert_eq!(steam_deal_hunter::db::mask_api_key(""), "");
/// assert_eq!(steam_deal_hunter::db::mask_api_key("short"), "*****");
/// assert_eq!(steam_deal_hunter::db::mask_api_key("sk-or-v1-1234567890abcd"), "sk-or-v...abcd");
/// ```
pub fn mask_api_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = k.chars().collect();
    if chars.len() <= 12 {
        return "*".repeat(chars.len());
    }
    let prefix: String = chars[..7].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}...{suffix}")
}

/// Normalize `(scheme, host, port)` tuple for API key origin-isolation checks.
pub fn url_origin(raw: &str) -> (String, String, Option<u16>) {
    let Ok(p) = Url::parse(raw.trim()) else {
        return (String::new(), String::new(), None);
    };
    (
        p.scheme().to_ascii_lowercase(),
        p.host_str().unwrap_or("").to_ascii_lowercase(),
        p.port(),
    )
}

/// Validate an LLM API base URL, permitting localhost/loopback endpoints.
pub fn validate_llm_base_url(raw_url: &str) -> Result<String, String> {
    let candidate = raw_url.trim().trim_end_matches('/');
    let parsed = Url::parse(candidate).map_err(|_| {
        "Base URL должен начинаться с http:// или https:// и содержать имя хоста.".to_string()
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(|h| h.is_empty())
    {
        return Err(
            "Base URL должен начинаться с http:// или https:// и содержать имя хоста.".to_string(),
        );
    }
    if parsed.fragment().is_some()
        || parsed.query().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(
            "Base URL не должен содержать query-параметры, #-фрагмент или user:pass@.".to_string(),
        );
    }
    let host_l = parsed
        .host_str()
        .unwrap_or("")
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if !matches!(
        host_l.as_str(),
        "127.0.0.1" | "localhost" | "::1" | "host.docker.internal"
    ) {
        validate_public_http_url_syntax(candidate).map_err(|e| e.to_string())?;
    }
    Ok(candidate.to_string())
}

/// Thread-safe persistent SQLite WAL database handle.
#[derive(Clone)]
pub struct Database {
    pub path: PathBuf,
    pub(crate) conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Open (or create) the SQLite WAL database at `db_path`, applying soft migrations and seeds.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, String> {
        let path = db_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create DB dir: {e}"))?;
        }
        let conn = Connection::open(&path).map_err(|e| format!("Failed to open SQLite DB: {e}"))?;
        conn.execute_batch(
            "PRAGMA busy_timeout = 15000;
             PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;",
        )
        .map_err(|e| format!("Failed to configure SQLite PRAGMAs: {e}"))?;

        let db = Self {
            path,
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.conn
            .lock()
            .map_err(|_| "SQLite mutex poisoned".to_string())
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.lock_conn()?;
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| format!("Failed to initialize schema: {e}"))?;

        ensure_col(
            &conn,
            "steam_accounts",
            "steam_id64",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_col(&conn, "steam_accounts", "library_synced_at", "TEXT")?;
        ensure_col(
            &conn,
            "steam_accounts",
            "is_friend",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_col(
            &conn,
            "steam_accounts",
            "profile_country",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_col(&conn, "wishlist", "steam_app_id", "INTEGER")?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_wishlist_acc_app ON wishlist(account_id, steam_app_id);",
        )
        .map_err(|e| format!("Failed to create wishlist app index: {e}"))?;
        ensure_col(
            &conn,
            "wishlist",
            "source",
            "TEXT NOT NULL DEFAULT 'manual'",
        )?;
        ensure_col(
            &conn,
            "wishlist",
            "last_best_seller",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_col(
            &conn,
            "wishlist",
            "last_best_delivery",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_col(&conn, "wishlist", "last_steam_price_rub", "REAL")?;
        ensure_col(&conn, "wishlist", "last_steam_discount_pct", "INTEGER")?;
        ensure_col(
            &conn,
            "wishlist",
            "last_check_fallback",
            "INTEGER NOT NULL DEFAULT 0",
        )?;

        let acc_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM steam_accounts", [], |r| r.get(0))
            .unwrap_or(0);
        if acc_cnt == 0 {
            for (name, region, currency, notes, is_def) in SEED_ACCOUNTS {
                let _ = conn.execute(
                    "INSERT INTO steam_accounts (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default)
                     VALUES (?1, ?2, ?3, 1, 1, '', ?4, ?5)",
                    rusqlite::params![name, region, currency, notes, is_def],
                );
            }
        }

        let store_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM stores", [], |r| r.get(0))
            .unwrap_or(0);
        if store_cnt == 0 {
            stores::seed_default_stores(&conn)?;
        }

        let tpl_seeded: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'store_templates_seeded'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_default();
        if tpl_seeded != "1" {
            let tpl_cnt: i64 = conn
                .query_row("SELECT COUNT(*) FROM store_templates", [], |r| r.get(0))
                .unwrap_or(0);
            if tpl_cnt == 0 {
                templates::seed_default_templates_conn(&conn)?;
            } else {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('store_templates_seeded', '1')",
                    [],
                );
            }
        }

        let defaults = [
            ("api_key", ""),
            ("api_provider", "openrouter"),
            ("api_base_url", "https://openrouter.ai/api/v1"),
            ("steam_api_key", ""),
            ("model", DEFAULT_MODEL),
            ("fallback_models", "[]"),
            ("free_only", "1"),
            ("edition_delta_pct", "15"),
            ("default_matcher_mode", "hybrid_all"),
            ("default_search_mode", "account_only"),
            ("show_debug_info", "0"),
            ("show_price_scale", "1"),
            ("history_limit", "50"),
            ("wishlist_concurrency", "3"),
        ];
        for (k, v) in defaults {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
                rusqlite::params![k, v],
            );
        }
        Ok(())
    }
}

fn ensure_col(conn: &Connection, table: &str, col: &str, ddl: &str) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    if !cols.iter().any(|c| c == col) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl}"), [])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

const SCHEMA_SQL: &str = "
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
    last_checked_at TEXT,
    last_check_fallback INTEGER NOT NULL DEFAULT 0
);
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
CREATE TABLE IF NOT EXISTS store_templates (
    id TEXT PRIMARY KEY,
    group_name TEXT NOT NULL DEFAULT 'Свои',
    label TEXT NOT NULL,
    config_json TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 100
);
";
