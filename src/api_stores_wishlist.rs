//! Axum route handlers for stores, search, history, and wishlist endpoints.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{err_resp, slugify_store_id, AppState};
use crate::db::builtin_store_kind;
use crate::db::wishlist::WishlistPriceUpdate;
use crate::models::{SearchRequest, StoreConfig, WishlistItem};
use crate::security::validate_public_http_url_syntax;

fn default_terraria() -> String {
    "Terraria".into()
}

pub(crate) async fn list_stores(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.service.db.list_stores()))
}

pub(crate) async fn create_store(
    State(st): State<AppState>,
    Json(mut store): Json<StoreConfig>,
) -> Response {
    if store.name.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Название площадки обязательно.");
    }
    store.is_builtin = false;
    if !matches!(store.kind.as_str(), "custom_html" | "custom_json") {
        store.kind = "custom_html".into();
    }
    if store.url_template.trim().is_empty() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Для своей площадки нужен URL-шаблон поиска с {query}.",
        );
    }
    if let Err(e) =
        validate_public_http_url_syntax(&store.url_template.replace("{query}", "Terraria"))
    {
        return err_resp(StatusCode::BAD_REQUEST, e.to_string());
    }
    let explicit_id = !store.id.trim().is_empty();
    let mut slug = slugify_store_id(if explicit_id { &store.id } else { &store.name });
    let existing = st.service.db.get_store(&slug);
    let reserved = builtin_store_kind(&slug).is_some();
    if existing.is_some() || reserved {
        if existing.as_ref().is_some_and(|e| e.is_builtin) {
            let name = existing.as_ref().map(|e| e.name.as_str()).unwrap_or("");
            return err_resp(
                StatusCode::CONFLICT,
                format!("Идентификатор '{slug}' зарезервирован встроенной площадкой '{name}'."),
            );
        }
        if reserved && explicit_id {
            return err_resp(
                StatusCode::CONFLICT,
                format!("Идентификатор '{slug}' зарезервирован встроенной площадкой."),
            );
        }
        if explicit_id {
            return err_resp(
                StatusCode::CONFLICT,
                format!("Площадка с идентификатором '{slug}' уже существует."),
            );
        }
        let mut suffix = 2;
        loop {
            let candidate = format!("{slug}_{suffix}");
            if st.service.db.get_store(&candidate).is_none()
                && builtin_store_kind(&candidate).is_none()
            {
                slug = candidate;
                break;
            }
            suffix += 1;
        }
    }
    store.id = slug;
    match st.service.db.upsert_store(&store) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn update_store(
    State(st): State<AppState>,
    Path(store_id): Path<String>,
    Json(mut store): Json<StoreConfig>,
) -> Response {
    let Some(existing) = st.service.db.get_store(&store_id) else {
        return err_resp(StatusCode::NOT_FOUND, "Площадка не найдена.");
    };
    if store.name.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Укажите название площадки.");
    }
    store.id = existing.id;
    store.is_builtin = existing.is_builtin;
    if existing.is_builtin {
        store.kind = existing.kind;
        store.url_template = existing.url_template;
    } else {
        if !matches!(store.kind.as_str(), "custom_html" | "custom_json") {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "Для пользовательской площадки допустимы только типы custom_html или custom_json.",
            );
        }
        if store.url_template.trim().is_empty() {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "Для своей площадки нужен URL-шаблон поиска с {query}.",
            );
        }
        if let Err(e) =
            validate_public_http_url_syntax(&store.url_template.replace("{query}", "Terraria"))
        {
            return err_resp(StatusCode::BAD_REQUEST, e.to_string());
        }
    }
    match st.service.db.upsert_store(&store) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn delete_store(
    State(st): State<AppState>,
    Path(store_id): Path<String>,
) -> Response {
    match st.service.db.delete_store(&store_id) {
        Ok(true) => Json(json!({"ok": true})).into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Площадка не найдена."),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn restore_builtin_stores(State(st): State<AppState>) -> Response {
    match st.service.db.restore_builtin_stores() {
        Ok((restored, stores)) => {
            Json(json!({"ok": true, "restored": restored, "stores": stores})).into_response()
        }
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
pub(crate) struct StoreTestReq {
    store: StoreConfig,
    #[serde(default = "default_terraria")]
    query: String,
}

pub(crate) async fn test_store(
    State(st): State<AppState>,
    Json(req): Json<StoreTestReq>,
) -> Response {
    if matches!(req.store.kind.as_str(), "custom_html" | "custom_json") {
        if req.store.url_template.trim().is_empty() {
            return err_resp(StatusCode::BAD_REQUEST, "Укажите URL-шаблон с {query}.");
        }
        if let Err(e) =
            validate_public_http_url_syntax(&req.store.url_template.replace("{query}", "Terraria"))
        {
            return err_resp(StatusCode::BAD_REQUEST, e.to_string());
        }
    }
    Json(
        st.service
            .test_store(
                &req.store,
                if req.query.trim().is_empty() {
                    "Terraria"
                } else {
                    &req.query
                },
            )
            .await,
    )
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct StoreAnalyzeReq {
    #[serde(default)]
    url: String,
    #[serde(default = "default_terraria")]
    query: String,
    #[serde(default)]
    raw_content: Option<String>,
    #[serde(default)]
    use_reader_fallback: bool,
}

pub(crate) async fn analyze_store(
    State(st): State<AppState>,
    Json(req): Json<StoreAnalyzeReq>,
) -> Response {
    if req.url.trim().is_empty()
        && req
            .raw_content
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "Укажите URL поиска площадки или вставьте HTML/JSON-код.",
        );
    }
    Json(
        st.service
            .analyze_store_page(
                &req.url,
                &req.query,
                req.raw_content.as_deref(),
                req.use_reader_fallback,
            )
            .await,
    )
    .into_response()
}

pub(crate) async fn list_store_templates(State(st): State<AppState>) -> Json<Value> {
    Json(json!({
        "templates": st.service.db.list_store_templates(),
        "github_url": crate::db::templates::GITHUB_STORE_TEMPLATES_URL,
    }))
}

pub(crate) async fn save_store_template(
    State(st): State<AppState>,
    Json(tpl): Json<crate::db::templates::StoreTemplate>,
) -> Response {
    match st.service.db.upsert_store_template(&tpl) {
        Ok(saved) => Json(json!({
            "ok": true,
            "template": saved,
            "templates": st.service.db.list_store_templates(),
        }))
        .into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn delete_store_template(
    State(st): State<AppState>,
    Path(template_id): Path<String>,
) -> Response {
    match st.service.db.delete_store_template(&template_id) {
        Ok(true) => Json(json!({
            "ok": true,
            "templates": st.service.db.list_store_templates(),
        }))
        .into_response(),
        Ok(false) => err_resp(StatusCode::NOT_FOUND, "Шаблон не найден."),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn reset_store_templates(State(st): State<AppState>) -> Response {
    match st.service.db.reset_default_store_templates() {
        Ok(count) => Json(json!({
            "ok": true,
            "restored": count,
            "templates": st.service.db.list_store_templates(),
        }))
        .into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) async fn export_store_templates(State(st): State<AppState>) -> Response {
    let payload = st.service.db.export_store_templates();
    let body = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"store-templates.json\"",
            ),
        ],
        body,
    )
        .into_response()
}

pub(crate) async fn import_store_templates(
    State(st): State<AppState>,
    Json(payload): Json<Value>,
) -> Response {
    match st.service.db.import_store_templates_value(&payload) {
        Ok(imported) => Json(json!({
            "ok": true,
            "imported": imported,
            "templates": st.service.db.list_store_templates(),
        }))
        .into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn sync_store_templates_github(State(st): State<AppState>) -> Response {
    let fetch = crate::security::safe_fetch_url(
        crate::db::templates::GITHUB_STORE_TEMPLATES_URL,
        &[("Accept", "application/json")],
        std::time::Duration::from_secs(12),
        512 * 1024,
    )
    .await;
    let (code, _, _, body) = match fetch {
        Ok(res) => res,
        Err(e) => {
            return err_resp(
                StatusCode::BAD_GATEWAY,
                format!("Не удалось загрузить шаблоны с GitHub: {e}"),
            );
        }
    };
    if code != 200 {
        return err_resp(
            StatusCode::BAD_GATEWAY,
            format!("GitHub вернул HTTP {code} при загрузке шаблонов."),
        );
    }
    let parsed: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            return err_resp(
                StatusCode::BAD_GATEWAY,
                format!("Некорректный JSON в шаблонах GitHub: {e}"),
            );
        }
    };
    match st.service.db.import_store_templates_value(&parsed) {
        Ok(imported) => Json(json!({
            "ok": true,
            "imported": imported,
            "templates": st.service.db.list_store_templates(),
        }))
        .into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

pub(crate) async fn run_search(
    State(st): State<AppState>,
    Json(req): Json<SearchRequest>,
) -> Response {
    if req.query.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Введите название игры.");
    }
    Json(st.service.search(&req).await).into_response()
}

#[derive(Deserialize)]
pub(crate) struct HistoryQuery {
    limit: Option<i32>,
}

pub(crate) async fn list_history(
    State(st): State<AppState>,
    Query(q): Query<HistoryQuery>,
) -> Json<Value> {
    Json(json!(st.service.db.list_history(q.limit)))
}

pub(crate) async fn get_history_detail(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Response {
    match st.service.db.get_history_detail(id) {
        Some(r) => Json(r).into_response(),
        None => err_resp(StatusCode::NOT_FOUND, "Запись истории не найдена."),
    }
}

pub(crate) async fn list_wishlist(State(st): State<AppState>) -> Json<Value> {
    Json(json!(st.service.db.list_wishlist()))
}

pub(crate) async fn add_wishlist(
    State(st): State<AppState>,
    Json(item): Json<WishlistItem>,
) -> Response {
    if item.query.trim().is_empty() {
        return err_resp(StatusCode::BAD_REQUEST, "Введите название игры.");
    }
    match st.service.db.add_wishlist(&item) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => err_resp(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
pub(crate) struct ClearWishlistQuery {
    account_id: Option<i64>,
}

pub(crate) async fn clear_wishlist(
    State(st): State<AppState>,
    Query(q): Query<ClearWishlistQuery>,
) -> Json<Value> {
    let deleted = st.service.db.clear_wishlist(q.account_id);
    Json(json!({"ok": true, "deleted": deleted, "account_id": q.account_id}))
}

pub(crate) async fn delete_wishlist(State(st): State<AppState>, Path(id): Path<i64>) -> Response {
    if st.service.db.delete_wishlist(id) {
        Json(json!({"ok": true})).into_response()
    } else {
        err_resp(StatusCode::NOT_FOUND, "Позиция вишлиста не найдена.")
    }
}

#[derive(Deserialize)]
pub(crate) struct CheckWishlistQuery {
    matcher_mode: Option<String>,
}

pub(crate) async fn check_wishlist_item(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<CheckWishlistQuery>,
) -> Response {
    let Some(target) = st.service.db.get_wishlist_item(id) else {
        return err_resp(StatusCode::NOT_FOUND, "Позиция вишлиста не найдена.");
    };
    let raw = st.service.db.get_raw_settings();
    let eff_matcher = q
        .matcher_mode
        .filter(|m| {
            matches!(
                m.as_str(),
                "hybrid_all" | "openrouter_full" | "deterministic"
            )
        })
        .unwrap_or(raw.default_matcher_mode);
    let resp = st
        .service
        .search(&SearchRequest {
            query: target.query,
            account_id: target.account_id,
            search_mode: "compare_all".into(),
            custom_regions: Vec::new(),
            matcher_mode: eff_matcher.clone(),
            store_ids: None,
            save_history: false,
        })
        .await;
    let best = [resp.best_standard.as_ref(), resp.best_expanded.as_ref()]
        .into_iter()
        .flatten()
        .filter(|e| e.offer.price_rub.is_some())
        .min_by(|a, b| {
            a.offer
                .price_rub
                .unwrap_or(1e12)
                .partial_cmp(&b.offer.price_rub.unwrap_or(1e12))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let acc_steam = resp
        .steam_baseline
        .as_ref()
        .and_then(|b| b.account_region_price.as_ref());
    let used_fallback = resp.effective_matcher.contains("fallback")
        || (eff_matcher != "deterministic" && resp.notice.is_some());

    st.service.db.update_wishlist_price(WishlistPriceUpdate {
        item_id: id,
        best_price: best.and_then(|b| b.offer.price_rub),
        store: best.map(|b| b.offer.source_name.as_str()).unwrap_or(""),
        url: best.map(|b| b.offer.url.as_str()).unwrap_or(""),
        region: best.map(|b| b.verdict.region_tag.as_str()).unwrap_or(""),
        steam_price_rub: acc_steam.and_then(|s| s.price_rub),
        steam_discount_pct: acc_steam.and_then(|s| s.discount_percent),
        steam_app_id: resp.steam_app_id,
        seller: best.and_then(|b| b.offer.seller.as_deref()).unwrap_or(""),
        delivery: best.map(|b| b.verdict.delivery_type.as_str()).unwrap_or(""),
        check_fallback: used_fallback,
    });
    let updated = st.service.db.get_wishlist_item(id);
    Json(json!({"item": updated, "search": resp})).into_response()
}

#[derive(Deserialize)]
pub(crate) struct WishlistBatchCheckRequest {
    item_ids: Vec<i64>,
    matcher_mode: Option<String>,
}

pub(crate) async fn check_wishlist_batch(
    State(st): State<AppState>,
    Json(body): Json<WishlistBatchCheckRequest>,
) -> Response {
    let mut seen_ids = std::collections::HashSet::new();
    let ids: Vec<i64> = body
        .item_ids
        .into_iter()
        .filter(|id| seen_ids.insert(*id))
        .take(8)
        .collect();
    if ids.is_empty() {
        return Json(json!({"results": []})).into_response();
    }
    let raw = st.service.db.get_raw_settings();
    let eff_matcher = body
        .matcher_mode
        .filter(|m| {
            matches!(
                m.as_str(),
                "hybrid_all" | "openrouter_full" | "deterministic"
            )
        })
        .unwrap_or(raw.default_matcher_mode);

    let mut targets = Vec::new();
    for id in ids {
        if let Some(t) = st.service.db.get_wishlist_item(id) {
            targets.push(t);
        }
    }
    if targets.is_empty() {
        return Json(json!({"results": []})).into_response();
    }
    let reqs: Vec<SearchRequest> = targets
        .iter()
        .map(|target| SearchRequest {
            query: target.query.clone(),
            account_id: target.account_id,
            search_mode: "compare_all".into(),
            custom_regions: Vec::new(),
            matcher_mode: eff_matcher.clone(),
            store_ids: None,
            save_history: false,
        })
        .collect();
    let responses = st.service.search_batch(&reqs).await;
    let mut results = Vec::with_capacity(responses.len());
    for (target, resp) in targets.into_iter().zip(responses) {
        let Some(item_id) = target.id else {
            continue;
        };
        let best = [resp.best_standard.as_ref(), resp.best_expanded.as_ref()]
            .into_iter()
            .flatten()
            .filter(|e| e.offer.price_rub.is_some())
            .min_by(|a, b| {
                a.offer
                    .price_rub
                    .unwrap_or(1e12)
                    .partial_cmp(&b.offer.price_rub.unwrap_or(1e12))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        let acc_steam = resp
            .steam_baseline
            .as_ref()
            .and_then(|b| b.account_region_price.as_ref());
        let used_fallback = resp.effective_matcher.contains("fallback")
            || (eff_matcher != "deterministic" && resp.notice.is_some());

        st.service.db.update_wishlist_price(WishlistPriceUpdate {
            item_id,
            best_price: best.and_then(|b| b.offer.price_rub),
            store: best.map(|b| b.offer.source_name.as_str()).unwrap_or(""),
            url: best.map(|b| b.offer.url.as_str()).unwrap_or(""),
            region: best.map(|b| b.verdict.region_tag.as_str()).unwrap_or(""),
            steam_price_rub: acc_steam.and_then(|s| s.price_rub),
            steam_discount_pct: acc_steam.and_then(|s| s.discount_percent),
            steam_app_id: resp.steam_app_id,
            seller: best.and_then(|b| b.offer.seller.as_deref()).unwrap_or(""),
            delivery: best.map(|b| b.verdict.delivery_type.as_str()).unwrap_or(""),
            check_fallback: used_fallback,
        });
        let updated = st.service.db.get_wishlist_item(item_id);
        results.push(json!({
            "item_id": item_id,
            "item": updated,
            "search": resp,
        }));
    }
    Json(json!({"results": results})).into_response()
}
