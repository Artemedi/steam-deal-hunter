//! Axum REST router exposing all Steam Deal Hunter v0.4.2 API endpoints.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api_ext::{
    ext_add_wishlist, ext_lookup, ext_ping, ext_search, get_extension_settings,
    update_extension_settings,
};
use crate::api_stores_wishlist::{
    add_wishlist, analyze_store, check_wishlist_batch, check_wishlist_item, clear_wishlist,
    create_store, delete_store, delete_store_template, delete_wishlist, export_store_templates,
    get_history_detail, import_store_templates, list_history, list_store_templates, list_stores,
    list_wishlist, reset_store_templates, restore_builtin_stores, run_search, save_store_template,
    sync_store_templates_github, test_store, update_store,
};
use crate::db::{url_origin, validate_llm_base_url, Database};
use crate::fx::FxConverter;
use crate::matchers::llm::OpenRouterClient;
use crate::models::{AppSettingsUpdate, LlmProfileCreate, SteamAccount};
use crate::security::{localhost_security_guard, SecurityConfig};
use crate::service::DealHunterService;
use crate::static_assets::{serve_asset, serve_index};
use crate::steam_client::{
    get_steam_client_settings, restart_steam_client_api, update_steam_client_settings_api,
    SteamClientBridge,
};
use crate::updater::UpdateChecker;

/// Application version `v0.6.0`.
pub const APP_VERSION: &str = "0.6.0";

#[derive(Clone)]
pub struct AppState {
    pub service: DealHunterService,
    pub updater: UpdateChecker,
    pub steam_bridge: SteamClientBridge,
}

pub(crate) fn err_resp(status: StatusCode, detail: impl Into<String>) -> Response {
    (status, Json(json!({ "detail": detail.into() }))).into_response()
}

/// Transliterate Cyrillic store names into safe ASCII slug identifiers.
///
/// ```
/// assert_eq!(steam_deal_hunter::api::slugify_store_id("Мой Магазин!"), "moy_magazin");
/// ```
pub fn slugify_store_id(raw: &str) -> String {
    let mut translit = String::with_capacity(raw.len() * 2);
    for c in raw.trim().to_lowercase().chars() {
        let rep = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'ё' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ъ' | 'ь' => "",
            'ы' => "y",
            'э' => "e",
            'ю' => "yu",
            'я' => "ya",
            other if other.is_ascii_alphanumeric() || other == '_' => {
                translit.push(other);
                continue;
            }
            _ => "_",
        };
        translit.push_str(rep);
    }
    let mut collapsed = String::with_capacity(translit.len());
    let mut prev_us = false;
    for ch in translit.chars() {
        if ch == '_' {
            if !prev_us {
                collapsed.push('_');
            }
            prev_us = true;
        } else {
            collapsed.push(ch);
            prev_us = false;
        }
    }
    let trimmed = collapsed.trim_matches('_');
    let out: String = trimmed.chars().take(40).collect();
    if out.is_empty() {
        "custom_store".into()
    } else {
        out
    }
}

/// Build the full Axum router with security middleware and embedded Svelte 5 static assets.
pub fn build_router(db: Database, allowed_hosts: impl IntoIterator<Item = String>) -> Router {
    build_router_with_updater(db, allowed_hosts, UpdateChecker::new(APP_VERSION))
}

/// Build the full Axum router using a caller-managed [`UpdateChecker`].
pub fn build_router_with_updater(
    db: Database,
    allowed_hosts: impl IntoIterator<Item = String>,
    updater: UpdateChecker,
) -> Router {
    let bridge = SteamClientBridge::new(db.clone());
    build_router_with_bridge(db, allowed_hosts, updater, bridge, false)
}

