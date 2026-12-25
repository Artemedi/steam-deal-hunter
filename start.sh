#!/usr/bin/env bash
set -euo pipefail
unset PYTHONHOME PYTHONPATH
cd "$(dirname "$0")"

echo "Starting Steam Deal Hunter..."

if [ -x "./steam-deal-hunter" ]; then
  echo "Using standalone Rust binary: ./steam-deal-hunter"
  exec ./steam-deal-hunter --host 127.0.0.1 --port 8765 --open "$@"
fi

if [ -x "./target/release/steam-deal-hunter" ]; then
  echo "Using compiled Rust binary: ./target/release/steam-deal-hunter"
  exec ./target/release/steam-deal-hunter --host 127.0.0.1 --port 8765 --open "$@"
fi

echo "Rust binary not found; falling back to Python backend..."

if command -v uv >/dev/null 2>&1; then
  exec uv run python run.py --host 127.0.0.1 --port 8765 --open "$@"
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "[ERROR] Neither steam-deal-hunter nor uv/python3 (3.11+) found." >&2
  echo "Download a native binary from GitHub Releases, or install Python 3.11+ / uv." >&2
  exit 1
fi

if [ ! -f ".venv/.installed" ]; then
  if [ ! -x ".venv/bin/python" ]; then
    echo "Creating virtual environment (.venv)..."
    python3 -m venv .venv
  fi
  echo "Installing dependencies..."
  .venv/bin/python -m pip install --upgrade pip
  .venv/bin/python -m pip install -e .
  touch .venv/.installed
fi

exec .venv/bin/python run.py --host 127.0.0.1 --port 8765 --open "$@"
