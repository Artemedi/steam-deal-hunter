//! Search history persistence and atomic JSON config export/import.

use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::db::settings::apply_settings_update_conn;
use crate::db::stores::upsert_store_conn;
use crate::db::{builtin_store_kind, url_origin, validate_llm_base_url, Database};
use crate::models::{
    AppSettingsUpdate, LlmProfileCreate, SearchHistoryItem, SearchResponse, SteamAccount,
    StoreConfig, DEFAULT_MODEL,
};
use crate::security::validate_public_http_url_syntax;

impl Database {
    /// Save a search response and trim history to the configured `history_limit`.
    pub fn save_search_history(&self, resp: &SearchResponse) -> i64 {
        let mut best_acc_price: Option<f64> = None;
        let mut best_acc_store = String::new();
        for cand in [resp.best_standard.as_ref(), resp.best_expanded.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(p) = cand.offer.price_rub {
                if best_acc_price.is_none_or(|cur| p < cur) {
                    best_acc_price = Some(p);
                    best_acc_store = cand.offer.source_name.clone();
                }
            }
        }
        let best_other_price = resp
            .best_other_region
            .as_ref()
            .and_then(|e| e.offer.price_rub);
        let best_other_region = resp
            .best_other_region
            .as_ref()
            .map(|e| e.verdict.region_tag.clone())
            .unwrap_or_default();
        let total = (resp.account_offers.len()
            + resp.other_region_offers.len()
            + resp.rejected_offers.len()) as i64;
        let Ok(json_str) = serde_json::to_string(resp) else {
            return 0;
        };
        let Ok(conn) = self.lock_conn() else {
            return 0;
        };
        let Ok(_) = conn.execute(
            "INSERT INTO search_history
             (query, account_name, account_region, search_mode, matcher_mode,
              best_account_price_rub, best_account_store, best_other_price_rub,
              best_other_region, total_offers, response_json, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                &resp.query,
                &resp.account.name,
                &resp.account.region,
                &resp.search_mode,
                &resp.effective_matcher,
                best_acc_price,
                &best_acc_store,
                best_other_price,
                &best_other_region,
                total,
                json_str,
                &resp.created_at,
            ],
        ) else {
            return 0;
        };
        let id = conn.last_insert_rowid();
        let keep: i64 = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'history_limit'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(50)
            .clamp(10, 500);
        let _ = conn.execute(
            "DELETE FROM search_history WHERE id NOT IN (SELECT id FROM search_history ORDER BY id DESC LIMIT ?1)",
            params![keep],
        );
        id
    }