/// Build the full Axum router with both [`UpdateChecker`] and [`SteamClientBridge`].
pub fn build_router_with_bridge(
    db: Database,
    allowed_hosts: impl IntoIterator<Item = String>,
    updater: UpdateChecker,
    steam_bridge: SteamClientBridge,
    spawn_steam_loop: bool,
) -> Router {
    let sec_cfg = SecurityConfig::new(allowed_hosts);
    let service = DealHunterService::new(db, OpenRouterClient::default(), FxConverter::new());
    if spawn_steam_loop {
        steam_bridge.spawn_background_loop(service.clone());
    }
    let state = AppState {
        service,
        updater,
        steam_bridge,
    };

    Router::new()
        .route("/", get(serve_index))
        .route("/static/*path", get(serve_asset))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/update-status", get(get_update_status))
        .route("/api/settings", get(get_settings).put(update_settings))
        .route(
            "/api/settings/extension",
            get(get_extension_settings).post(update_extension_settings),
        )
        .route(
            "/api/settings/steam-client",
            get(get_steam_client_settings).post(update_steam_client_settings_api),
        )
        .route(
            "/api/settings/steam-client/restart-steam",
            post(restart_steam_client_api),
        )
        .route("/api/ext/ping", get(ext_ping))
        .route("/api/ext/lookup", get(ext_lookup))
        .route("/api/ext/search", post(ext_search))
        .route("/api/ext/wishlist", post(ext_add_wishlist))
        .route("/api/settings/export", get(export_settings))
        .route("/api/settings/import", post(import_settings))
        .route(
            "/api/llm/profiles",
            get(list_llm_profiles).post(save_llm_profile),
        )
        .route(
            "/api/llm/profiles/:profile_id/activate",
            post(activate_llm_profile),
        )
        .route("/api/llm/profiles/:profile_id", delete(delete_llm_profile))
        .route("/api/openrouter/models", get(list_openrouter_models))
        .route("/api/llm/models", post(list_llm_models_post))
        .route("/api/openrouter/test", post(test_openrouter))
        .route("/api/accounts", get(list_accounts).post(create_account))
        .route(
            "/api/accounts/probe-profiles",
            post(probe_accounts_profiles),
        )
        .route(
            "/api/accounts/:account_id",
            put(update_account).delete(delete_account),
        )
        .route(
            "/api/accounts/:account_id/sync-library",
            post(sync_account_library),
        )
        .route(
            "/api/accounts/:account_id/import-wishlist",
            post(import_account_wishlist),
        )
        .route("/api/stores", get(list_stores).post(create_store))
        .route("/api/stores/test", post(test_store))
        .route("/api/stores/analyze", post(analyze_store))
        .route("/api/stores/restore-builtins", post(restore_builtin_stores))
        .route(
            "/api/stores/:store_id",
            put(update_store).delete(delete_store),
        )
        .route(
            "/api/store-templates",
            get(list_store_templates).post(save_store_template),
        )
        .route("/api/store-templates/export", get(export_store_templates))
        .route("/api/store-templates/import", post(import_store_templates))
        .route("/api/store-templates/reset", post(reset_store_templates))
        .route(
            "/api/store-templates/sync-github",
            post(sync_store_templates_github),
        )
        .route(
            "/api/store-templates/:template_id",
            delete(delete_store_template),
        )
        .route("/api/search", post(run_search))
        .route("/api/history", get(list_history))
        .route("/api/history/:search_id", get(get_history_detail))
        .route(
            "/api/wishlist",
            get(list_wishlist).post(add_wishlist).delete(clear_wishlist),
        )
        .route("/api/wishlist/:item_id", delete(delete_wishlist))
        .route("/api/wishlist/check-batch", post(check_wishlist_batch))
        .route("/api/wishlist/:item_id/check", post(check_wishlist_item))
        .layer(middleware::from_fn_with_state(
            sec_cfg,
            localhost_security_guard,
        ))
        .with_state(state)
}

async fn bootstrap(State(st): State<AppState>) -> Json<Value> {
    let (rates, fx_source) = st.service.fx.get_rates().await;
    let update_status = st.updater.status().await;
    let db = &st.service.db;
    Json(json!({
        "version": APP_VERSION,
        "update_status": update_status,
        "settings": db.get_public_settings(),
        "accounts": db.list_accounts(),
        "stores": db.list_stores(),
        "wishlist": db.list_wishlist(),
        "history": db.list_history(None),
        "llm_profiles": db.list_llm_profiles(),
        "fx_rates": rates,
        "fx_source": fx_source,
    }))
}

async fn get_update_status(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.updater.status().await))
}

async fn get_settings(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.service.db.get_public_settings()))
}

async fn update_settings(
    State(st): State<AppState>,
    Json(upd): Json<AppSettingsUpdate>,
) -> Response {
    match st.service.db.update_settings(&upd) {
        Ok(pub_s) => Json(pub_s).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct ExportQuery {
    #[serde(default)]
    include_keys: bool,
}

async fn export_settings(State(st): State<AppState>, Query(q): Query<ExportQuery>) -> Response {
    let data = st.service.db.export_config(q.include_keys);
    let fname = if q.include_keys {
        "steam-deal-hunter-config-with-keys.json"
    } else {
        "steam-deal-hunter-config.json"
    };
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{fname}\""),
            ),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        Json(data),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ImportReq {
    config: Value,
    #[serde(default = "default_true_b")]
    import_keys: bool,
}
fn default_true_b() -> bool {
    true
}

async fn import_settings(State(st): State<AppState>, Json(req): Json<ImportReq>) -> Response {
    let db = &st.service.db;
    let mut summary = match db.import_config(&req.config, req.import_keys) {
        Ok(s) => s,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("settings".into(), json!(db.get_public_settings()));
        obj.insert("accounts".into(), json!(db.list_accounts()));
        obj.insert("stores".into(), json!(db.list_stores()));
        obj.insert("llm_profiles".into(), json!(db.list_llm_profiles()));
    }
    Json(summary).into_response()
}

async fn list_llm_profiles(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.service.db.list_llm_profiles()))
}

