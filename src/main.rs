//! Entrypoint binary for the standalone Steam Deal Hunter Safe Rust web service.

#![forbid(unsafe_code)]

use std::time::Duration;

use steam_deal_hunter::api::{allowed_hosts_for_bind, build_router_with_bridge, APP_VERSION};
use steam_deal_hunter::cli::{
    bind_listener_with_fallback, parse_args, resolve_default_db_path, run_bench_kernel,
    run_parity_json, run_self_test,
};
use steam_deal_hunter::db::Database;
use steam_deal_hunter::logging::{log_msg, setup_logging, LogLevel};
use steam_deal_hunter::steam_client::SteamClientBridge;
use steam_deal_hunter::updater::UpdateChecker;

fn open_browser_async(url: String) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", &url])
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
        }
    });
}

#[tokio::main]
async fn main() {
    let raw_args: Vec<String> = std::env::args().collect();
    let args = parse_args(&raw_args);

    if args.self_test {
        match run_self_test(&args.host).await {
            Ok(msg) => {
                println!("{msg}");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("SELF_TEST_FAILED: {e}");
                std::process::exit(1);
            }
        }
    }

    if args.bench_kernel {
        println!("{}", run_bench_kernel(&args.bench_mode, args.bench_iters));
        return;
    }

    if args.parity_json {
        if let Err(e) = run_parity_json() {
            eprintln!("PARITY_ERROR: {e}");
            std::process::exit(1);
        }
        return;
    }

    let log_dir = setup_logging(None, 14);
    let db_path = resolve_default_db_path();
    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            log_msg(
                LogLevel::Error,
                "deal_hunter.startup",
                &format!(
                    "Failed to initialize SQLite database ({}): {e}",
                    db_path.display()
                ),
            );
            eprintln!("Ошибка инициализации БД ({}): {e}", db_path.display());
            std::process::exit(1);
        }
    };

    let updater = UpdateChecker::new(APP_VERSION);
    updater.spawn_background_loop();
    let steam_bridge = SteamClientBridge::new(db.clone());
    let app = build_router_with_bridge(
        db,
        allowed_hosts_for_bind(&args.host),
        updater,
        steam_bridge.clone(),
        true,
    );
    let (listener, bound_port, used_fallback) =
        match bind_listener_with_fallback(&args.host, args.port, args.port_explicit).await {
            Ok(bound) => bound,
            Err(msg) => {
                log_msg(LogLevel::Error, "deal_hunter.startup", &msg);
                eprintln!("Ошибка запуска сервера: {msg}");
                std::process::exit(1);
            }
        };
    steam_bridge.set_app_port(bound_port);

    if used_fallback {
        let warn = format!(
            "Внимание: порт {} уже занят другим процессом — выбран свободный порт {bound_port}.",
            args.port
        );
        log_msg(LogLevel::Warning, "deal_hunter.startup", &warn);
        println!("{warn}");
    }

    let url_host = if args.host.contains(':') && !args.host.starts_with('[') {
        format!("[{}]", args.host)
    } else {
        args.host.clone()
    };

    log_msg(
        LogLevel::Info,
        "deal_hunter.startup",
        &format!(
            "Starting Steam Deal Hunter (Rust) on http://{url_host}:{bound_port} | db={} | log_dir={}",
            db_path.display(),
            log_dir.display()
        ),
    );
    println!("Steam Deal Hunter running at http://{url_host}:{bound_port}");
    println!("Database path: {}", db_path.display());
    println!("Log directory: {}", log_dir.display());

    let browser_host = if matches!(args.host.as_str(), "0.0.0.0" | "::" | "[::]") {
        "127.0.0.1".to_string()
    } else if args.host.contains(':') && !args.host.starts_with('[') {
        format!("[{}]", args.host)
    } else {
        args.host.clone()
    };
    let should_open = (args.open_browser || raw_args.len() == 1) && !args.no_open;
    if should_open {
        open_browser_async(format!("http://{browser_host}:{bound_port}"));
    }

    if let Err(e) = axum::serve(listener, app).await {
        log_msg(
            LogLevel::Error,
            "deal_hunter.startup",
            &format!("HTTP server error: {e}"),
        );
        eprintln!("Ошибка HTTP-сервера: {e}");
        std::process::exit(1);
    }
}