    /// List compact search history entries newest-first.
    pub fn list_history(&self, limit: Option<i32>) -> Vec<SearchHistoryItem> {
        let eff = limit
            .unwrap_or_else(|| self.get_raw_settings().history_limit)
            .clamp(1, 500);
        let Ok(conn) = self.lock_conn() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, query, account_name, account_region, search_mode, matcher_mode,
                    best_account_price_rub, best_account_store, best_other_price_rub,
                    best_other_region, total_offers, created_at
             FROM search_history ORDER BY id DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![eff], |r| {
            Ok(SearchHistoryItem {
                id: r.get(0)?,
                query: r.get(1)?,
                account_name: r.get(2)?,
                account_region: r.get(3)?,
                search_mode: r.get(4)?,
                matcher_mode: r.get(5)?,
                best_account_price_rub: r.get(6)?,
                best_account_store: r.get(7)?,
                best_other_price_rub: r.get(8)?,
                best_other_region: r.get(9)?,
                total_offers: r.get(10)?,
                created_at: r.get(11)?,
            })
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Load a saved full `SearchResponse` from history.
    pub fn get_history_detail(&self, search_id: i64) -> Option<SearchResponse> {
        let conn = self.lock_conn().ok()?;
        let raw: String = conn
            .query_row(
                "SELECT response_json FROM search_history WHERE id = ?1",
                params![search_id],
                |r| r.get(0),
            )
            .optional()
            .ok()??;
        serde_json::from_str(&raw).ok()
    }

    /// Export settings, accounts, stores, and LLM profiles to JSON.
    pub fn export_config(&self, include_keys: bool) -> Value {
        let raw = self.get_raw_settings();
        let mut settings_out = json!({
            "api_provider": raw.api_provider,
            "api_base_url": raw.api_base_url,
            "model": raw.model,
            "fallback_models": raw.fallback_models,
            "free_only": raw.free_only,
            "edition_delta_pct": raw.edition_delta_pct,
            "default_matcher_mode": raw.default_matcher_mode,
            "default_search_mode": raw.default_search_mode,
            "show_debug_info": raw.show_debug_info,
            "show_price_scale": raw.show_price_scale,
            "history_limit": raw.history_limit,
            "wishlist_concurrency": raw.wishlist_concurrency,
        });
        if include_keys {
            settings_out["api_key"] = json!(raw.api_key);
            settings_out["steam_api_key"] = json!(raw.steam_api_key);
        }
        let accounts_out: Vec<Value> = self
            .list_accounts()
            .into_iter()
            .map(|a| {
                json!({
                    "name": a.name,
                    "region": a.region,
                    "currency": a.currency,
                    "allow_gifts": a.allow_gifts,
                    "allow_keys": a.allow_keys,
                    "steam_profile_url": a.steam_profile_url,
                    "notes": a.notes,
                    "is_default": a.is_default,
                    "is_friend": a.is_friend,
                    "profile_country": a.profile_country,
                })
            })
            .collect();
        let stores_out = self.list_stores();
        let mut profiles_out: Vec<Value> = Vec::new();
        if let Ok(conn) = self.lock_conn() {
            if let Ok(mut stmt) = conn.prepare("SELECT * FROM llm_profiles ORDER BY id ASC") {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>("name")?,
                        r.get::<_, String>("api_provider")?,
                        r.get::<_, String>("api_base_url")?,
                        r.get::<_, String>("api_key")?,
                        r.get::<_, String>("model")?,
                        r.get::<_, String>("fallback_models")?,
                        r.get::<_, i64>("free_only")?,
                    ))
                }) {
                    for (name, prov, base, key, model, fbs_raw, fo) in rows.flatten() {
                        let fbs: Vec<String> = serde_json::from_str(&fbs_raw).unwrap_or_default();
                        let mut entry = json!({
                            "name": name,
                            "api_provider": prov,
                            "api_base_url": base,
                            "model": model,
                            "fallback_models": fbs,
                            "free_only": fo != 0,
                        });
                        if include_keys && !key.trim().is_empty() {
                            entry["api_key"] = json!(key.trim());
                        }
                        profiles_out.push(entry);
                    }
                }
            }
        }
        json!({
            "schema_version": 1,
            "app": "steam-deal-hunter",
            "exported_at": Utc::now().to_rfc3339(),
            "includes_keys": include_keys,
            "settings": settings_out,
            "accounts": accounts_out,
            "stores": stores_out,
            "llm_profiles": profiles_out,
        })
    }

    /// Atomically validate and import a configuration JSON payload.
    pub fn import_config(&self, payload: &Value, import_keys: bool) -> Result<Value, String> {
        let Some(obj) = payload.as_object() else {
            return Err("Файл конфигурации должен быть JSON-объектом.".to_string());
        };
        if !["settings", "accounts", "stores", "llm_profiles"]
            .iter()
            .any(|k| obj.contains_key(*k))
        {
            return Err(
                "В файле не найдены разделы settings, accounts, stores или llm_profiles."
                    .to_string(),
            );
        }

        let mut keys_imported = false;
        let mut upd_settings: Option<AppSettingsUpdate> = None;
        if let Some(raw_st) = obj.get("settings") {
            if !raw_st.is_object() {
                return Err("Раздел settings должен быть объектом.".to_string());
            }
            let mut upd: AppSettingsUpdate = serde_json::from_value(raw_st.clone())
                .map_err(|e| format!("Ошибка settings: {e}"))?;
            if !import_keys {
                upd.api_key = None;
                upd.steam_api_key = None;
                upd.clear_api_key = false;
                upd.clear_steam_api_key = false;
            } else {
                if upd.api_key.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    keys_imported = true;
                }
                if upd
                    .steam_api_key
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    keys_imported = true;
                }
            }
            if let Some(ref b) = upd.api_base_url {
                if !b.trim().is_empty() {
                    validate_llm_base_url(b)?;
                }
            }
            upd_settings = Some(upd);
        }

        let mut validated_stores: Vec<StoreConfig> = Vec::new();
        if let Some(raw_stores) = obj.get("stores") {
            let Some(arr) = raw_stores.as_array() else {
                return Err("Раздел stores должен быть списком.".to_string());
            };
            if arr.len() > 50 {
                return Err("Слишком много площадок в файле конфигурации (макс. 50).".to_string());
            }
            for item in arr {
                let mut st: StoreConfig = serde_json::from_value(item.clone())
                    .map_err(|e| format!("Ошибка разбора площадки: {e}"))?;
                st.id = st.id.trim().to_string();
                if st.id.is_empty() || st.name.trim().is_empty() {
                    return Err("Каждая площадка должна содержать непустые id и name.".to_string());
                }
                if st.id.len() > 64
                    || !st
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err(format!(
                        "Недопустимый идентификатор площадки '{}' (допустимы латиница, цифры, '_' и '-').",
                        st.id
                    ));
                }
                let existing = self.get_store(&st.id);
                let seed_kind = builtin_store_kind(&st.id);
                if existing.as_ref().is_some_and(|e| e.is_builtin)
                    || seed_kind.is_some_and(|k| k == st.kind)
                {
                    st.is_builtin = true;
                    st.kind = existing
                        .filter(|e| e.is_builtin)
                        .map(|e| e.kind)
                        .unwrap_or_else(|| seed_kind.unwrap().to_string());
                } else {
                    if seed_kind.is_some() {
                        return Err(format!(
                            "Идентификатор '{}' зарезервирован встроенной площадкой.",
                            st.id
                        ));
                    }
                    st.is_builtin = false;
                    if !matches!(st.kind.as_str(), "custom_html" | "custom_json") {
                        return Err(format!(
                            "Для пользовательской площадки '{}' допустим только custom_html или custom_json.",
                            st.id
                        ));
                    }
                    if st.url_template.trim().is_empty() {
                        return Err(format!(
                            "Для площадки '{}' отсутствует url_template.",
                            st.id
                        ));
                    }
                    validate_public_http_url_syntax(
                        &st.url_template.replace("{query}", "Terraria"),
                    )
                    .map_err(|e| e.to_string())?;
                }
                validated_stores.push(st);
            }
        }

        let mut validated_accounts: Vec<SteamAccount> = Vec::new();
        if let Some(raw_accs) = obj.get("accounts") {
            let Some(arr) = raw_accs.as_array() else {
                return Err("Раздел accounts должен быть списком.".to_string());
            };
            if arr.len() > 30 {
                return Err("Слишком много аккаунтов в файле конфигурации (макс. 30).".to_string());
            }
            for item in arr {
                let mut acc: SteamAccount = serde_json::from_value(item.clone())
                    .map_err(|e| format!("Ошибка разбора аккаунта: {e}"))?;
                acc.id = None;
                if acc.name.trim().is_empty() {
                    return Err("Название аккаунта не может быть пустым.".to_string());
                }
                validated_accounts.push(acc);
            }
        }

        let mut validated_profiles: Vec<(String, String, String, String, String, String, i64)> =
            Vec::new();
        if let Some(raw_profs) = obj.get("llm_profiles") {
            let Some(arr) = raw_profs.as_array() else {
                return Err("Раздел llm_profiles должен быть списком.".to_string());
            };
            if arr.len() > 30 {
                return Err(
                    "Слишком много профилей LLM в файле конфигурации (макс. 30).".to_string(),
                );
            }
            for item in arr {
                let pr: LlmProfileCreate = serde_json::from_value(item.clone())
                    .map_err(|e| format!("Ошибка разбора профиля LLM: {e}"))?;
                let pname: String = pr.name.trim().chars().take(64).collect();
                if pname.is_empty() {
                    return Err("Название профиля LLM не может быть пустым.".to_string());
                }
                let pbase = validate_llm_base_url(if pr.api_base_url.trim().is_empty() {
                    "https://openrouter.ai/api/v1"
                } else {
                    &pr.api_base_url
                })?;
                let pprov = {
                    let s = pr.api_provider.trim();
                    if s.is_empty() { "openrouter" } else { s }.to_string()
                };
                let pmodel = {
                    let s = pr.model.trim();
                    if s.is_empty() { DEFAULT_MODEL } else { s }.to_string()
                };
                let pfbs: Vec<String> = pr
                    .fallback_models
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let pfree = i64::from(pprov == "openrouter" && pr.free_only);
                let pkey = if import_keys {
                    pr.api_key.unwrap_or_default().trim().to_string()
                } else {
                    String::new()
                };
                if !pkey.is_empty() {
                    keys_imported = true;
                }
                validated_profiles.push((
                    pname,
                    pprov,
                    pbase,
                    pkey,
                    pmodel,
                    serde_json::to_string(&pfbs).unwrap_or_else(|_| "[]".to_string()),
                    pfree,
                ));
            }
        }

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut settings_updated = false;
        if let Some(ref upd) = upd_settings {
            apply_settings_update_conn(&tx, upd)?;
            settings_updated = true;
        }
        for st in &validated_stores {
            upsert_store_conn(&tx, st)?;
        }
        for acc in &validated_accounts {
            let is_default = acc.is_default && !acc.is_friend;
            if is_default {
                let _ = tx.execute("UPDATE steam_accounts SET is_default = 0", []);
            }
            let prev: Option<(i64, String)> = tx
                .query_row(
                    "SELECT id, steam_profile_url FROM steam_accounts WHERE LOWER(name) = LOWER(?1)",
                    params![acc.name.trim()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some((aid, prev_url)) = prev {
                let new_url = acc.steam_profile_url.trim();
                if new_url != prev_url.trim() {
                    tx.execute(
                        "UPDATE steam_accounts SET name=?1, region=?2, currency=?3, allow_gifts=?4, allow_keys=?5,
                         steam_profile_url=?6, steam_id64='', profile_country=?7, library_synced_at=NULL, notes=?8, is_default=?9, is_friend=?10 WHERE id=?11",
                        params![acc.name.trim(), &acc.region, &acc.currency, i64::from(acc.allow_gifts), i64::from(acc.allow_keys), new_url, acc.profile_country.trim().to_ascii_uppercase(), acc.notes.trim(), i64::from(is_default), i64::from(acc.is_friend), aid],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute(
                        "DELETE FROM account_owned_games WHERE account_id = ?1",
                        params![aid],
                    )
                    .map_err(|e| e.to_string())?;
                } else {
                    tx.execute(
                        "UPDATE steam_accounts SET name=?1, region=?2, currency=?3, allow_gifts=?4, allow_keys=?5,
                         steam_profile_url=?6, profile_country=?7, notes=?8, is_default=?9, is_friend=?10 WHERE id=?11",
                        params![acc.name.trim(), &acc.region, &acc.currency, i64::from(acc.allow_gifts), i64::from(acc.allow_keys), new_url, acc.profile_country.trim().to_ascii_uppercase(), acc.notes.trim(), i64::from(is_default), i64::from(acc.is_friend), aid],
                    )
                    .map_err(|e| e.to_string())?;
                }
            } else {
                tx.execute(
                    "INSERT INTO steam_accounts (name, region, currency, allow_gifts, allow_keys, steam_profile_url, notes, is_default, is_friend, profile_country)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![acc.name.trim(), &acc.region, &acc.currency, i64::from(acc.allow_gifts), i64::from(acc.allow_keys), acc.steam_profile_url.trim(), acc.notes.trim(), i64::from(is_default), i64::from(acc.is_friend), acc.profile_country.trim().to_ascii_uppercase()],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        // Guarantee at least one personal default account remains after config import.
        let def_own_cnt: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM steam_accounts WHERE is_default = 1 AND is_friend = 0",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if def_own_cnt == 0 {
            if let Ok(first_own_id) = tx.query_row(
                "SELECT id FROM steam_accounts WHERE is_friend = 0 ORDER BY id ASC LIMIT 1",
                [],
                |r| r.get::<_, i64>(0),
            ) {
                tx.execute("UPDATE steam_accounts SET is_default = 0", [])
                    .map_err(|e| e.to_string())?;
                tx.execute(
                    "UPDATE steam_accounts SET is_default = 1 WHERE id = ?1",
                    params![first_own_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        let now_iso = Utc::now().to_rfc3339();
        for (pname, pprov, pbase, pkey, pmodel, pfbs, pfree) in &validated_profiles {
            let prev: Option<(i64, String, String)> = tx
                .query_row(
                    "SELECT id, api_key, api_base_url FROM llm_profiles WHERE LOWER(name) = LOWER(?1)",
                    params![pname],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some((pid, ex_key, ex_base)) = prev {
                let keep_key = if !pkey.is_empty() {
                    pkey.clone()
                } else if url_origin(&ex_base) == url_origin(pbase) {
                    ex_key
                } else {
                    String::new()
                };
                tx.execute(
                    "UPDATE llm_profiles SET name=?1, api_provider=?2, api_base_url=?3, api_key=?4, model=?5, fallback_models=?6, free_only=?7 WHERE id=?8",
                    params![pname, pprov, pbase, &keep_key, pmodel, pfbs, pfree, pid],
                )
                .map_err(|e| e.to_string())?;
            } else {
                let cnt: i64 = tx
                    .query_row("SELECT COUNT(*) FROM llm_profiles", [], |r| r.get(0))
                    .unwrap_or(0);
                if cnt >= 30 {
                    return Err("Достигнут лимит профилей LLM (макс. 30).".to_string());
                }
                tx.execute(
                    "INSERT INTO llm_profiles (name, api_provider, api_base_url, api_key, model, fallback_models, free_only, created_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![pname, pprov, pbase, pkey, pmodel, pfbs, pfree, &now_iso],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;

        Ok(json!({
            "ok": true,
            "settings_updated": settings_updated,
            "keys_imported": keys_imported,
            "accounts_imported": validated_accounts.len(),
            "stores_imported": validated_stores.len(),
            "profiles_imported": validated_profiles.len(),
        }))
    }
}
