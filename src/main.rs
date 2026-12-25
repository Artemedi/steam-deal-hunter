//! Entrypoint binary for the standalone Steam Deal Hunter Safe Rust web service.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::time::Duration;

use steam_deal_hunter::api::{allowed_hosts_for_bind, build_router};
use steam_deal_hunter::cli::{
    parse_args, resolve_default_db_path, run_bench_kernel, run_parity_json, run_self_test,
};
use steam_deal_hunter::db::Database;
use steam_deal_hunter::logging::{log_msg, setup_logging, LogLevel};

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
    let db = Database::open(&db_path).expect("failed to initialize SQLite database");

    log_msg(
        LogLevel::Info,
        "deal_hunter.startup",
        &format!(
            "Starting Steam Deal Hunter (Rust) on http://{}:{} | db={} | log_dir={}",
            args.host,
            args.port,
            db_path.display(),
            log_dir.display()
        ),
    );
    println!(
        "Steam Deal Hunter running at http://{}:{}",
        args.host, args.port
    );
    println!("Database path: {}", db_path.display());
    println!("Log directory: {}", log_dir.display());

    let browser_host = if matches!(args.host.as_str(), "0.0.0.0" | "::" | "[::]") {
        "127.0.0.1"
    } else {
        &args.host
    };
    let should_open = (args.open_browser || raw_args.len() == 1) && !args.no_open;
    if should_open {
        open_browser_async(format!("http://{browser_host}:{}", args.port));
    }

    let app = build_router(db, allowed_hosts_for_bind(&args.host));
    let bind_addr: SocketAddr = format!("{}:{}", args.host, args.port)
        .parse()
        .expect("invalid bind host:port");
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("failed to bind TCP listener");
    axum::serve(listener, app).await.expect("HTTP server error");
}
