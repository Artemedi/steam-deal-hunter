//! Narrow, Bearer-authenticated API for the Steam Deal Hunter browser extension (`/api/ext/*`)
//! plus local-UI pairing management endpoints (`/api/settings/extension`).

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{err_resp, AppState, APP_VERSION};
use crate::matchers::normalize::normalize_game_title;
use crate::models::{
    clean_external_url, EvaluatedOffer, SearchRequest, SearchResponse, WishlistItem,
};
use crate::security::constant_time_eq;
use crate::service::DealHunterService;

const CACHE_FRESH_HOURS: i64 = 12;

#[derive(Deserialize)]
pub(crate) struct ExtensionSettingsUpdateReq {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    regenerate_token: bool,
}

#[derive(Deserialize)]
pub(crate) struct ExtLookupQuery {
    #[serde(default)]
    app_id: Option<i64>,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ExtSearchReq {
    query: String,
    #[serde(default)]
    matcher_mode: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct ExtWishlistReq {
    query: String,
    #[serde(default)]
    app_id: Option<i64>,
    #[serde(default)]
    target_price_rub: Option<f64>,
}

/// Local UI only: inspect browser extension integration status and pairing token.
pub(crate) async fn get_extension_settings(State(st): State<AppState>) -> Json<Value> {
    let ext = st.service.db.get_extension_settings();
    Json(json!({
        "enabled": ext.enabled,
        "token": ext.token,
        "has_token": !ext.token.is_empty(),
    }))
}

/// Local UI only: enable/disable browser extension integration or rotate pairing token.
pub(crate) async fn update_extension_settings(
    State(st): State<AppState>,
    Json(body): Json<ExtensionSettingsUpdateReq>,
) -> Response {
    match st
        .service
        .db
        .update_extension_settings(body.enabled, body.regenerate_token)
    {
        Ok(ext) => Json(json!({
            "enabled": ext.enabled,
            "token": ext.token,
            "has_token": !ext.token.is_empty(),
        }))
        .into_response(),
        Err(e) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

fn ext_err_resp(status: StatusCode, detail: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "detail": detail.into(), "sdh": true })),
    )
        .into_response()
}

/// Enforce opt-in flag and constant-time Bearer token authentication on `/api/ext/*`.
fn verify_ext_auth(st: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let cfg = st.service.db.get_extension_settings();
    if !cfg.enabled {
        return Err(ext_err_resp(
            StatusCode::FORBIDDEN,
            "Интеграция с расширением отключена в настройках SDH.",
        ));
    }
    if cfg.token.is_empty() {
        return Err(ext_err_resp(
            StatusCode::UNAUTHORIZED,
            "Токен расширения не настроен.",
        ));
    }
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim();
    let Some(provided) = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .map(str::trim)
    else {
        return Err(ext_err_resp(
            StatusCode::UNAUTHORIZED,
            "Отсутствует заголовок Authorization: Bearer <token>.",
        ));
    };
    if !constant_time_eq(provided.as_bytes(), cfg.token.as_bytes()) {
        return Err(ext_err_resp(
            StatusCode::UNAUTHORIZED,
            "Неверный токен сопряжения расширения.",
        ));
    }
    Ok(())
}

fn compact_offer(eo: &EvaluatedOffer) -> Value {
    json!({
        "title": eo.offer.title,
        "source": eo.offer.source,
        "source_name": eo.offer.source_name,
        "price_rub": eo.offer.price_rub,
        "native_price": eo.offer.native_price,
        "native_currency": eo.offer.native_currency,
        "url": clean_external_url(&eo.offer.url),
        "delivery_type": eo.verdict.delivery_type,
        "edition_tier": eo.verdict.edition_tier,
        "region_tag": eo.verdict.region_tag,
        "vs_steam_rub": eo.vs_steam_rub,
        "vs_steam_pct": eo.vs_steam_pct,
        "price_anomaly": eo.price_anomaly,
    })
}

