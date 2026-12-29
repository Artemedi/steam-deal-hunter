#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

echo "Starting Steam Deal Hunter..."

if [ -x "./steam-deal-hunter" ]; then
  echo "Using standalone Rust binary: ./steam-deal-hunter"
  exec ./steam-deal-hunter --host 127.0.0.1 --open "$@"
fi

if [ -x "./target/release/steam-deal-hunter" ]; then
  echo "Using compiled Rust binary: ./target/release/steam-deal-hunter"
  exec ./target/release/steam-deal-hunter --host 127.0.0.1 --open "$@"
fi

if command -v cargo >/dev/null 2>&1; then
  echo "Rust binary not found; building release binary with cargo..."
  cargo build --release
  exec ./target/release/steam-deal-hunter --host 127.0.0.1 --open "$@"
fi

echo "[ERROR] steam-deal-hunter binary not found and cargo is not installed." >&2
echo "Download a prebuilt binary from https://github.com/Artemedi/steam-deal-hunter/releases/latest or install Rust (https://rustup.rs)." >&2
exit 1
