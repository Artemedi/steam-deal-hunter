//! Unit and end-to-end integration tests for native Steam Desktop Client CEF/CDP integration.

use std::fs;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tower::ServiceExt;

use steam_deal_hunter::api::{build_router, build_router_with_bridge, APP_VERSION};
use steam_deal_hunter::db::settings::DEFAULT_STEAM_CDP_PORT;
use steam_deal_hunter::db::Database;
use steam_deal_hunter::steam_client::{
    base64_encode, build_steam_inject_bundle, compute_ws_accept, encode_masked_ws_frame,
    extract_devtools_port_from_desktop, extract_loopback_ws_path, find_free_loopback_port,
    inspect_cef_flag_in_dirs, is_loopback_port_free, is_steam_store_url, parse_steam_cef_log_tails,
    patch_desktop_entry_content, set_cef_flag_in_dirs, sha1_digest, unpatch_desktop_entry_content,
    validate_external_open_url, SteamClientBridge, CDP_BINDING_NAME, CEF_DEBUG_FLAG_FILE,
    ISOLATED_WORLD_NAME, SDH_DESKTOP_MARKER,
};
use steam_deal_hunter::updater::UpdateChecker;

#[test]
fn test_rfc6455_sha1_base64_and_ws_accept_vectors() {
    // FIPS 180-4 SHA-1 vector for "abc"
    assert_eq!(
        sha1_digest(b"abc"),
        [
            0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50,
            0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d
        ]
    );
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    // Official RFC 6455 Section 1.3 handshake test vector
    assert_eq!(
        compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
}

#[test]
fn test_masked_ws_frame_encoding_lengths() {
    let mask = [0x12, 0x34, 0x56, 0x78];

    // 7-bit length (<= 125)
    let small = b"hello";
    let f_small = encode_masked_ws_frame(0x1, small, mask);
    assert_eq!(f_small[0], 0x81);
    assert_eq!(f_small[1], 0x80 | 5);
    assert_eq!(&f_small[2..6], &mask);
    let unmasked_small: Vec<u8> = f_small[6..]
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ mask[i & 3])
        .collect();
    assert_eq!(unmasked_small, small);

    // 16-bit extended length (126..=65535) — exercises 25 KB JS bundle size
    let med = vec![b'A'; 25_000];
    let f_med = encode_masked_ws_frame(0x1, &med, mask);
    assert_eq!(f_med[0], 0x81);
    assert_eq!(f_med[1], 0x80 | 126);
    assert_eq!(u16::from_be_bytes([f_med[2], f_med[3]]), 25_000);
    assert_eq!(&f_med[4..8], &mask);
    assert_eq!(f_med.len(), 8 + 25_000);

    // 64-bit extended length (> 65535)
    let large = vec![b'Z'; 70_000];
    let f_large = encode_masked_ws_frame(0x1, &large, mask);
    assert_eq!(f_large[0], 0x81);
    assert_eq!(f_large[1], 0x80 | 127);
    assert_eq!(
        u64::from_be_bytes(f_large[2..10].try_into().unwrap()),
        70_000
    );
    assert_eq!(f_large.len(), 14 + 70_000);
}

