//! Application settings persistence with API-key origin isolation.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::{mask_api_key, url_origin, validate_llm_base_url, Database};
use crate::models::{AppSettingsPublic, AppSettingsUpdate, DEFAULT_MODEL};

/// Unmasked internal settings snapshot for backend service calls.
#[derive(Debug, Clone)]
pub struct RawSettings {
    pub api_key: String,
    pub api_provider: String,
    pub api_base_url: String,
    pub steam_api_key: String,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub free_only: bool,
    pub edition_delta_pct: i32,
    pub default_matcher_mode: String,
    pub default_search_mode: String,
    pub show_debug_info: bool,
    pub show_price_scale: bool,
    pub history_limit: i32,
    pub wishlist_concurrency: i32,
}

impl RawSettings {
    /// Convert to masked public DTO safe to expose to the browser.
    pub fn to_public(&self) -> AppSettingsPublic {
        AppSettingsPublic {
            has_api_key: !self.api_key.is_empty(),
            api_key_masked: mask_api_key(&self.api_key),
            api_provider: self.api_provider.clone(),
            api_base_url: self.api_base_url.clone(),
            has_steam_api_key: !self.steam_api_key.is_empty(),
            steam_api_key_masked: mask_api_key(&self.steam_api_key),
            model: self.model.clone(),
            fallback_models: self.fallback_models.clone(),
            free_only: self.free_only,
            edition_delta_pct: self.edition_delta_pct,
            default_matcher_mode: self.default_matcher_mode.clone(),
            default_search_mode: self.default_search_mode.clone(),
            show_debug_info: self.show_debug_info,
            show_price_scale: self.show_price_scale,
            history_limit: self.history_limit,
            wishlist_concurrency: self.wishlist_concurrency,
        }
    }
}