fn compact_search_summary(resp: &SearchResponse) -> Value {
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

    let top_offers: Vec<Value> = resp
        .account_offers
        .iter()
        .filter(|e| e.offer.source != "steam_official" && !e.price_anomaly)
        .take(3)
        .map(compact_offer)
        .collect();

    let steam_regional: Vec<Value> = resp
        .steam_regional
        .iter()
        .filter(|r| r.available && r.price_rub.is_some())
        .take(6)
        .map(|r| {
            json!({
                "region": r.region,
                "currency": r.currency,
                "native_price": r.native_price,
                "price_rub": r.price_rub,
                "discount_percent": r.discount_percent,
            })
        })
        .collect();

    let baseline = resp.steam_baseline.as_ref().map(|b| {
        json!({
            "region": b.region,
            "price_rub": b.account_region_price.as_ref().and_then(|p| p.price_rub),
            "savings_vs_steam_rub": b.savings_vs_steam_rub,
            "savings_vs_steam_pct": b.savings_vs_steam_pct,
            "available_in_account_region": b.available_in_account_region,
        })
    });

    json!({
        "query": resp.query,
        "steam_app_id": resp.steam_app_id,
        "effective_matcher": resp.effective_matcher,
        "best_offer": best.map(compact_offer),
        "top_offers": top_offers,
        "steam_baseline": baseline,
        "steam_regional": steam_regional,
        "fx_rates": resp.fx_rates,
        "wishlisted_by_friends": resp.wishlisted_by_friends,
        "checked_at": resp.created_at,
    })
}

/// `GET /api/ext/ping` — verify connectivity, version, and active account.
pub(crate) async fn ext_ping(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = verify_ext_auth(&st, &headers) {
        return resp;
    }
    let acc = st.service.db.get_account(None);
    let (rates, fx_source) = st.service.fx.get_rates().await;
    Json(json!({
        "ok": true,
        "sdh": true,
        "version": APP_VERSION,
        "active_account": {
            "id": acc.id,
            "name": acc.name,
            "region": acc.region,
            "currency": acc.currency,
        },
        "fx_rates": rates,
        "fx_source": fx_source,
    }))
    .into_response()
}

/// Shared cache-only lookup logic used by `/api/ext/lookup` and the Steam Client CDP bridge.
/// Performs ZERO external network or LLM calls.
pub(crate) async fn core_ext_lookup(
    service: &DealHunterService,
    app_id: Option<i64>,
    query: Option<&str>,
) -> Value {
    let query_str = query.unwrap_or("").trim();
    let q_norm = normalize_game_title(query_str);
    let acc = service.db.get_account(None);
    let (rates, _) = service.fx.get_rates().await;

    // 1. Check personal wishlist match by steam_app_id or normalized title (ignore friends' wishlists)
    let friend_ids: std::collections::HashSet<i64> = service
        .db
        .list_accounts()
        .into_iter()
        .filter(|a| a.is_friend)
        .filter_map(|a| a.id)
        .collect();
    let wishlist_match = service.db.list_wishlist().into_iter().find(|w| {
        let is_friend_item = w.account_id.is_some_and(|id| friend_ids.contains(&id));
        !is_friend_item
            && ((app_id.is_some() && w.steam_app_id == app_id)
                || (!q_norm.is_empty() && normalize_game_title(&w.query) == q_norm))
    });
    let wishlisted_by_friends = service.db.find_wishlisted_by_friends(app_id, query_str);

    // 2. Check recent search_history (<= 12h old) for cached full summary
    let cutoff = Utc::now() - ChronoDuration::hours(CACHE_FRESH_HOURS);
    let mut cached_summary: Option<Value> = None;
    for h in service.db.list_history(Some(40)) {
        let title_match = !q_norm.is_empty() && normalize_game_title(&h.query) == q_norm;
        if !title_match {
            continue;
        }
        let fresh = DateTime::parse_from_rfc3339(&h.created_at)
            .map(|dt| dt.with_timezone(&Utc) >= cutoff)
            .unwrap_or(false);
        if !fresh {
            continue;
        }
        if let Some(detail) = service.db.get_history_detail(h.id) {
            if app_id.is_none() || detail.steam_app_id.is_none() || detail.steam_app_id == app_id {
                cached_summary = Some(compact_search_summary(&detail));
                break;
            }
        }
    }

    let wl_json = wishlist_match.as_ref().map(|w| {
        json!({
            "id": w.id,
            "query": w.query,
            "last_best_price_rub": w.last_best_price_rub,
            "last_best_store": w.last_best_store,
            "last_best_delivery": w.last_best_delivery,
            "last_best_region": w.last_best_region,
            "last_best_url": clean_external_url(&w.last_best_url),
            "last_steam_price_rub": w.last_steam_price_rub,
            "last_checked_at": w.last_checked_at,
        })
    });

    json!({
        "ok": true,
        "cached": cached_summary.is_some(),
        "in_wishlist": wishlist_match.is_some(),
        "wishlist_item": wl_json,
        "wishlisted_by_friends": wishlisted_by_friends,
        "summary": cached_summary,
        "active_account": {
            "id": acc.id,
            "name": acc.name,
            "region": acc.region,
            "currency": acc.currency,
        },
        "fx_rates": rates,
    })
}