async fn save_llm_profile(
    State(st): State<AppState>,
    Json(prof): Json<LlmProfileCreate>,
) -> Response {
    match st.service.db.save_llm_profile(&prof) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn activate_llm_profile(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    match st.service.db.activate_llm_profile(id) {
        Some(updated) => Json(updated).into_response(),
        None => err_resp(StatusCode::NOT_FOUND, "Профиль LLM не найден."),
    }
}

async fn delete_llm_profile(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    if st.service.db.delete_llm_profile(id) {
        Json(json!({"ok": true})).into_response()
    } else {
        err_resp(StatusCode::NOT_FOUND, "Профиль LLM не найден.")
    }
}

#[derive(Deserialize)]
struct FreeOnlyQuery {
    #[serde(default = "default_true_b")]
    free_only: bool,
}

async fn list_openrouter_models(
    State(st): State<AppState>,
    Query(q): Query<FreeOnlyQuery>,
) -> Response {
    let raw = st.service.db.get_raw_settings();
    match st
        .service
        .openrouter
        .list_models(q.free_only, &raw.api_base_url, &raw.api_key)
        .await
    {
        Ok(models) => {
            Json(json!({"models": models, "count": models.len(), "base_url": raw.api_base_url}))
                .into_response()
        }
        Err(e) => err_resp(
            StatusCode::BAD_GATEWAY,
            format!("Не удалось загрузить модели ({}): {e}", raw.api_base_url),
        ),
    }
}

#[derive(Deserialize)]
struct LlmModelsReq {
    api_key: Option<String>,
    api_base_url: Option<String>,
    free_only: Option<bool>,
}

async fn list_llm_models_post(
    State(st): State<AppState>,
    Json(req): Json<LlmModelsReq>,
) -> Response {
    let raw = st.service.db.get_raw_settings();
    let eff_base_raw = req
        .api_base_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&raw.api_base_url);
    let eff_base = match validate_llm_base_url(eff_base_raw) {
        Ok(b) => b,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };
    let eff_key = if let Some(k) = req.api_key.as_deref().filter(|s| !s.trim().is_empty()) {
        k.trim()
    } else if url_origin(&eff_base) == url_origin(&raw.api_base_url) {
        &raw.api_key
    } else {
        ""
    };
    let eff_free = req.free_only.unwrap_or(raw.free_only);
    match st
        .service
        .openrouter
        .list_models(eff_free, &eff_base, eff_key)
        .await
    {
        Ok(models) => Json(json!({"models": models, "count": models.len(), "base_url": eff_base}))
            .into_response(),
        Err(e) => err_resp(
            StatusCode::BAD_GATEWAY,
            format!("Не удалось загрузить модели ({eff_base}): {e}"),
        ),
    }
}

#[derive(Deserialize)]
struct OpenRouterTestReq {
    api_key: Option<String>,
    api_base_url: Option<String>,
    model: Option<String>,
    free_only: Option<bool>,
}

async fn test_openrouter(
    State(st): State<AppState>,
    Json(req): Json<OpenRouterTestReq>,
) -> Json<Value> {
    let raw = st.service.db.get_raw_settings();
    let base_raw = req
        .api_base_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&raw.api_base_url);
    let base_url = match validate_llm_base_url(base_raw) {
        Ok(b) => b,
        Err(e) => return Json(json!({"ok": false, "error": e})),
    };
    let api_key = if let Some(k) = req.api_key.as_deref().filter(|s| !s.trim().is_empty()) {
        k.trim()
    } else if url_origin(&base_url) == url_origin(&raw.api_base_url) {
        &raw.api_key
    } else {
        ""
    };
    let model = req
        .model
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&raw.model);
    let free_only = req.free_only.unwrap_or(raw.free_only);
    Json(
        st.service
            .openrouter
            .test_connection(api_key, model, free_only, &base_url)
            .await,
    )
}

async fn list_accounts(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.service.db.list_accounts()))
}

async fn create_account(State(st): State<AppState>, Json(acc): Json<SteamAccount>) -> Response {
    if acc.name.trim().is_empty() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Название аккаунта не может быть пустым.",
        );
    }
    match st.service.db.create_account(&acc) {
        Ok(created) => Json(created).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn update_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(acc): Json<SteamAccount>,
) -> Response {
    if acc.name.trim().is_empty() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Название аккаунта не может быть пустым.",
        );
    }
    match st.service.db.update_account(id, &acc) {
        Some(updated) => Json(updated).into_response(),
        None => err_resp(StatusCode::NOT_FOUND, "Аккаунт не найден."),
    }
}

async fn delete_account(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    match st.service.db.delete_account(id) {
        Ok(true) => Json(json!({"ok": true})).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Аккаунт не найден."),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn sync_account_library(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    match st.service.sync_account_library(id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn import_account_wishlist(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    match st.service.import_steam_wishlist(id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn probe_accounts_profiles(State(st): State<AppState>) -> Response {
    match st.service.probe_accounts_profiles().await {
        Ok(v) => Json(v).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

/// Build an allowed-hosts vector from a bind host address.
pub fn allowed_hosts_for_bind(host: &str) -> HashSet<String> {
    let mut s = HashSet::new();
    let trimmed = host.trim();
    if matches!(trimmed, "0.0.0.0" | "::" | "[::]") {
        s.insert("*".into());
    } else {
        let unbracketed = trimmed
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        if !unbracketed.is_empty() {
            s.insert(unbracketed);
        }
    }
    s
}
