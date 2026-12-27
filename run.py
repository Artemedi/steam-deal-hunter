from __future__ import annotations

import argparse
import asyncio
import os
import re
import sys
import tempfile
import threading
import webbrowser
from pathlib import Path

import certifi
import httpx
import uvicorn

# Ensure src/ is importable when running from source without editable install
_SRC_DIR = Path(__file__).resolve().parent / "src"
if not getattr(sys, "frozen", False) and _SRC_DIR.exists() and str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

from deal_hunter.app import DEFAULT_DB_PATH, STATIC_DIR, create_app
from deal_hunter.logging_setup import DEFAULT_LOG_DIR, close_file_logging, setup_logging


async def _run_self_test(host: str, port: int) -> int:
    ca_path = Path(certifi.where())
    if not ca_path.exists():
        raise RuntimeError(f"certifi CA bundle missing: {ca_path}")
    index_path = STATIC_DIR / "index.html"
    if not index_path.exists():
        raise RuntimeError(f"Static UI missing: {index_path}")

    with tempfile.TemporaryDirectory(prefix="sdh_selftest_") as tmp_dir:
        tmp_db = Path(tmp_dir) / "selftest.db"
        tmp_log = Path(tmp_dir) / "log"
        setup_logging(log_dir=tmp_log, attach_uvicorn=False)
        try:
            app = create_app(db_path=tmp_db, allowed_hosts={host})
            cfg = uvicorn.Config(app, host=host, port=port, log_level="warning")
            cfg.load()

            transport = httpx.ASGITransport(app=app)
            async with httpx.AsyncClient(transport=transport, base_url="http://test") as client:
                r_index = await client.get("/")
                if r_index.status_code != 200 or "Steam Deal Hunter" not in r_index.text:
                    raise RuntimeError(f"GET / failed: status={r_index.status_code}")

                # Verify Vite compiled JS/CSS assets referenced by index.html exist and return 200
                asset_urls = re.findall(r"""(?:src|href)=["'](/static/[^"']+)["']""", r_index.text)
                if not asset_urls:
                    raise RuntimeError("No /static/ assets referenced in index.html")
                for asset_url in asset_urls:
                    r_asset = await client.get(asset_url)
                    if r_asset.status_code != 200 or not r_asset.content:
                        raise RuntimeError(f"Static asset check failed for {asset_url}: status={r_asset.status_code}")

                r_boot = await client.get("/api/bootstrap")
                if r_boot.status_code != 200:
                    raise RuntimeError(f"GET /api/bootstrap failed: status={r_boot.status_code}")
                boot = r_boot.json()
                accounts = boot.get("accounts") or []
                stores = boot.get("stores") or []
                if len(accounts) < 3:
                    raise RuntimeError(f"Expected >= 3 seeded accounts, got {len(accounts)}")
                if len(stores) < 6:
                    raise RuntimeError(f"Expected >= 6 seeded stores, got {len(stores)}")

            if not tmp_db.exists():
                raise RuntimeError("Temporary SQLite DB was not created during self-test")
            if not list(tmp_log.glob("*.log")):
                raise RuntimeError("Daily log file was not created during self-test")
        finally:
            close_file_logging()

    DEFAULT_DB_PATH.parent.mkdir(parents=True, exist_ok=True)
    print(
        f"SELF_TEST_OK | db={DEFAULT_DB_PATH} | assets={len(asset_urls)} | accounts={len(accounts)} | stores={len(stores)} | ca={ca_path.name}",
        flush=True,
    )
    return 0


def main() -> None:
    parser = argparse.ArgumentParser(description="Steam Deal Hunter local web service.")
    parser.add_argument("--host", default="127.0.0.1", help="Bind host (default: 127.0.0.1)")
    parser.add_argument("--port", type=int, default=8765, help="Bind port (default: 8765)")
    parser.add_argument("--open", dest="open_browser", action="store_true", help="Open browser automatically")
    parser.add_argument("--no-open", dest="no_open", action="store_true", help="Do not open browser automatically")
    parser.add_argument("--reload", action="store_true", help="Enable auto-reload for development")
    parser.add_argument("--self-test", action="store_true", help="Run in-process smoke test and exit")
    args = parser.parse_args()
    port_explicit = any(a == "--port" or a.startswith("--port=") for a in sys.argv[1:])

    if args.self_test:
        raise SystemExit(asyncio.run(_run_self_test(args.host, args.port)))

    import socket as _socket

    bound_port = args.port
    if not port_explicit:
        for candidate in range(args.port, min(args.port + 21, 65536)):
            af = _socket.AF_INET6 if ":" in args.host else _socket.AF_INET
            with _socket.socket(af, _socket.SOCK_STREAM) as probe:
                try:
                    probe.bind((args.host.strip("[]"), candidate))
                    bound_port = candidate
                    break
                except OSError:
                    continue

    is_frozen = getattr(sys, "frozen", False)
    should_open = (args.open_browser or is_frozen) and not args.no_open

    log_dir = setup_logging(DEFAULT_LOG_DIR, attach_uvicorn=True)
    import logging as _logging

    if bound_port != args.port:
        warn_msg = f"Внимание: порт {args.port} уже занят — выбран свободный порт {bound_port}."
        _logging.getLogger("deal_hunter.startup").warning(warn_msg)
        print(warn_msg, flush=True)

    _logging.getLogger("deal_hunter.startup").info(
        "Starting Steam Deal Hunter on http://%s:%s | db=%s | log_dir=%s",
        args.host,
        bound_port,
        DEFAULT_DB_PATH,
        log_dir,
    )

    browser_host = "127.0.0.1" if args.host in ("0.0.0.0", "::", "[::]") else args.host
    url = f"http://{browser_host}:{bound_port}"
    print(f"Steam Deal Hunter running at http://{args.host}:{bound_port}", flush=True)
    print(f"Database path: {DEFAULT_DB_PATH}", flush=True)
    print(f"Log directory: {log_dir}", flush=True)

    if should_open:
        t = threading.Timer(1.2, lambda: webbrowser.open(url))
        t.daemon = True
        t.start()

    allowed = {"*"} if args.host in ("0.0.0.0", "::", "[::]") else {args.host.strip("[]")}
    if args.reload and not is_frozen:
        existing_py = os.environ.get("PYTHONPATH", "")
        os.environ["PYTHONPATH"] = f"{_SRC_DIR}{os.pathsep}{existing_py}" if existing_py else str(_SRC_DIR)
        os.environ["SDH_ALLOWED_HOSTS"] = ",".join(sorted(allowed))
        uvicorn.run(
            "deal_hunter.app:create_app",
            factory=True,
            host=args.host,
            port=bound_port,
            reload=True,
            reload_dirs=[str(_SRC_DIR)],
            log_level="info",
        )
    else:
        app = create_app(allowed_hosts=allowed, enable_update_checker=True)
        uvicorn.run(
            app,
            host=args.host,
            port=bound_port,
            log_level="info",
        )


if __name__ == "__main__":
    main()
