//! Store connector CRUD and seeded built-in / Steampay definitions.

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::db::Database;
use crate::models::StoreConfig;

fn row_to_store(row: &Row<'_>) -> rusqlite::Result<StoreConfig> {
    Ok(StoreConfig {
        id: row.get("id")?,
        name: row.get("name")?,
        kind: row.get("kind")?,
        enabled: row.get::<_, i64>("enabled")? != 0,
        is_builtin: row.get::<_, i64>("is_builtin")? != 0,
        url_template: row.get("url_template")?,
        default_currency: row.get("default_currency")?,
        limit: row.get("limit_count")?,
        card_selector: row.get("card_selector")?,
        title_selector: row.get("title_selector")?,
        price_selector: row.get("price_selector")?,
        link_selector: row.get("link_selector")?,
        desc_selector: row.get("desc_selector")?,
        items_path: row.get("items_path")?,
        title_field: row.get("title_field")?,
        price_field: row.get("price_field")?,
        url_field: row.get("url_field")?,
        desc_field: row.get("desc_field")?,
        notes: row.get("notes")?,
    })
}

pub(crate) fn upsert_store_conn(conn: &Connection, st: &StoreConfig) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO stores
         (id, name, kind, enabled, is_builtin, url_template, default_currency, limit_count,
          card_selector, title_selector, price_selector, link_selector, desc_selector,
          items_path, title_field, price_field, url_field, desc_field, notes)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
        params![
            st.id.trim(),
            st.name.trim(),
            &st.kind,
            i64::from(st.enabled),
            i64::from(st.is_builtin),
            st.url_template.trim(),
            &st.default_currency,
            st.limit.clamp(1, 30),
            st.card_selector.trim(),
            st.title_selector.trim(),
            st.price_selector.trim(),
            st.link_selector.trim(),
            st.desc_selector.trim(),
            st.items_path.trim(),
            st.title_field.trim(),
            st.price_field.trim(),
            st.url_field.trim(),
            st.desc_field.trim(),
            st.notes.trim(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn seed_default_stores(conn: &Connection) -> Result<(), String> {
    let seeds = [
        StoreConfig {
            id: "steam_official".into(),
            name: "Steam Store (Официальный)".into(),
            kind: "builtin_steam".into(),
            enabled: true,
            is_builtin: true,
            url_template: "https://store.steampowered.com/api/storesearch/?term={query}&l=russian&cc={cc}".into(),
            default_currency: "RUB".into(),
            limit: 4,
            notes: "Проверяет официальные цены Steam по регионам RU, KZ, UA и US с пересчётом в ₽.".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "plati".into(),
            name: "Plati.Market".into(),
            kind: "builtin_plati".into(),
            enabled: true,
            is_builtin: true,
            url_template: "https://plati.io/api/search.ashx?query={query}".into(),
            default_currency: "RUB".into(),
            limit: 14,
            notes: "Официальный JSON API без браузера. Много шума (оффлайн-аккаунты, GOG/Xbox, СНГ без РФ), отлично фильтруется LLM.".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "steampay".into(),
            name: "Steampay".into(),
            kind: "custom_html".into(),
            enabled: true,
            is_builtin: false,
            url_template: "https://steampay.com/search?q={query}".into(),
            default_currency: "RUB".into(),
            limit: 8,
            card_selector: "a.catalog-item".into(),
            title_selector: ".catalog-item__name".into(),
            price_selector: ".catalog-item__price".into(),
            desc_selector: ".catalog-item__info".into(),
            notes: "Предустановленная кастомная HTML-площадка (пример готового CSS-парсера).".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "igrovoy_rt".into(),
            name: "Ростелеком Игры".into(),
            kind: "builtin_igrovoy_rt".into(),
            enabled: true,
            is_builtin: true,
            url_template: "https://igrovoy.rt.ru/search?search={query}".into(),
            default_currency: "RUB".into(),
            limit: 6,
            notes: "SSR HTML. Поиск шумный (до 88% мусора и krome-rf в slug), поэтому проходит через LLM.".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "iwillplay".into(),
            name: "iWillPlay (Агрегатор)".into(),
            kind: "builtin_iwillplay".into(),
            enabled: true,
            is_builtin: true,
            url_template: "https://iwillplay.ru/games?search={query}".into(),
            default_currency: "RUB".into(),
            limit: 6,
            notes: "Агрегатор Steam-цен и скидок. Помогает быстро увидеть ориентир рынка и издания.".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "ggsel".into(),
            name: "GGSel".into(),
            kind: "builtin_ggsel".into(),
            enabled: false,
            is_builtin: true,
            url_template: "https://ggsel.net/search/{query}".into(),
            default_currency: "RUB".into(),
            limit: 8,
            notes: "По умолчанию выключен: защищён Qrator anti-bot challenge (HTTP 401).".into(),
            ..Default::default()
        },
        StoreConfig {
            id: "keysforgamers".into(),
            name: "KeysForGamers".into(),
            kind: "builtin_keysforgamers".into(),
            enabled: false,
            is_builtin: true,
            url_template: "https://keysforgamers.com/ru/buy-game-keys?name={query}".into(),
            default_currency: "RUB".into(),
            limit: 8,
            notes: "По умолчанию выключен: защищён Cloudflare Turnstile после загрузки Vue SPA.".into(),
            ..Default::default()
        },
    ];
    for st in &seeds {
        upsert_store_conn(conn, st)?;
    }
    Ok(())
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "custom_html".to_string(),
            enabled: true,
            is_builtin: false,
            url_template: String::new(),
            default_currency: "RUB".to_string(),
            limit: 12,
            card_selector: String::new(),
            title_selector: String::new(),
            price_selector: String::new(),
            link_selector: String::new(),
            desc_selector: String::new(),
            items_path: String::new(),
            title_field: String::new(),
            price_field: String::new(),
            url_field: String::new(),
            desc_field: String::new(),
            notes: String::new(),
        }
    }
}

impl Database {
    /// List all configured stores (built-in first).
    pub fn list_stores(&self) -> Vec<StoreConfig> {
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare("SELECT * FROM stores ORDER BY is_builtin DESC, rowid ASC")
        else {
            return Vec::new();
        };
        stmt.query_map([], row_to_store)
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Look up a store by ID.
    pub fn get_store(&self, store_id: &str) -> Option<StoreConfig> {
        let conn = self.lock_conn().ok()?;
        conn.query_row(
            "SELECT * FROM stores WHERE id = ?1",
            params![store_id],
            row_to_store,
        )
        .optional()
        .ok()?
    }

    /// Insert or replace a store configuration.
    pub fn upsert_store(&self, st: &StoreConfig) -> Result<StoreConfig, String> {
        let conn = self.lock_conn()?;
        upsert_store_conn(&conn, st)?;
        conn.query_row(
            "SELECT * FROM stores WHERE id = ?1",
            params![st.id.trim()],
            row_to_store,
        )
        .map_err(|e| e.to_string())
    }

    /// Delete a custom store (refuses deleting built-in stores).
    pub fn delete_store(&self, store_id: &str) -> bool {
        let Ok(conn) = self.lock_conn() else {
            return false;
        };
        let is_builtin: Option<i64> = conn
            .query_row(
                "SELECT is_builtin FROM stores WHERE id = ?1",
                params![store_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if is_builtin != Some(0) {
            return false;
        }
        conn.execute("DELETE FROM stores WHERE id = ?1", params![store_id])
            .map(|n| n > 0)
            .unwrap_or(false)
    }
}
