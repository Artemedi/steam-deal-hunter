//! Persistent SQLite store-template catalog with embedded JSON seed, validation, and import/export.

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Database;
use crate::models::SUPPORTED_CURRENCIES;
use crate::security::validate_public_http_url_syntax;

/// Single source of truth bundled into the Rust binary from `templates/store-templates.json`.
pub const EMBEDDED_STORE_TEMPLATES_JSON: &str =
    include_str!("../../templates/store-templates.json");

/// Public raw GitHub URL for one-click template catalog updates without rebuilding the binary.
pub const GITHUB_STORE_TEMPLATES_URL: &str =
    "https://raw.githubusercontent.com/Artemedi/steam-deal-hunter/main/templates/store-templates.json";

/// Schema identifier written to exported store-template packs.
pub const STORE_TEMPLATES_SCHEMA: &str = "sdh_store_templates_v1";

const MAX_IMPORT_TEMPLATES: usize = 200;

/// Portable custom-store configuration embedded inside a [`StoreTemplate`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoreTemplateConfig {
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url_template: String,
    #[serde(default = "default_currency")]
    pub default_currency: String,
    #[serde(default)]
    pub card_selector: String,
    #[serde(default)]
    pub title_selector: String,
    #[serde(default)]
    pub price_selector: String,
    #[serde(default)]
    pub link_selector: String,
    #[serde(default)]
    pub desc_selector: String,
    #[serde(default)]
    pub items_path: String,
    #[serde(default)]
    pub title_field: String,
    #[serde(default)]
    pub price_field: String,
    #[serde(default)]
    pub url_field: String,
    #[serde(default)]
    pub desc_field: String,
}

fn default_kind() -> String {
    "custom_html".to_string()
}

fn default_currency() -> String {
    "RUB".to_string()
}

/// One entry in the store-template dropdown catalog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreTemplate {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_group")]
    pub group: String,
    #[serde(default)]
    pub label: String,
    pub config: StoreTemplateConfig,
}

fn default_group() -> String {
    "Свои".to_string()
}

#[derive(Deserialize)]
struct TemplatePackFile {
    #[serde(default)]
    templates: Vec<StoreTemplate>,
}

fn slugify_id(raw: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch);
            last_us = false;
        } else if !last_us && !out.is_empty() {
            out.push('_');
            last_us = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '-').to_string();
    if trimmed.is_empty() {
        format!("tpl_{}", Utc::now().timestamp_millis() % 1_000_000)
    } else {
        trimmed
    }
}

/// Validate and normalize a store template before storing it in SQLite.
pub fn normalize_and_validate_template(raw: &StoreTemplate) -> Result<StoreTemplate, String> {
    let kind = raw.config.kind.trim();
    if !matches!(kind, "custom_html" | "custom_json") {
        return Err(format!(
            "Недопустимый тип шаблона '{kind}' (разрешены только custom_html и custom_json)."
        ));
    }
    let name = raw.config.name.trim().chars().take(60).collect::<String>();
    if name.is_empty() {
        return Err("Укажите название магазина в шаблоне.".to_string());
    }
    let url_tpl = raw.config.url_template.trim().to_string();
    if url_tpl.is_empty() {
        return Err(format!("Для шаблона '{name}' отсутствует url_template."));
    }
    let probe_url = url_tpl.replace("{query}", "Terraria");
    validate_public_http_url_syntax(&probe_url)
        .map_err(|e| format!("Некорректный url_template в шаблоне '{name}': {e}"))?;

    let curr_up = raw.config.default_currency.trim().to_ascii_uppercase();
    let default_currency = if SUPPORTED_CURRENCIES.contains(&curr_up.as_str()) {
        curr_up
    } else {
        "RUB".to_string()
    };

    let label = if raw.label.trim().is_empty() {
        let mode_lbl = if kind == "custom_json" {
            "JSON API"
        } else {
            "HTML"
        };
        format!("{name} ({default_currency}, {mode_lbl})")
    } else {
        raw.label.trim().chars().take(100).collect()
    };
    let group = if raw.group.trim().is_empty() {
        "Свои".to_string()
    } else {
        raw.group.trim().chars().take(60).collect()
    };
    let id = if raw.id.trim().is_empty() {
        slugify_id(&name)
    } else {
        slugify_id(&raw.id)
    };

    let trim_field = |s: &str| s.trim().chars().take(160).collect::<String>();
    Ok(StoreTemplate {
        id,
        group,
        label,
        config: StoreTemplateConfig {
            kind: kind.to_string(),
            name,
            url_template: url_tpl,
            default_currency,
            card_selector: trim_field(&raw.config.card_selector),
            title_selector: trim_field(&raw.config.title_selector),
            price_selector: trim_field(&raw.config.price_selector),
            link_selector: trim_field(&raw.config.link_selector),
            desc_selector: trim_field(&raw.config.desc_selector),
            items_path: trim_field(&raw.config.items_path),
            title_field: trim_field(&raw.config.title_field),
            price_field: trim_field(&raw.config.price_field),
            url_field: trim_field(&raw.config.url_field),
            desc_field: trim_field(&raw.config.desc_field),
        },
    })
}

