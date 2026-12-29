//! Integration tests for Axum security middleware, CRUD, LLM profiles,
//! legacy `ggsel` import compatibility, history trimming, and wishlist rules.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use steam_deal_hunter::api::build_router;
use steam_deal_hunter::cli::{bind_listener_with_fallback, parse_args};
use steam_deal_hunter::db::wishlist::SteamWishlistEntry;
use steam_deal_hunter::db::Database;
use steam_deal_hunter::models::{
    AppSettingsUpdate, LlmProfileCreate, SearchResponse, WishlistItem,
};

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let req = match body {
        Some(v) => b
            .header("content-type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test]
async fn test_security_middleware_host_origin_and_xsdh_client() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("sec.db")).unwrap();
    let app = build_router(db, ["127.0.0.1".into()]);

    // Untrusted Host -> 421
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/settings",
        &[("host", "evil.example")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::MISDIRECTED_REQUEST);

    // Sec-Fetch-Site cross-site -> 403
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/settings",
        &[("host", "127.0.0.1:8765"), ("sec-fetch-site", "cross-site")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Cross-port Origin -> 403
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/settings",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", "http://127.0.0.1:9999"),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Missing X-SDH-Client on export and mutating POST -> 403
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/settings/export",
        &[("host", "127.0.0.1:8765")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send(
        &app,
        Method::PUT,
        "/api/settings",
        &[("host", "127.0.0.1:8765")],
        Some(json!({"edition_delta_pct": 20})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Valid request with X-SDH-Client: 1 -> 200
    let (st, body) = send(
        &app,
        Method::PUT,
        "/api/settings",
        &[("host", "127.0.0.1:8765"), ("x-sdh-client", "1")],
        Some(json!({"edition_delta_pct": 20, "api_key": "sk-or-v1-secretkey12345"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["edition_delta_pct"], 20);
    assert_eq!(body["has_api_key"], true);
    assert_eq!(body["api_key_masked"], "sk-or-v...2345");
}

#[tokio::test]
async fn test_api_key_origin_isolation_and_llm_profiles() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("prof.db")).unwrap();

    db.update_settings(&AppSettingsUpdate {
        api_key: Some("sk-or-v1-abcdef123456".into()),
        api_base_url: Some("https://openrouter.ai/api/v1".into()),
        model: Some("nvidia/nemotron-3.5-super-vl:free".into()),
        ..Default::default()
    })
    .unwrap();

    // Saving profile for SAME origin inherits key
    let p_same = db
        .save_llm_profile(&LlmProfileCreate {
            name: "OR Main".into(),
            api_provider: "openrouter".into(),
            api_base_url: "https://openrouter.ai/api/v1".into(),
            api_key: None,
            use_current_key: true,
            model: "openrouter/free".into(),
            fallback_models: Vec::new(),
            free_only: true,
        })
        .unwrap();
    assert!(p_same.has_api_key);

    // Saving profile for DIFFERENT origin does NOT inherit key
    let p_other = db
        .save_llm_profile(&LlmProfileCreate {
            name: "Other API".into(),
            api_provider: "openai".into(),
            api_base_url: "https://api.example.com/v1".into(),
            api_key: None,
            use_current_key: true,
            model: "gpt-4o-mini".into(),
            fallback_models: Vec::new(),
            free_only: false,
        })
        .unwrap();
    assert!(!p_other.has_api_key);

    // Changing api_base_url origin without new key clears active key
    let pub_s = db
        .update_settings(&AppSettingsUpdate {
            api_base_url: Some("https://api.example.com/v1".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(!pub_s.has_api_key);

    // Activating OR Main restores key
    let restored = db.activate_llm_profile(p_same.id).unwrap();
    assert!(restored.has_api_key);
    assert_eq!(restored.model, "openrouter/free");
}

#[tokio::test]
async fn test_legacy_ggsel_import_and_atomic_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("imp.db")).unwrap();

    // Remove ggsel to simulate an older DB created before ggsel was seeded
    {
        let conn = rusqlite::Connection::open(tmp.path().join("imp.db")).unwrap();
        conn.execute("DELETE FROM stores WHERE id = 'ggsel'", [])
            .unwrap();
    }
    let payload = json!({
        "stores": [{
            "id": "ggsel",
            "name": "GGSel",
            "kind": "builtin_ggsel",
            "enabled": false,
            "is_builtin": false,
            "url_template": "https://ggsel.net/search/{query}",
            "default_currency": "RUB",
            "limit": 8
        }]
    });
    let res = db.import_config(&payload, false).unwrap();
    assert_eq!(res["stores_imported"], 1);
    let gg = db.get_store("ggsel").unwrap();
    assert!(gg.is_builtin);
    assert_eq!(gg.kind, "builtin_ggsel");

    // Atomic rollback: invalid SSRF store rejects entire import leaving settings untouched
    let bad = json!({
        "settings": {"edition_delta_pct": 99},
        "stores": [{
            "id": "bad_local",
            "name": "Bad",
            "kind": "custom_html",
            "url_template": "http://127.0.0.1:8080/search?q={query}"
        }]
    });
    assert!(db.import_config(&bad, false).is_err());
    assert_eq!(db.get_raw_settings().edition_delta_pct, 15);
}

#[test]
fn test_history_limit_trim_and_steam_wishlist_reimport() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("hist.db")).unwrap();
    let acc = db.get_account(None);
    let acc_id = acc.id.unwrap();

    assert_eq!(db.get_raw_settings().history_limit, 50);
    db.update_settings(&AppSettingsUpdate {
        history_limit: Some(10),
        ..Default::default()
    })
    .unwrap();
    for i in 0..15 {
        let resp = SearchResponse {
            search_id: None,
            query: format!("Game {i}"),
            steam_app_id: None,
            owned_on_accounts: Vec::new(),
            owned_on_friends: Vec::new(),
            wishlisted_by_friends: Vec::new(),
            steam_baseline: None,
            steam_historical_low: None,
            account: acc.clone(),
            search_mode: "account_only".into(),
            matcher_mode: "deterministic".into(),
            effective_matcher: "deterministic".into(),
            notice: None,
            models_used: Vec::new(),
            llm_calls: 0,
            llm_retries_429: 0,
            llm_errors: 0,
            latency_total_ms: 1.0,
            latency_llm_ms: 0.0,
            prefiltered_count: 0,
            llm_candidates_count: 0,
            fx_rates_source: "fallback".into(),
            fx_rates: Default::default(),
            store_runs: Vec::new(),
            best_standard: None,
            best_expanded: None,
            recommended_edition: None,
            edition_delta_pct: 15,
            best_other_region: None,
            other_region_savings_rub: None,
            other_region_savings_pct: None,
            account_offers: Vec::new(),
            other_region_offers: Vec::new(),
            steam_regional: Vec::new(),
            rejected_offers: Vec::new(),
            created_at: "2026-12-25T00:00:00Z".into(),
        };
        db.save_search_history(&resp);
    }
    assert_eq!(db.list_history(None).len(), 10);

    // Manual wishlist item keeps last_checked_at; steam_wishlist item resets it on re-import
    let manual = db
        .add_wishlist(&WishlistItem {
            id: None,
            query: "Manual Game".into(),
            account_id: Some(acc_id),
            steam_app_id: Some(111),
            source: "manual".into(),
            target_price_rub: None,
            last_best_price_rub: Some(500.0),
            prev_best_price_rub: None,
            last_best_store: "Plati".into(),
            last_best_seller: String::new(),
            last_best_delivery: String::new(),
            last_best_url: String::new(),
            last_best_region: "RU_CIS".into(),
            last_steam_price_rub: None,
            last_steam_discount_pct: None,
            last_checked_at: Some("2026-12-25T10:00:00Z".into()),
            last_check_fallback: true,
            owned_on_accounts: Vec::new(),
        })
        .unwrap();
    let sw = db
        .add_wishlist(&WishlistItem {
            id: None,
            query: "Steam Game".into(),
            account_id: Some(acc_id),
            steam_app_id: Some(222),
            source: "steam_wishlist".into(),
            target_price_rub: None,
            last_best_price_rub: Some(600.0),
            prev_best_price_rub: None,
            last_best_store: "Plati".into(),
            last_best_seller: String::new(),
            last_best_delivery: String::new(),
            last_best_url: String::new(),
            last_best_region: "RU_CIS".into(),
            last_steam_price_rub: None,
            last_steam_discount_pct: None,
            last_checked_at: Some("2026-12-25T10:00:00Z".into()),
            last_check_fallback: true,
            owned_on_accounts: Vec::new(),
        })
        .unwrap();
    db.upsert_wishlist_from_steam(
        acc_id,
        &[
            SteamWishlistEntry {
                app_id: 111,
                name: "Manual Game".into(),
                steam_price_rub: Some(900.0),
                steam_discount_pct: None,
            },
            SteamWishlistEntry {
                app_id: 222,
                name: "Steam Game".into(),
                steam_price_rub: Some(1200.0),
                steam_discount_pct: Some(-10),
            },
        ],
    )
    .unwrap();
    assert!(db
        .get_wishlist_item(manual.id.unwrap())
        .unwrap()
        .last_checked_at
        .is_some());
    let sw_after = db.get_wishlist_item(sw.id.unwrap()).unwrap();
    assert!(sw_after.last_checked_at.is_none());
    assert!(!sw_after.last_check_fallback);
}

#[tokio::test]
async fn test_legacy_sqlite_schema_migration_and_bootstrap() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("legacy_v05.db");
    // Seed a pre-v0.6.0 SQLite DB missing newer columns (`is_friend`, `profile_country`, `last_check_fallback`, etc.)
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE steam_accounts (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL,
                 region TEXT NOT NULL DEFAULT 'RU',
                 currency TEXT NOT NULL DEFAULT 'RUB',
                 allow_gifts INTEGER NOT NULL DEFAULT 1,
                 allow_keys INTEGER NOT NULL DEFAULT 1,
                 steam_profile_url TEXT NOT NULL DEFAULT '',
                 notes TEXT NOT NULL DEFAULT '',
                 is_default INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE wishlist (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 query TEXT NOT NULL,
                 account_id INTEGER,
                 target_price_rub REAL,
                 last_best_price_rub REAL,
                 prev_best_price_rub REAL,
                 last_best_store TEXT NOT NULL DEFAULT '',
                 last_best_url TEXT NOT NULL DEFAULT '',
                 last_best_region TEXT NOT NULL DEFAULT '',
                 last_checked_at TEXT
             );
             INSERT INTO settings (key, value) VALUES
                 ('api_key', 'sk-or-v1-legacydb9999'),
                 ('edition_delta_pct', '22'),
                 ('history_limit', '75');
             INSERT INTO steam_accounts (name, region, currency, is_default)
                 VALUES ('Основной (РФ)', 'RU', 'RUB', 1);
             INSERT INTO wishlist (query, account_id, last_checked_at)
                 VALUES ('Terraria', 1, '2026-12-25T10:00:00Z');",
        )
        .unwrap();
    }

    let db = Database::open(&db_path).unwrap();
    let app = build_router(db, ["127.0.0.1".into()]);
    let (st, boot) = send(
        &app,
        Method::GET,
        "/api/bootstrap",
        &[("host", "127.0.0.1:8765")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(boot["version"], steam_deal_hunter::api::APP_VERSION);
    assert_eq!(boot["settings"]["edition_delta_pct"], 22);
    assert_eq!(boot["settings"]["history_limit"], 75);
    assert_eq!(boot["settings"]["has_api_key"], true);
    assert_eq!(boot["settings"]["api_key_masked"], "sk-or-v...9999");
    assert_eq!(boot["wishlist"][0]["query"], "Terraria");
    assert_eq!(boot["wishlist"][0]["last_check_fallback"], false);
    assert_eq!(boot["accounts"][0]["is_friend"], false);
    assert_eq!(boot["accounts"][0]["profile_country"], "");
    assert!(boot["stores"].as_array().unwrap().len() >= 6);
}

#[tokio::test]
async fn test_bind_listener_fallback_and_explicit_port_error() {
    let default_args = parse_args(&["sdh".into()]);
    assert_eq!(default_args.port, 8765);
    assert!(!default_args.port_explicit);

    let explicit_args = parse_args(&["sdh".into(), "--port".into(), "9001".into()]);
    assert_eq!(explicit_args.port, 9001);
    assert!(explicit_args.port_explicit);

    let blocker = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let busy_port = blocker.local_addr().unwrap().port();

    let (listener, bound_port, used_fallback) =
        bind_listener_with_fallback("127.0.0.1", busy_port, false)
            .await
            .expect("should fall back to a free port when --port is not explicit");
    assert!(used_fallback);
    assert!(bound_port > busy_port && bound_port <= busy_port.saturating_add(20));
    drop(listener);

    let err = bind_listener_with_fallback("127.0.0.1", busy_port, true)
        .await
        .expect_err("explicit busy port must return an error");
    assert!(
        err.contains(&busy_port.to_string()),
        "error message should mention busy port {busy_port}: {err}"
    );
}

#[tokio::test]
async fn test_store_delete_and_restore_builtins() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("stores_del.db")).unwrap();
    let app = build_router(db, ["127.0.0.1".into()]);
    let hdrs = [("host", "127.0.0.1:8765"), ("x-sdh-client", "1")];

    // 1. Deleting steam_official is rejected with 400 Bad Request
    let (st, _) = send(
        &app,
        Method::DELETE,
        "/api/stores/steam_official",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, list) = send(&app, Method::GET, "/api/stores", &hdrs, None).await;
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == "steam_official"));

    // 2. Deleting built-in ggsel succeeds and removes it from list
    let (st, res) = send(&app, Method::DELETE, "/api/stores/ggsel", &hdrs, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["ok"], true);
    let (_, list) = send(&app, Method::GET, "/api/stores", &hdrs, None).await;
    assert!(!list.as_array().unwrap().iter().any(|s| s["id"] == "ggsel"));

    // 3. Deleting non-existent store returns 404 Not Found
    let (st, _) = send(
        &app,
        Method::DELETE,
        "/api/stores/does_not_exist",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 4. Creating custom store with reserved built-in id returns 409 Conflict
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/stores",
        &hdrs,
        Some(json!({
            "id": "ggsel",
            "name": "Fake GGSel",
            "kind": "custom_html",
            "url_template": "https://example.com/search?q={query}",
            "default_currency": "RUB",
            "limit": 8
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // 5. Deleting custom steampay succeeds
    let (st, _) = send(&app, Method::DELETE, "/api/stores/steampay", &hdrs, None).await;
    assert_eq!(st, StatusCode::OK);

    // 6. Disable plati, then restore built-ins
    let (_, list) = send(&app, Method::GET, "/api/stores", &hdrs, None).await;
    let mut plati = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "plati")
        .unwrap()
        .clone();
    plati["enabled"] = json!(false);
    let (st, _) = send(&app, Method::PUT, "/api/stores/plati", &hdrs, Some(plati)).await;
    assert_eq!(st, StatusCode::OK);

    let (st, restored) = send(
        &app,
        Method::POST,
        "/api/stores/restore-builtins",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(restored["ok"], true);
    assert_eq!(restored["restored"], 1);
    let stores_after = restored["stores"].as_array().unwrap();
    let gg = stores_after.iter().find(|s| s["id"] == "ggsel").unwrap();
    assert_eq!(gg["is_builtin"], true);
    assert!(!stores_after.iter().any(|s| s["id"] == "steampay"));
    let plati_after = stores_after.iter().find(|s| s["id"] == "plati").unwrap();
    assert_eq!(plati_after["enabled"], false);
}

#[tokio::test]
async fn test_update_status_endpoint_and_bootstrap() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("update_status.db")).unwrap();
    let app = build_router(db, ["127.0.0.1".into()]);
    let hdrs = [("host", "127.0.0.1:8765"), ("x-sdh-client", "1")];

    let (st, upd) = send(&app, Method::GET, "/api/update-status", &hdrs, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["current_version"], steam_deal_hunter::api::APP_VERSION);
    assert_eq!(upd["update_available"], false);

    let (st_boot, boot) = send(&app, Method::GET, "/api/bootstrap", &hdrs, None).await;
    assert_eq!(st_boot, StatusCode::OK);
    assert_eq!(
        boot["update_status"]["current_version"],
        steam_deal_hunter::api::APP_VERSION
    );
    assert_eq!(boot["update_status"]["update_available"], false);
}

#[tokio::test]
async fn test_extension_api_security_and_workflow() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("ext_api.db")).unwrap();
    let app = build_router(db, ["127.0.0.1".into()]);
    let local_hdrs = [("host", "127.0.0.1:8765"), ("x-sdh-client", "1")];
    let chrome_origin = "chrome-extension://abcdefghijklmnop";
    let firefox_origin = "moz-extension://12345678-1234-1234-1234-1234567890ab";

    // 1. Extension integration is disabled by default -> 403
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[("host", "127.0.0.1:8765"), ("origin", chrome_origin)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 2. Enable via local UI endpoint -> generates 64-char hex token
    let (st, ext_cfg) = send(
        &app,
        Method::POST,
        "/api/settings/extension",
        &local_hdrs,
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ext_cfg["enabled"], true);
    let token = ext_cfg["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    let auth_hdr = format!("Bearer {token}");

    // 3. Missing or wrong bearer token -> 401
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[("host", "127.0.0.1:8765"), ("origin", chrome_origin)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", chrome_origin),
            ("authorization", "Bearer wrongtoken"),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 4. Web origin (even Steam itself!) is strictly blocked on /api/ext/* -> 403
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", "https://store.steampowered.com"),
            ("authorization", auth_hdr.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 5. Extension origins are strictly blocked on regular /api/settings and /api/settings/export -> 403
    for ext_orig in [chrome_origin, firefox_origin] {
        let (st, _) = send(
            &app,
            Method::GET,
            "/api/settings",
            &[
                ("host", "127.0.0.1:8765"),
                ("origin", ext_orig),
                ("authorization", auth_hdr.as_str()),
            ],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st_exp, _) = send(
            &app,
            Method::GET,
            "/api/settings/export",
            &[
                ("host", "127.0.0.1:8765"),
                ("origin", ext_orig),
                ("x-sdh-client", "1"),
                ("authorization", auth_hdr.as_str()),
            ],
            None,
        )
        .await;
        assert_eq!(st_exp, StatusCode::FORBIDDEN);
    }

    // 6. DNS Rebinding Host is blocked on /api/ext/* -> 421
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[
            ("host", "evil.attacker:8765"),
            ("origin", chrome_origin),
            ("authorization", auth_hdr.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::MISDIRECTED_REQUEST);

    // 7. Valid extension ping + lookup + wishlist add works for Chromium & Firefox origins
    let (st, ping) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", firefox_origin),
            ("authorization", auth_hdr.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ping["ok"], true);
    assert_eq!(ping["version"], steam_deal_hunter::api::APP_VERSION);

    // Mutating POST /api/ext/wishlist without X-SDH-Client -> 403
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/ext/wishlist",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", chrome_origin),
            ("authorization", auth_hdr.as_str()),
        ],
        Some(json!({"query": "Rune Dice", "app_id": 2500000})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Mutating POST /api/ext/wishlist with X-SDH-Client + Bearer -> 200
    let (st, wl) = send(
        &app,
        Method::POST,
        "/api/ext/wishlist",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", chrome_origin),
            ("x-sdh-client", "1"),
            ("authorization", auth_hdr.as_str()),
        ],
        Some(json!({"query": "Rune Dice", "app_id": 2500000})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(wl["ok"], true);

    // Lookup immediately reflects in_wishlist == true (cache-only, zero external calls)
    let (st, lookup) = send(
        &app,
        Method::GET,
        "/api/ext/lookup?app_id=2500000&query=Rune%20Dice",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", chrome_origin),
            ("authorization", auth_hdr.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(lookup["in_wishlist"], true);

    // 8. Token rotation immediately invalidates old token
    let (st, rotated) = send(
        &app,
        Method::POST,
        "/api/settings/extension",
        &local_hdrs,
        Some(json!({"regenerate_token": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_ne!(rotated["token"].as_str().unwrap(), token);

    let (st, _) = send(
        &app,
        Method::GET,
        "/api/ext/ping",
        &[
            ("host", "127.0.0.1:8765"),
            ("origin", chrome_origin),
            ("authorization", auth_hdr.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_store_templates_crud_import_export_and_ssrf_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("templates.db")).unwrap();
    let app = build_router(
        db,
        steam_deal_hunter::api::allowed_hosts_for_bind("127.0.0.1"),
    );
    let hdrs = [
        ("host", "127.0.0.1:8765"),
        ("origin", "http://127.0.0.1:8765"),
        ("x-sdh-client", "1"),
    ];

    // 1. Seeded default templates are loaded from embedded templates/store-templates.json
    let (st, res) = send(&app, Method::GET, "/api/store-templates", &hdrs, None).await;
    assert_eq!(st, StatusCode::OK);
    let initial = res["templates"].as_array().unwrap();
    assert!(initial.len() >= 14);
    assert!(initial.iter().any(|t| t["id"] == "gabestore"));
    assert!(initial.iter().any(|t| t["id"] == "gamesplanet_us"));

    // 2. Delete a default template & verify it's removed
    let (st, res) = send(
        &app,
        Method::DELETE,
        "/api/store-templates/gabestore",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!res["templates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == "gabestore"));

    // 3. Save custom template & export JSON
    let (st, saved) = send(
        &app,
        Method::POST,
        "/api/store-templates",
        &hdrs,
        Some(json!({
            "group": "Свои",
            "label": "MyShop (USD, HTML)",
            "config": {
                "kind": "custom_html",
                "name": "MyShop",
                "url_template": "https://myshop.example/search?q={query}",
                "default_currency": "USD",
                "card_selector": ".card",
                "title_selector": ".title",
                "price_selector": ".price"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(saved["template"]["id"], "myshop");

    let (st, exported) = send(
        &app,
        Method::GET,
        "/api/store-templates/export",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(exported["schema"], "sdh_store_templates_v1");
    assert!(exported["templates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == "myshop"));

    // 4. Reject private/SSRF URL and builtin kind on import
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/store-templates/import",
        &hdrs,
        Some(json!({
            "templates": [{
                "id": "evil",
                "label": "Evil",
                "config": {
                    "kind": "custom_html",
                    "name": "Evil",
                    "url_template": "http://127.0.0.1:8765/api/settings/export"
                }
            }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 5. Reset defaults restores deleted built-in template while keeping custom ones
    let (st, reset) = send(
        &app,
        Method::POST,
        "/api/store-templates/reset",
        &hdrs,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let after = reset["templates"].as_array().unwrap();
    assert!(after.iter().any(|t| t["id"] == "gabestore"));
    assert!(after.iter().any(|t| t["id"] == "myshop"));
}

#[test]
fn test_friend_accounts_owned_isolation_and_wishlist_hints() {
    use steam_deal_hunter::db::accounts::OwnedGameEntry;
    use steam_deal_hunter::db::wishlist::SteamWishlistEntry;
    use steam_deal_hunter::models::SteamAccount;

    let tmp = tempfile::Builder::new()
        .prefix("sdh_friend_")
        .tempdir()
        .unwrap();
    let db = Database::open(tmp.path().join("test.db")).unwrap();

    let own = db.get_account(None);
    let own_id = own.id.unwrap();
    assert!(!own.is_friend);

    // Creating a friend with is_default=true must force is_default=false
    let friend = db
        .create_account(&SteamAccount {
            id: None,
            name: "xutpuu2".into(),
            region: "UNKNOWN".into(),
            currency: "USD".into(),
            allow_gifts: false,
            allow_keys: true,
            steam_profile_url: "https://steamcommunity.com/id/xutpuu2".into(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: true,
            is_friend: true,
            profile_country: "bg".into(),
        })
        .unwrap();
    let friend_id = friend.id.unwrap();
    assert!(friend.is_friend);
    assert!(!friend.is_default);
    assert_eq!(friend.profile_country, "BG");
    assert_eq!(db.get_account(None).id, Some(own_id));

    // Own account owns App 100; friend owns App 200
    db.replace_owned_games(
        own_id,
        "76561198000000001",
        &[OwnedGameEntry {
            app_id: 100,
            name: "Terraria".into(),
            name_norm: "terraria".into(),
        }],
    )
    .unwrap();
    db.replace_owned_games(
        friend_id,
        "76561198000000002",
        &[OwnedGameEntry {
            app_id: 200,
            name: "Hades".into(),
            name_norm: "hades".into(),
        }],
    )
    .unwrap();

    // Friend wishlists both App 100 (owned by user, NOT friend) and App 200 (owned by friend)
    db.upsert_wishlist_from_steam(
        friend_id,
        &[
            SteamWishlistEntry {
                app_id: 100,
                name: "Terraria".into(),
                steam_price_rub: Some(385.0),
                steam_discount_pct: None,
            },
            SteamWishlistEntry {
                app_id: 200,
                name: "Hades".into(),
                steam_price_rub: Some(880.0),
                steam_discount_pct: None,
            },
        ],
    )
    .unwrap();
    // User wishlists App 200 (owned by friend, NOT user)
    db.upsert_wishlist_from_steam(
        own_id,
        &[SteamWishlistEntry {
            app_id: 200,
            name: "Hades".into(),
            steam_price_rub: Some(880.0),
            steam_discount_pct: None,
        }],
    )
    .unwrap();

    let wl = db.list_wishlist();
    let friend_terraria = wl
        .iter()
        .find(|w| w.account_id == Some(friend_id) && w.steam_app_id == Some(100))
        .unwrap();
    assert!(
        friend_terraria.owned_on_accounts.is_empty(),
        "friend wishlist item must not be marked owned just because user owns it"
    );

    let friend_hades = wl
        .iter()
        .find(|w| w.account_id == Some(friend_id) && w.steam_app_id == Some(200))
        .unwrap();
    assert_eq!(friend_hades.owned_on_accounts.len(), 1);
    assert_eq!(friend_hades.owned_on_accounts[0].account_id, friend_id);

    let own_hades = wl
        .iter()
        .find(|w| w.account_id == Some(own_id) && w.steam_app_id == Some(200))
        .unwrap();
    assert!(
        own_hades.owned_on_accounts.is_empty(),
        "user wishlist item must not be marked owned just because a friend owns it"
    );

    // Friend wishlist lookup for gift hints
    let hits_100 = db.find_wishlisted_by_friends(Some(100), "Terraria");
    assert_eq!(hits_100.len(), 1);
    assert_eq!(hits_100[0].account_name, "xutpuu2");
    assert_eq!(hits_100[0].profile_country, "BG");
    assert!(!hits_100[0].already_owned);

    let hits_200 = db.find_wishlisted_by_friends(Some(200), "Hades");
    assert_eq!(hits_200.len(), 1);
    assert!(hits_200[0].already_owned);

    // Export/import round-trip preserves is_friend & profile_country
    let exported = db.export_config(false);
    let tmp2 = tempfile::Builder::new()
        .prefix("sdh_friend_imp_")
        .tempdir()
        .unwrap();
    let db2 = Database::open(tmp2.path().join("test2.db")).unwrap();
    db2.import_config(&exported, false).unwrap();
    let imp_friend = db2
        .list_accounts()
        .into_iter()
        .find(|a| a.name == "xutpuu2")
        .unwrap();
    assert!(imp_friend.is_friend);
    assert_eq!(imp_friend.region, "UNKNOWN");
    assert_eq!(imp_friend.profile_country, "BG");

    // R1-7: Deleting last personal account must fail even when friend accounts exist,
    // and deleting a non-last personal default must never promote a friend to is_default=1.
    let db3 = Database::open(tmp2.path().join("test3.db")).unwrap();
    let initial_accounts = db3.list_accounts();
    for a in initial_accounts.iter().skip(1) {
        db3.delete_account(a.id.unwrap()).unwrap();
    }
    let only_own = db3.list_accounts()[0].clone();
    let only_own_id = only_own.id.unwrap();
    let f1 = db3
        .create_account(&SteamAccount {
            id: None,
            name: "FriendFirst".into(),
            region: "UNKNOWN".into(),
            currency: "USD".into(),
            allow_gifts: false,
            allow_keys: true,
            steam_profile_url: String::new(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: false,
            is_friend: true,
            profile_country: String::new(),
        })
        .unwrap();
    assert!(
        db3.delete_account(only_own_id).is_err(),
        "must refuse deleting last personal account when friend accounts exist"
    );
    // Add second personal account, delete first personal default -> second personal becomes default, NOT friend
    let own2 = db3
        .create_account(&SteamAccount {
            id: None,
            name: "SecondOwn".into(),
            region: "KZ".into(),
            currency: "KZT".into(),
            allow_gifts: true,
            allow_keys: true,
            steam_profile_url: String::new(),
            steam_id64: String::new(),
            owned_games_count: 0,
            library_synced_at: None,
            notes: String::new(),
            is_default: false,
            is_friend: false,
            profile_country: String::new(),
        })
        .unwrap();
    assert!(db3.delete_account(only_own_id).unwrap());
    let after_del = db3.list_accounts();
    let f1_after = after_del.iter().find(|a| a.id == f1.id).unwrap();
    let own2_after = after_del.iter().find(|a| a.id == own2.id).unwrap();
    assert!(
        !f1_after.is_default,
        "friend must never be promoted to default"
    );
    assert!(
        own2_after.is_default,
        "remaining personal account must become default"
    );
}