pub(crate) fn apply_settings_update_conn(
    conn: &Connection,
    upd: &AppSettingsUpdate,
) -> Result<(), String> {
    let cur_base: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'api_base_url'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string());

    let mut new_base: Option<String> = None;
    if let Some(ref b) = upd.api_base_url {
        if !b.trim().is_empty() {
            let validated = validate_llm_base_url(b)?;
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_base_url', ?1)",
                params![&validated],
            )
            .map_err(|e| e.to_string())?;
            new_base = Some(validated);
        }
    }

    let has_new_key = upd.api_key.as_deref().is_some_and(|k| !k.trim().is_empty());
    let origin_changed = new_base
        .as_deref()
        .is_some_and(|nb| url_origin(nb) != url_origin(&cur_base));

    if upd.clear_api_key || (origin_changed && !has_new_key) {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', '')",
            [],
        )
        .map_err(|e| e.to_string())?;
    } else if let Some(ref k) = upd.api_key {
        let trimmed = k.trim();
        if !trimmed.is_empty() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_key', ?1)",
                params![trimmed],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    if let Some(ref p) = upd.api_provider {
        if !p.trim().is_empty() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('api_provider', ?1)",
                params![p.trim()],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if upd.clear_steam_api_key {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', '')",
            [],
        )
        .map_err(|e| e.to_string())?;
    } else if let Some(ref sk) = upd.steam_api_key {
        let trimmed = sk.trim();
        if !trimmed.is_empty() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('steam_api_key', ?1)",
                params![trimmed],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if let Some(ref m) = upd.model {
        if !m.trim().is_empty() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('model', ?1)",
                params![m.trim()],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if let Some(ref fbs) = upd.fallback_models {
        let clean: Vec<String> = fbs
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let json = serde_json::to_string(&clean).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('fallback_models', ?1)",
            params![json],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(fo) = upd.free_only {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('free_only', ?1)",
            params![if fo { "1" } else { "0" }],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(dp) = upd.edition_delta_pct {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('edition_delta_pct', ?1)",
            params![dp.clamp(0, 100).to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(ref mm) = upd.default_matcher_mode {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('default_matcher_mode', ?1)",
            params![mm],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(ref sm) = upd.default_search_mode {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('default_search_mode', ?1)",
            params![sm],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(dbg) = upd.show_debug_info {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('show_debug_info', ?1)",
            params![if dbg { "1" } else { "0" }],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(ps) = upd.show_price_scale {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('show_price_scale', ?1)",
            params![if ps { "1" } else { "0" }],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(hl) = upd.history_limit {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('history_limit', ?1)",
            params![hl.clamp(10, 500).to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(wc) = upd.wishlist_concurrency {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('wishlist_concurrency', ?1)",
            params![wc.clamp(1, 8).to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

impl Database {
    /// Load unmasked internal settings.
    pub fn get_raw_settings(&self) -> RawSettings {
        let mut map: HashMap<String, String> = HashMap::new();
        if let Ok(conn) = self.lock_conn() {
            if let Ok(mut stmt) = conn.prepare("SELECT key, value FROM settings") {
                if let Ok(rows) =
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                {
                    for (k, v) in rows.flatten() {
                        map.insert(k, v);
                    }
                }
            }
        }
        let fallbacks: Vec<String> = map
            .get("fallback_models")
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let get = |k: &str| map.get(k).map(|s| s.trim()).unwrap_or("");
        let base = get("api_base_url");
        let model = get("model");
        let provider = get("api_provider");
        RawSettings {
            api_key: get("api_key").to_string(),
            api_provider: if provider.is_empty() {
                "openrouter".to_string()
            } else {
                provider.to_string()
            },
            api_base_url: if base.is_empty() {
                "https://openrouter.ai/api/v1".to_string()
            } else {
                base.trim_end_matches('/').to_string()
            },
            steam_api_key: get("steam_api_key").to_string(),
            model: if model.is_empty() {
                DEFAULT_MODEL.to_string()
            } else {
                model.to_string()
            },
            fallback_models: fallbacks,
            free_only: map.get("free_only").map(String::as_str).unwrap_or("1") == "1",
            edition_delta_pct: get("edition_delta_pct")
                .parse::<i32>()
                .unwrap_or(15)
                .clamp(0, 100),
            default_matcher_mode: {
                let m = get("default_matcher_mode");
                if m.is_empty() { "hybrid_all" } else { m }.to_string()
            },
            default_search_mode: {
                let m = get("default_search_mode");
                if m.is_empty() { "account_only" } else { m }.to_string()
            },
            show_debug_info: map
                .get("show_debug_info")
                .map(String::as_str)
                .unwrap_or("0")
                == "1",
            show_price_scale: map
                .get("show_price_scale")
                .map(String::as_str)
                .unwrap_or("1")
                == "1",
            history_limit: get("history_limit")
                .parse::<i32>()
                .unwrap_or(50)
                .clamp(10, 500),
            wishlist_concurrency: get("wishlist_concurrency")
                .parse::<i32>()
                .unwrap_or(3)
                .clamp(1, 8),
        }
    }

    /// Return masked public settings.
    pub fn get_public_settings(&self) -> AppSettingsPublic {
        self.get_raw_settings().to_public()
    }

    /// Validate and persist partial settings updates atomically.
    pub fn update_settings(&self, upd: &AppSettingsUpdate) -> Result<AppSettingsPublic, String> {
        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            apply_settings_update_conn(&tx, upd)?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        Ok(self.get_public_settings())
    }

    /// Return current browser-extension integration status and pairing token.
    pub fn get_extension_settings(&self) -> ExtensionSettings {
        let Ok(conn) = self.lock_conn() else {
            return ExtensionSettings {
                enabled: false,
                token: String::new(),
            };
        };
        let enabled = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'ext_enabled'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .as_deref()
            == Some("1");
        let token = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'ext_token'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default()
            .trim()
            .to_string();
        ExtensionSettings { enabled, token }
    }

    /// Enable/disable browser extension integration and/or rotate its 256-bit pairing token.
    pub fn update_extension_settings(
        &self,
        enabled: Option<bool>,
        regenerate_token: bool,
    ) -> Result<ExtensionSettings, String> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let cur_enabled = tx
            .query_row(
                "SELECT value FROM settings WHERE key = 'ext_enabled'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .as_deref()
            == Some("1");
        let cur_token = tx
            .query_row(
                "SELECT value FROM settings WHERE key = 'ext_token'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or_default()
            .trim()
            .to_string();

        let next_enabled = enabled.unwrap_or(cur_enabled);
        let next_token = if regenerate_token || (next_enabled && cur_token.is_empty()) {
            generate_ext_token()?
        } else {
            cur_token
        };

        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('ext_enabled', ?1)",
            params![if next_enabled { "1" } else { "0" }],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('ext_token', ?1)",
            params![&next_token],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;

        Ok(ExtensionSettings {
            enabled: next_enabled,
            token: next_token,
        })
    }
}

/// Browser extension integration settings (opt-in + 256-bit pairing token).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ExtensionSettings {
    pub enabled: bool,
    pub token: String,
}

/// Steam Desktop Client CEF/CDP integration settings.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct SteamClientSettings {
    pub enabled: bool,
    pub cdp_port: u16,
    pub auto_search_fast: bool,
}

/// Default dedicated loopback port for Steam CEF debugging (avoids crowded port 8080).
pub const DEFAULT_STEAM_CDP_PORT: u16 = 28765;

impl Default for SteamClientSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            cdp_port: DEFAULT_STEAM_CDP_PORT,
            auto_search_fast: false,
        }
    }
}

pub(crate) fn clamp_cdp_port(port: u16) -> u16 {
    if port < 1024 {
        DEFAULT_STEAM_CDP_PORT
    } else {
        port
    }
}

impl Database {
    /// Return current Steam Desktop Client CDP integration settings.
    pub fn get_steam_client_settings(&self) -> SteamClientSettings {
        let Ok(conn) = self.lock_conn() else {
            return SteamClientSettings::default();
        };
        let get_str = |key: &str| -> Option<String> {
            conn.query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        };
        let enabled = get_str("steam_client_enabled").as_deref() == Some("1");
        let cdp_port = get_str("steam_cdp_port")
            .and_then(|s| s.trim().parse::<u16>().ok())
            .map(clamp_cdp_port)
            .unwrap_or(DEFAULT_STEAM_CDP_PORT);
        let auto_search_fast = get_str("steam_auto_search_fast").as_deref() == Some("1");
        SteamClientSettings {
            enabled,
            cdp_port,
            auto_search_fast,
        }
    }

    /// Persist Steam Desktop Client CDP integration settings atomically.
    pub fn update_steam_client_settings(
        &self,
        enabled: Option<bool>,
        cdp_port: Option<u16>,
        auto_search_fast: Option<bool>,
    ) -> Result<SteamClientSettings, String> {
        let cur = self.get_steam_client_settings();
        let next = SteamClientSettings {
            enabled: enabled.unwrap_or(cur.enabled),
            cdp_port: cdp_port.map(clamp_cdp_port).unwrap_or(cur.cdp_port),
            auto_search_fast: auto_search_fast.unwrap_or(cur.auto_search_fast),
        };
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for (k, v) in [
            (
                "steam_client_enabled",
                if next.enabled {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            ),
            ("steam_cdp_port", next.cdp_port.to_string()),
            (
                "steam_auto_search_fast",
                if next.auto_search_fast {
                    "1".to_string()
                } else {
                    "0".to_string()
                },
            ),
        ] {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(next)
    }
}

/// Generate a cryptographically secure 256-bit hex pairing token using OS CSPRNG.
pub fn generate_ext_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("CSPRNG error: {e}"))?;
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}