/// Parse the embedded `templates/store-templates.json` default catalog.
pub fn parse_embedded_default_templates() -> Vec<StoreTemplate> {
    serde_json::from_str::<TemplatePackFile>(EMBEDDED_STORE_TEMPLATES_JSON)
        .map(|p| p.templates)
        .unwrap_or_default()
}

pub(crate) fn seed_default_templates_conn(conn: &Connection) -> Result<usize, String> {
    let defaults = parse_embedded_default_templates();
    let mut inserted = 0usize;
    for (idx, raw) in defaults.iter().enumerate() {
        let Ok(tpl) = normalize_and_validate_template(raw) else {
            continue;
        };
        let cfg_json = serde_json::to_string(&tpl.config).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO store_templates (id, group_name, label, config_json, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tpl.id, tpl.group, tpl.label, cfg_json, idx as i64],
        )
        .map_err(|e| e.to_string())?;
        inserted += 1;
    }
    let _ = conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('store_templates_seeded', '1')",
        [],
    );
    Ok(inserted)
}

impl Database {
    /// List all stored storefront templates ordered by `sort_order`, `group_name`, `label`.
    pub fn list_store_templates(&self) -> Vec<StoreTemplate> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, group_name, label, config_json
             FROM store_templates
             ORDER BY sort_order ASC, group_name ASC, label ASC",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            let id: String = r.get(0)?;
            let group: String = r.get(1)?;
            let label: String = r.get(2)?;
            let cfg_raw: String = r.get(3)?;
            let config: StoreTemplateConfig = serde_json::from_str(&cfg_raw).unwrap_or_default();
            Ok(StoreTemplate {
                id,
                group,
                label,
                config,
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Insert or update a single storefront template.
    pub fn upsert_store_template(&self, raw: &StoreTemplate) -> Result<StoreTemplate, String> {
        let tpl = normalize_and_validate_template(raw)?;
        let cfg_json = serde_json::to_string(&tpl.config).map_err(|e| e.to_string())?;
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let next_order: i64 = conn
            .query_row(
                "SELECT COALESCE(sort_order, (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM store_templates))
                 FROM store_templates WHERE id = ?1",
                params![tpl.id],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| {
                conn.query_row(
                    "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM store_templates",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(100)
            });
        conn.execute(
            "INSERT OR REPLACE INTO store_templates (id, group_name, label, config_json, sort_order)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tpl.id, tpl.group, tpl.label, cfg_json, next_order],
        )
        .map_err(|e| e.to_string())?;
        Ok(tpl)
    }

    /// Delete any storefront template by `id`.
    pub fn delete_store_template(&self, id: &str) -> Result<bool, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let affected = conn
            .execute("DELETE FROM store_templates WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        Ok(affected > 0)
    }

    /// Restore/re-seed built-in default templates without deleting user's custom templates.
    pub fn reset_default_store_templates(&self) -> Result<usize, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        seed_default_templates_conn(&conn)
    }

    /// Export all storefront templates in the portable `sdh_store_templates_v1` JSON format.
    pub fn export_store_templates(&self) -> Value {
        let templates = self.list_store_templates();
        json!({
            "schema": STORE_TEMPLATES_SCHEMA,
            "updated_at": Utc::now().format("%Y-%m-%d").to_string(),
            "templates": templates,
        })
    }

    /// Validate and atomically merge/upsert a JSON template pack into SQLite.
    pub fn import_store_templates_value(&self, payload: &Value) -> Result<usize, String> {
        let raw_list: Vec<StoreTemplate> = if let Some(arr) = payload.as_array() {
            serde_json::from_value(Value::Array(arr.clone()))
                .map_err(|e| format!("Ошибка разбора массива шаблонов: {e}"))?
        } else if let Some(arr) = payload.get("templates").and_then(Value::as_array) {
            serde_json::from_value(Value::Array(arr.clone()))
                .map_err(|e| format!("Ошибка разбора поля 'templates': {e}"))?
        } else {
            return Err("Ожидается JSON с массивом 'templates' или список шаблонов.".to_string());
        };

        if raw_list.is_empty() {
            return Err("Список шаблонов пуст.".to_string());
        }
        if raw_list.len() > MAX_IMPORT_TEMPLATES {
            return Err(format!(
                "Слишком много шаблонов в файле (максимум {MAX_IMPORT_TEMPLATES})."
            ));
        }

        let mut validated = Vec::with_capacity(raw_list.len());
        for item in &raw_list {
            validated.push(normalize_and_validate_template(item)?);
        }

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let base_order: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM store_templates",
                [],
                |r| r.get(0),
            )
            .unwrap_or(100);
        for (idx, tpl) in validated.iter().enumerate() {
            let cfg_json = serde_json::to_string(&tpl.config).map_err(|e| e.to_string())?;
            let order: i64 = tx
                .query_row(
                    "SELECT sort_order FROM store_templates WHERE id = ?1",
                    params![tpl.id],
                    |r| r.get(0),
                )
                .unwrap_or(base_order + idx as i64);
            tx.execute(
                "INSERT OR REPLACE INTO store_templates (id, group_name, label, config_json, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![tpl.id, tpl.group, tpl.label, cfg_json, order],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(validated.len())
    }
}
