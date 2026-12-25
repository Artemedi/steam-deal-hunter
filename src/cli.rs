//! CLI argument parsing and `--self-test` smoke check (re-exports bench/parity runners).

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use regex::Regex;
use serde_json::Value;
use tower::ServiceExt;

use crate::api::{allowed_hosts_for_bind, build_router, APP_VERSION};
pub use crate::bench_parity::{run_bench_kernel, run_parity_json};
use crate::db::Database;
use crate::logging::{close_file_logging, setup_logging};

/// Parsed command-line options.
pub struct CliArgs {
    pub host: String,
    pub port: u16,
    pub port_explicit: bool,
    pub open_browser: bool,
    pub no_open: bool,
    pub self_test: bool,
    pub bench_kernel: bool,
    pub bench_mode: String,
    pub bench_iters: usize,
    pub parity_json: bool,
}

/// Zero-dependency CLI parser matching Python `run.py` flags.
pub fn parse_args(args: &[String]) -> CliArgs {
    let mut out = CliArgs {
        host: "127.0.0.1".into(),
        port: 8765,
        port_explicit: false,
        open_browser: false,
        no_open: false,
        self_test: false,
        bench_kernel: false,
        bench_mode: "soa".into(),
        bench_iters: 200,
        parity_json: false,
    };
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--host" if i + 1 < args.len() => {
                out.host = args[i + 1].clone();
                i += 1;
            }
            "--port" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse::<u16>() {
                    out.port = p;
                    out.port_explicit = true;
                }
                i += 1;
            }
            "--open" => out.open_browser = true,
            "--no-open" => out.no_open = true,
            "--self-test" => out.self_test = true,
            "--bench-kernel" => out.bench_kernel = true,
            "--mode" if i + 1 < args.len() => {
                out.bench_mode = args[i + 1].clone();
                i += 1;
            }
            "--iters" if i + 1 < args.len() => {
                if let Ok(n) = args[i + 1].parse::<usize>() {
                    out.bench_iters = n.max(1);
                }
                i += 1;
            }
            "--parity-json" => out.parity_json = true,
            _ => {}
        }
        i += 1;
    }
    out
}

/// Bind a TCP listener on `(host, requested_port)`.
/// When `!port_explicit` and `requested_port` fails with `ErrorKind::AddrInUse`,
/// sequentially probes up to 20 fallback ports (`requested_port + 1 ..= requested_port + 20`).
/// Returns `(listener, bound_port, used_fallback)`.
pub async fn bind_listener_with_fallback(
    host: &str,
    requested_port: u16,
    port_explicit: bool,
) -> Result<(tokio::net::TcpListener, u16, bool), String> {
    let bind_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);

    match tokio::net::TcpListener::bind((bind_host, requested_port)).await {
        Ok(listener) => Ok((listener, requested_port, false)),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            if !port_explicit {
                for offset in 1..=20u16 {
                    let Some(candidate) = requested_port.checked_add(offset) else {
                        break;
                    };
                    if let Ok(listener) =
                        tokio::net::TcpListener::bind((bind_host, candidate)).await
                    {
                        return Ok((listener, candidate, true));
                    }
                }
            }
            if port_explicit {
                Err(format!(
                    "Порт {requested_port} на {host} уже занят другим процессом (OS error 10048). Закройте предыдущий экземпляр или укажите другой порт: --port {}",
                    requested_port.saturating_add(1)
                ))
            } else {
                Err(format!(
                    "Порты {requested_port}..={} на {host} уже заняты другими процессами. Освободите порт или укажите свободный через --port <PORT>.",
                    requested_port.saturating_add(20)
                ))
            }
        }
        Err(err) => Err(format!(
            "Не удалось открыть TCP-сокет {host}:{requested_port}: {err}"
        )),
    }
}

/// Resolve the default SQLite DB path (`DEAL_HUNTER_DB_PATH`, `<cwd>/data/deal_hunter.db`, or `<exe_dir>/data/deal_hunter.db`).
pub fn resolve_default_db_path() -> PathBuf {
    if let Ok(v) = std::env::var("DEAL_HUNTER_DB_PATH") {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim());
        }
    }
    if std::path::Path::new("Cargo.toml").exists() {
        return std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("data")
            .join("deal_hunter.db");
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("data")
        .join("deal_hunter.db")
}

/// In-process smoke check matching Python `run.py --self-test`.
pub async fn run_self_test(host: &str) -> Result<String, String> {
    let tmp = tempfile::Builder::new()
        .prefix("sdh_rust_selftest_")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let db_path = tmp.path().join("selftest.db");
    let log_dir = tmp.path().join("log");
    setup_logging(Some(log_dir.clone()), 14);

    let db = Database::open(&db_path)?;
    let app = build_router(db, allowed_hosts_for_bind(host));

    let Ok(resp_idx) = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await;
    if resp_idx.status() != StatusCode::OK {
        close_file_logging();
        return Err(format!("GET / returned {}", resp_idx.status()));
    }
    let idx_bytes = resp_idx
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    let idx_text = String::from_utf8_lossy(&idx_bytes);
    if !idx_text.contains("Steam Deal Hunter") {
        close_file_logging();
        return Err("index.html missing 'Steam Deal Hunter'".into());
    }

    let asset_re = Regex::new(r#"(?:src|href)=["'](/static/[^"']+)["']"#).unwrap();
    let asset_urls: Vec<String> = asset_re
        .captures_iter(&idx_text)
        .map(|c| c[1].to_string())
        .collect();
    if asset_urls.is_empty() {
        close_file_logging();
        return Err("No /static/ assets found in index.html".into());
    }
    for url in &asset_urls {
        let Ok(ra) = app
            .clone()
            .oneshot(Request::builder().uri(url).body(Body::empty()).unwrap())
            .await;
        if ra.status() != StatusCode::OK {
            close_file_logging();
            return Err(format!("Asset {url} returned {}", ra.status()));
        }
    }

    let Ok(rb) = app
        .oneshot(
            Request::builder()
                .uri("/api/bootstrap")
                .header("host", "127.0.0.1:8765")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    if rb.status() != StatusCode::OK {
        close_file_logging();
        return Err(format!("GET /api/bootstrap returned {}", rb.status()));
    }
    let boot_bytes = rb
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    let boot: Value = serde_json::from_slice(&boot_bytes).map_err(|e| e.to_string())?;
    let acc_cnt = boot["accounts"].as_array().map(Vec::len).unwrap_or(0);
    let st_cnt = boot["stores"].as_array().map(Vec::len).unwrap_or(0);
    if boot["version"].as_str() != Some(APP_VERSION) || acc_cnt < 3 || st_cnt < 6 {
        close_file_logging();
        return Err(format!("Bootstrap invalid: acc={acc_cnt} st={st_cnt}"));
    }

    let has_log = std::fs::read_dir(&log_dir)
        .map(|it| {
            it.flatten()
                .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("log"))
        })
        .unwrap_or(false);
    close_file_logging();
    if !db_path.exists() || !has_log {
        return Err("DB or daily log missing after self-test".into());
    }
    Ok(format!(
        "SELF_TEST_OK | db={} | assets={} | accounts={acc_cnt} | stores={st_cnt} | tls=native-schannel",
        resolve_default_db_path().display(),
        asset_urls.len()
    ))
}