/// Shared on-demand search logic used by `/api/ext/search` and the Steam Client CDP bridge.
pub(crate) async fn core_ext_search(
    service: &DealHunterService,
    raw_query: &str,
    matcher_mode_override: Option<&str>,
) -> Result<Value, String> {
    let query = raw_query.trim();
    if query.is_empty() || query.chars().count() > 140 {
        return Err("Укажите корректное название игры.".to_string());
    }
    let raw = service.db.get_raw_settings();
    let matcher_mode = match matcher_mode_override {
        Some("deterministic") => "deterministic".to_string(),
        Some("hybrid_all") => "hybrid_all".to_string(),
        _ => raw.default_matcher_mode,
    };
    let acc = service.db.get_account(None);
    let req = SearchRequest {
        query: query.to_string(),
        account_id: acc.id,
        search_mode: "compare_all".into(),
        custom_regions: Vec::new(),
        matcher_mode,
        store_ids: None,
        save_history: true,
    };
    let resp = service.search_with_llm_budget(&req, Some(18.0)).await;
    let summary = compact_search_summary(&resp);
    Ok(json!({
        "ok": true,
        "summary": summary,
        "active_account": {
            "id": acc.id,
            "name": acc.name,
            "region": acc.region,
            "currency": acc.currency,
        },
    }))
}

/// Shared 1-click wishlist addition used by `/api/ext/wishlist` and the Steam Client CDP bridge.
pub(crate) fn core_ext_add_wishlist(
    service: &DealHunterService,
    raw_query: &str,
    app_id: Option<i64>,
    target_price_rub: Option<f64>,
) -> Result<Value, String> {
    let query = raw_query.trim();
    if query.is_empty() || query.chars().count() > 140 {
        return Err("Укажите название игры.".to_string());
    }
    let acc = service.db.get_account(None);
    let item = WishlistItem {
        query: query.to_string(),
        account_id: acc.id,
        steam_app_id: app_id,
        source: "manual".into(),
        target_price_rub: target_price_rub.filter(|&p| p > 0.0),
        ..Default::default()
    };
    let saved = service.db.add_wishlist(&item)?;
    Ok(json!({ "ok": true, "item": saved }))
}

/// `GET /api/ext/lookup` — cache-only lookup (wishlist + recent search_history within 12h).
/// Performs ZERO external network or LLM calls.
pub(crate) async fn ext_lookup(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ExtLookupQuery>,
) -> Response {
    if let Err(resp) = verify_ext_auth(&st, &headers) {
        return resp;
    }
    Json(core_ext_lookup(&st.service, q.app_id, q.query.as_deref()).await).into_response()
}

/// `POST /api/ext/search` — on-demand search triggered by user click in the extension.
pub(crate) async fn ext_search(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ExtSearchReq>,
) -> Response {
    if let Err(resp) = verify_ext_auth(&st, &headers) {
        return resp;
    }
    match core_ext_search(&st.service, &body.query, body.matcher_mode.as_deref()).await {
        Ok(val) => Json(val).into_response(),
        Err(msg) => err_resp(StatusCode::BAD_REQUEST, msg),
    }
}

/// `POST /api/ext/wishlist` — add current Steam game to SDH wishlist in 1 click.
pub(crate) async fn ext_add_wishlist(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ExtWishlistReq>,
) -> Response {
    if let Err(resp) = verify_ext_auth(&st, &headers) {
        return resp;
    }
    match core_ext_add_wishlist(&st.service, &body.query, body.app_id, body.target_price_rub) {
        Ok(val) => Json(val).into_response(),
        Err(msg) => err_resp(StatusCode::BAD_REQUEST, msg),
    }
}