#[test]
fn test_url_and_ws_target_security_guards() {
    assert!(is_steam_store_url(
        "https://store.steampowered.com/app/1091500/Cyberpunk_2077/"
    ));
    assert!(is_steam_store_url("https://STORE.steampowered.com/"));
    assert!(!is_steam_store_url(
        "https://steamcommunity.com/app/1091500"
    ));
    assert!(!is_steam_store_url("https://steamloopback.host/index.html"));
    assert!(!is_steam_store_url("javascript:alert(1)"));

    assert_eq!(
        extract_loopback_ws_path("ws://127.0.0.1:8080/devtools/page/TAB1", 8080).as_deref(),
        Some("/devtools/page/TAB1")
    );
    assert_eq!(
        extract_loopback_ws_path("ws://localhost:9222/devtools/page/TAB2?x=1", 9222).as_deref(),
        Some("/devtools/page/TAB2?x=1")
    );
    // Reject port mismatch, remote hosts, non-ws schemes, and non-/devtools/ paths
    assert!(extract_loopback_ws_path("ws://127.0.0.1:8080/devtools/page/TAB1", 9222).is_none());
    assert!(extract_loopback_ws_path("ws://192.168.1.10:8080/devtools/page/TAB1", 8080).is_none());
    assert!(extract_loopback_ws_path("wss://evil.example/devtools/page/TAB1", 443).is_none());
    assert!(extract_loopback_ws_path("ws://127.0.0.1:8080/admin", 8080).is_none());

    // External browser launcher URL validation
    assert!(validate_external_open_url("https://plati.market/itm/123").is_ok());
    assert!(validate_external_open_url("http://127.0.0.1:8765/?q=Cyberpunk").is_ok());
    assert!(validate_external_open_url("-- malicious-flag").is_err());
    assert!(validate_external_open_url("-v").is_err());
    assert!(validate_external_open_url("file:///etc/passwd").is_err());
    assert!(validate_external_open_url("steam://run/123").is_err());
    assert!(validate_external_open_url("javascript:alert(1)").is_err());
    assert!(validate_external_open_url("https://example.com/\r\ncalc").is_err());
}

#[test]
fn test_cef_flag_lifecycle_and_bundle_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let steam_dir = tmp.path().join("FakeSteam");
    fs::create_dir_all(&steam_dir).unwrap();
    fs::write(steam_dir.join("steam.sh"), b"#!/bin/sh\n").unwrap();

    let dirs = vec![steam_dir.clone()];
    let st0 = inspect_cef_flag_in_dirs(&dirs);
    assert!(st0.steam_detected);
    assert!(!st0.cef_flag_present);

    let st1 = set_cef_flag_in_dirs(&dirs, true).unwrap();
    assert!(st1.cef_flag_present);
    assert!(steam_dir.join(CEF_DEBUG_FLAG_FILE).is_file());

    let st2 = set_cef_flag_in_dirs(&dirs, false).unwrap();
    assert!(!st2.cef_flag_present);
    assert!(!steam_dir.join(CEF_DEBUG_FLAG_FILE).exists());

    let bundle = build_steam_inject_bundle();
    assert!(bundle.contains("__SDH_IS_STEAM_CLIENT__"));
    assert!(bundle.contains("SDHShared"));
    assert!(bundle.contains("sdh-steam-root"));
}

