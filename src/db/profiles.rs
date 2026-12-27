//! Saved LLM profile CRUD with same-origin API-key inheritance.

use chrono::Utc;
use rusqlite::{params, OptionalExtension, Row};

use crate::db::{mask_api_key, url_origin, validate_llm_base_url, Database};
use crate::models::{AppSettingsPublic, LlmProfileCreate, LlmProfilePublic, DEFAULT_MODEL};

fn row_to_profile(row: &Row<'_>) -> rusqlite::Result<LlmProfilePublic> {
    let fbs_raw: String = row.get("fallback_models")?;
    let fbs: Vec<String> = serde_json::from_str::<Vec<String>>(&fbs_raw)
        .unwrap_or_default()
        .into_iter()
        .map(|s: String| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let raw_key: String = row.get("api_key")?;
    let raw_key = raw_key.trim().to_string();
    let model: String = row.get("model")?;
    Ok(LlmProfilePublic {
        id: row.get("id")?,
        name: row.get("name")?,
        api_provider: {
            let p: String = row.get("api_provider")?;
            if p.is_empty() {
                "openrouter".to_string()
            } else {
                p
            }
        },
        api_base_url: {
            let b: String = row.get("api_base_url")?;
            if b.is_empty() {
                "https://openrouter.ai/api/v1".to_string()
            } else {
                b
            }
        },
        has_api_key: !raw_key.is_empty(),
        api_key_masked: mask_api_key(&raw_key),
        model: if model.is_empty() {
            DEFAULT_MODEL.to_string()
        } else {
            model
        },
        fallback_models: fbs,
        free_only: row.get::<_, i64>("free_only")? != 0,
        created_at: row.get("created_at")?,
    })
}

impl Database {
    /// List all saved LLM profiles ordered by creation ID.
    pub fn list_llm_profiles(&self) -> Vec<LlmProfilePublic> {
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare("SELECT * FROM llm_profiles ORDER BY id ASC") else {
            return Vec::new();
        };
        stmt.query_map([], row_to_profile)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Create or update an LLM profile (case-insensitive name upsert, max 30 profiles).
    pub fn save_llm_profile(&self, prof: &LlmProfileCreate) -> Result<LlmProfilePublic, String> {
        let name: String = prof.name.trim().chars().take(64).collect();
        if name.is_empty() {
            return Err("Укажите название профиля LLM.".to_string());
        }
        let provider = {
            let p = prof.api_provider.trim();
            if p.is_empty() {
                "openrouter"
            } else {
                p
            }
        };
        let base_url = validate_llm_base_url(if prof.api_base_url.trim().is_empty() {
            "https://openrouter.ai/api/v1"
        } else {
            &prof.api_base_url
        })?;
        let model = {
            let m = prof.model.trim();
            if m.is_empty() {
                DEFAULT_MODEL
            } else {
                m
            }
        };
        let fallbacks: Vec<String> = prof
            .fallback_models
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let fb_json = serde_json::to_string(&fallbacks).unwrap_or_else(|_| "[]".to_string());
        let free_only = if provider == "openrouter" {
            prof.free_only
        } else {
            false
        };
        let explicit_key = prof.api_key.as_deref().unwrap_or("").trim().to_string();
        let now = Utc::now().to_rfc3339();

        let conn = self.lock_conn()?;
        let existing: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT id, api_key, api_base_url FROM llm_profiles WHERE LOWER(name) = LOWER(?1)",
                params![&name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let final_key = if !explicit_key.is_empty() {
            explicit_key
        } else {
            let mut inherited = String::new();
            if prof.use_current_key {
                let cur_base: String = conn
                    .query_row(
                        "SELECT value FROM settings WHERE key = 'api_base_url'",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .unwrap_or(None)
                    .unwrap_or_default();
                let cur_key: String = conn
                    .query_row(
                        "SELECT value FROM settings WHERE key = 'api_key'",
                        [],
                        |r| r.get(0),
                    )
                    .optional()
                    .unwrap_or(None)
                    .unwrap_or_default();
                if !cur_key.trim().is_empty() && url_origin(&cur_base) == url_origin(&base_url) {
                    inherited = cur_key.trim().to_string();
                }
            }
            if !inherited.is_empty() {
                inherited
            } else if let Some((_, ref ex_key, ref ex_base)) = existing {
                if url_origin(ex_base) == url_origin(&base_url) {
                    ex_key.trim().to_string()
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        };

        let pid = if let Some((id, _, _)) = existing {
            conn.execute(
                "UPDATE llm_profiles
                 SET name=?1, api_provider=?2, api_base_url=?3, api_key=?4, model=?5, fallback_models=?6, free_only=?7
                 WHERE id=?8",
                params![&name, provider, &base_url, &final_key, model, &fb_json, i64::from(free_only), id],
            )
            .map_err(|e| e.to_string())?;
            id
        } else {
            let cnt: i64 = conn
                .query_row("SELECT COUNT(*) FROM llm_profiles", [], |r| r.get(0))
                .unwrap_or(0);
            if cnt >= 30 {
                return Err("Достигнут лимит профилей LLM (макс. 30).".to_string());
            }
            conn.execute(
                "INSERT INTO llm_profiles (name, api_provider, api_base_url, api_key, model, fallback_models, free_only, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![&name, provider, &base_url, &final_key, model, &fb_json, i64::from(free_only), &now],
            )
            .map_err(|e| e.to_string())?;
            conn.last_insert_rowid()
        };

        conn.query_row(
            "SELECT * FROM llm_profiles WHERE id = ?1",
            params![pid],
            row_to_profile,
        )
        .map_err(|e| e.to_string())
    }

    /// Copy a saved LLM profile into active settings atomically.
    pub fn activate_llm_profile(&self, profile_id: i64) -> Option<AppSettingsPublic> {
        {
            let mut conn = self.lock_conn().ok()?;
            let tx = conn.transaction().ok()?;
            let row: (String, String, String, String, String, i64) = tx
                .query_row(
                    "SELECT api_provider, api_base_url, api_key, model, fallback_models, free_only FROM llm_profiles WHERE id = ?1",
                    params![profile_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()
                .ok()??;
            let pairs = [
                ("api_provider", row.0),
                ("api_base_url", row.1),
                ("api_key", row.2),
                ("model", row.3),
                ("fallback_models", row.4),
                ("free_only", if row.5 != 0 { "1" } else { "0" }.to_string()),
            ];
            for (k, v) in pairs {
                tx.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                    params![k, v],
                )
                .ok()?;
            }
            tx.commit().ok()?;
        }
        Some(self.get_public_settings())
    }

    /// Delete an LLM profile by ID.
    pub fn delete_llm_profile(&self, profile_id: i64) -> bool {
        let Ok(conn) = self.lock_conn() else {
            return false;
        };
        conn.execute(
            "DELETE FROM llm_profiles WHERE id = ?1",
            params![profile_id],
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }
}