#[test]
fn test_free_port_allocator_log_conflict_parser_and_desktop_patcher() {
    // Occupy an ephemeral port and verify is_loopback_port_free rejects it while find_free_loopback_port picks a free one
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_port = occupied.local_addr().unwrap().port();
    assert!(!is_loopback_port_free(busy_port));
    let picked = find_free_loopback_port(busy_port);
    assert_ne!(picked, busy_port);
    assert_ne!(picked, 8080);
    assert!(is_loopback_port_free(picked));

    // Real Steam webhelper.txt + cef_log.txt port conflict detection
    let wh_log = "[2026-12-29 00:15:23] Startup - webhelper launched pid: 2553520 commandline: ./steamwebhelper --remote-debugging-address=127.0.0.1 --remote-debugging-port=8080 --enable-smooth-scrolling\r\n";
    let cef_log = "[2553520:2553520:1229/001523.137470:WARNING:chrome_main_delegate.cc(748)] This is Chrome version 126.0.6478.183\n\
                   [2553520:2553582:1229/001523.882125:ERROR:socket_posix.cc(147)] bind() failed: Address already in use (98)\n";
    let diag = parse_steam_cef_log_tails(wh_log, cef_log);
    assert_eq!(diag.webhelper_pid, Some(2553520));
    assert_eq!(diag.launched_debug_port, Some(8080));
    assert!(diag.port_conflict_in_log);

    // Desktop launcher patching (Bazzite, env wrapper, Flatpak) + idempotency + clean unpatch
    let sample_desktop = "[Desktop Entry]\nName=Steam\nExec=/usr/bin/bazzite-steam %U\n\n[Desktop Action Store]\nExec=/usr/bin/bazzite-steam steam://store\n[Desktop Action Flatpak]\nExec=/usr/bin/flatpak run --branch=stable com.valvesoftware.Steam %U\n";
    let patched1 = patch_desktop_entry_content(sample_desktop, 28765, true);
    assert!(patched1.contains(SDH_DESKTOP_MARKER));
    assert!(patched1
        .contains("Exec=/usr/bin/bazzite-steam -cef-enable-debugging -devtools-port 28765 %U"));
    assert!(patched1.contains(
        "Exec=/usr/bin/bazzite-steam -cef-enable-debugging -devtools-port 28765 steam://store"
    ));
    assert!(patched1.contains("Exec=/usr/bin/flatpak run --branch=stable com.valvesoftware.Steam -cef-enable-debugging -devtools-port 28765 %U"));
    assert_eq!(extract_devtools_port_from_desktop(&patched1), Some(28765));

    // Re-patching with a new port replaces cleanly without duplicating flags
    let patched2 = patch_desktop_entry_content(&patched1, 28770, true);
    assert_eq!(extract_devtools_port_from_desktop(&patched2), Some(28770));
    assert!(!patched2.contains("28765"));
    assert_eq!(patched2.matches("-cef-enable-debugging").count(), 3);

    // Unpatching restores original Exec commands
    let unpatched = unpatch_desktop_entry_content(&patched2);
    assert!(!unpatched.contains(SDH_DESKTOP_MARKER));
    assert!(!unpatched.contains("-devtools-port"));
    assert!(unpatched.contains("Exec=/usr/bin/bazzite-steam %U"));
}

#[tokio::test]
async fn test_steam_client_settings_rest_api() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("test.db")).unwrap();
    let app = build_router(db, ["127.0.0.1".to_string()]);

    let get_req = Request::builder()
        .method(Method::GET)
        .uri("/api/settings/steam-client")
        .header("host", "127.0.0.1")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(get_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["enabled"], false);
    assert_eq!(data["cdp_port"], DEFAULT_STEAM_CDP_PORT);
    assert_eq!(data["auto_search_fast"], false);

    let post_req = Request::builder()
        .method(Method::POST)
        .uri("/api/settings/steam-client")
        .header("host", "127.0.0.1")
        .header("x-sdh-client", "1")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "enabled": true,
                "cdp_port": 19222,
                "auto_search_fast": true
            })
            .to_string(),
        ))
        .unwrap();
    let resp2 = app.oneshot(post_req).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let bytes2 = resp2.into_body().collect().await.unwrap().to_bytes();
    let data2: Value = serde_json::from_slice(&bytes2).unwrap();
    assert_eq!(data2["enabled"], true);
    assert_eq!(data2["cdp_port"], 19222);
    assert_eq!(data2["auto_search_fast"], true);
}

// Minimal server-side WebSocket helpers for the mock Steam CEF debugger
async fn read_client_masked_text_frame(stream: &mut TcpStream) -> Option<String> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr).await.ok()?;
    let opcode = hdr[0] & 0x0F;
    if opcode == 0x8 {
        return None;
    }
    let masked = (hdr[1] & 0x80) != 0;
    assert!(masked, "RFC 6455 requires client frames to be masked");
    let len7 = (hdr[1] & 0x7F) as usize;
    let len = if len7 == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext).await.ok()?;
        u16::from_be_bytes(ext) as usize
    } else if len7 == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext).await.ok()?;
        u64::from_be_bytes(ext) as usize
    } else {
        len7
    };
    let mut mask = [0u8; 4];
    stream.read_exact(&mut mask).await.ok()?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await.ok()?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    String::from_utf8(payload).ok()
}

async fn write_server_unmasked_text_frame(stream: &mut TcpStream, text: &str) {
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(10 + bytes.len());
    frame.push(0x81);
    if bytes.len() <= 125 {
        frame.push(bytes.len() as u8);
    } else {
        frame.push(126);
        frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    stream.write_all(&frame).await.unwrap();
    stream.flush().await.unwrap();
}

#[tokio::test]
async fn test_end_to_end_mock_steam_cef_isolated_world_and_rpc_bridge() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cdp_port = listener.local_addr().unwrap().port();
    let (eval_tx, mut eval_rx) = mpsc::unbounded_channel::<String>();

    // Spawn mock Steam CEF debugger server (`/json/version`, `/json/list`, and `/devtools/page/store1`)
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let eval_tx = eval_tx.clone();
            tokio::spawn(async move {
                let mut req_buf = Vec::new();
                loop {
                    let mut tmp = [0u8; 1024];
                    let Ok(n) = sock.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    req_buf.extend_from_slice(&tmp[..n]);
                    if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let req_str = String::from_utf8_lossy(&req_buf);
                let first_line = req_str.lines().next().unwrap_or("");

                if first_line.starts_with("GET /json/version ") {
                    let body = json!({ "Browser": "Chrome/126.0.6478.183" }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    return;
                }

                if first_line.starts_with("GET /json/list ") {
                    let body = json!([
                        {
                            "id": "steamui_shell",
                            "type": "page",
                            "title": "Steam",
                            "url": "https://steamloopback.host/index.html",
                            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{cdp_port}/devtools/page/steamui_shell")
                        },
                        {
                            "id": "store1",
                            "type": "page",
                            "title": "Cyberpunk 2077 on Steam",
                            "url": "https://store.steampowered.com/app/1091500/Cyberpunk_2077/",
                            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{cdp_port}/devtools/page/store1")
                        }
                    ])
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    return;
                }

                if first_line.starts_with("GET /devtools/page/store1 ") {
                    let mut sec_key = "";
                    for line in req_str.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                                sec_key = v.trim();
                            }
                        }
                    }
                    let accept = compute_ws_accept(sec_key);
                    let upgrade = format!(
                        "HTTP/1.1 101 Switching Protocols\r\n\
                         Upgrade: websocket\r\n\
                         Connection: Upgrade\r\n\
                         Sec-WebSocket-Accept: {accept}\r\n\r\n"
                    );
                    sock.write_all(upgrade.as_bytes()).await.unwrap();
                    sock.flush().await.unwrap();

                    let mut injected = false;
                    while let Some(msg_txt) = read_client_masked_text_frame(&mut sock).await {
                        let cmd: Value = serde_json::from_str(&msg_txt).unwrap();
                        let id = cmd["id"].as_u64().unwrap();
                        let method = cmd["method"].as_str().unwrap_or("");
                        match method {
                            "Page.enable" | "Runtime.enable" => {
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({ "id": id, "result": {} }).to_string(),
                                )
                                .await;
                            }
                            "Page.getFrameTree" => {
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({
                                        "id": id,
                                        "result": {
                                            "frameTree": {
                                                "frame": {
                                                    "id": "MAIN_FRAME_1",
                                                    "loaderId": "LOADER_1",
                                                    "url": "https://store.steampowered.com/app/1091500/Cyberpunk_2077/"
                                                }
                                            }
                                        }
                                    })
                                    .to_string(),
                                )
                                .await;
                            }
                            "Page.createIsolatedWorld" => {
                                assert_eq!(cmd["params"]["worldName"], ISOLATED_WORLD_NAME);
                                assert_eq!(cmd["params"]["grantUniveralAccess"], false);
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({ "id": id, "result": { "executionContextId": 77 } })
                                        .to_string(),
                                )
                                .await;
                            }
                            "Runtime.addBinding" => {
                                assert_eq!(cmd["params"]["name"], CDP_BINDING_NAME);
                                assert_eq!(cmd["params"]["executionContextId"], 77);
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({ "id": id, "result": {} }).to_string(),
                                )
                                .await;
                            }
                            "Runtime.evaluate" => {
                                let expr = cmd["params"]["expression"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({ "id": id, "result": { "result": { "type": "undefined" } } })
                                        .to_string(),
                                )
                                .await;
                                let _ = eval_tx.send(expr.clone());

                                if !injected && expr.contains("__SDH_IS_STEAM_CLIENT__") {
                                    injected = true;
                                    // Simulate isolated world calling SDH_ADD_WISHLIST then SDH_LOOKUP
                                    let wl_call = json!({
                                        "method": "Runtime.bindingCalled",
                                        "params": {
                                            "name": CDP_BINDING_NAME,
                                            "executionContextId": 77,
                                            "payload": json!({
                                                "reqId": "req_wl_1",
                                                "msg": {
                                                    "type": "SDH_ADD_WISHLIST",
                                                    "appId": 1091500,
                                                    "query": "Cyberpunk 2077"
                                                }
                                            }).to_string()
                                        }
                                    });
                                    write_server_unmasked_text_frame(
                                        &mut sock,
                                        &wl_call.to_string(),
                                    )
                                    .await;
                                } else if expr.contains("req_wl_1") {
                                    let lookup_call = json!({
                                        "method": "Runtime.bindingCalled",
                                        "params": {
                                            "name": CDP_BINDING_NAME,
                                            "executionContextId": 77,
                                            "payload": json!({
                                                "reqId": "req_lk_2",
                                                "msg": {
                                                    "type": "SDH_LOOKUP",
                                                    "appId": 1091500,
                                                    "query": "Cyberpunk 2077"
                                                }
                                            }).to_string()
                                        }
                                    });
                                    write_server_unmasked_text_frame(
                                        &mut sock,
                                        &lookup_call.to_string(),
                                    )
                                    .await;
                                }
                            }
                            _ => {
                                write_server_unmasked_text_frame(
                                    &mut sock,
                                    &json!({ "id": id, "result": {} }).to_string(),
                                )
                                .await;
                            }
                        }
                    }
                }
            });
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(tmp.path().join("cdp_e2e.db")).unwrap();
    db.update_steam_client_settings(Some(true), Some(cdp_port), Some(false))
        .unwrap();

    let bridge = SteamClientBridge::new(db.clone());
    bridge.set_app_port(8765);
    let _app = build_router_with_bridge(
        db.clone(),
        ["127.0.0.1".to_string()],
        UpdateChecker::new(APP_VERSION),
        bridge.clone(),
        true,
    );

    // Wait for bundle injection, wishlist reply, and lookup reply
    let mut got_bundle = false;
    let mut got_wl_reply = false;
    let mut got_lookup_reply = false;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline
        && !(got_bundle && got_wl_reply && got_lookup_reply)
    {
        if let Ok(Some(expr)) =
            tokio::time::timeout(Duration::from_millis(500), eval_rx.recv()).await
        {
            if expr.contains("__SDH_IS_STEAM_CLIENT__") {
                got_bundle = true;
            }
            if expr.contains("req_wl_1") && expr.contains("\"ok\":true") {
                got_wl_reply = true;
            }
            if expr.contains("req_lk_2") && expr.contains("\"in_wishlist\":true") {
                got_lookup_reply = true;
            }
        }
    }

    assert!(
        got_bundle,
        "Expected full SDH bundle injection in isolated world"
    );
    assert!(
        got_wl_reply,
        "Expected SDH_ADD_WISHLIST response via __sdh_cdp_recv"
    );
    assert!(
        got_lookup_reply,
        "Expected SDH_LOOKUP response with in_wishlist=true"
    );

    let status = bridge.runtime_status().await;
    assert!(status.cdp_reachable);
    assert_eq!(status.attached_tabs, 1);
    assert_eq!(
        status.last_injected_app.as_deref(),
        Some("Cyberpunk 2077 (AppID 1091500)")
    );
    assert_eq!(db.list_wishlist().len(), 1);

    // Disable integration and verify clean DOM teardown
    db.update_steam_client_settings(Some(false), None, None)
        .unwrap();
    bridge.notify_config_changed();

    let teardown = tokio::time::timeout(Duration::from_secs(3), eval_rx.recv())
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    assert!(
        teardown.contains("sdh-steam-root"),
        "Expected clean #sdh-steam-root teardown on disable, got: {teardown}"
    );
}
