from __future__ import annotations

import logging
import os
import sys
from datetime import datetime, timedelta
from pathlib import Path
from typing import Callable

PACKAGE_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = PACKAGE_DIR.parent.parent


def resolve_default_log_dir() -> Path:
    env_dir = os.environ.get("DEAL_HUNTER_LOG_DIR", "").strip()
    if env_dir:
        return Path(env_dir).resolve()
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent / "log"
    if "site-packages" in PACKAGE_DIR.parts:
        return Path.cwd().resolve() / "log"
    return PROJECT_ROOT / "log"


DEFAULT_LOG_DIR = resolve_default_log_dir()
LOG_FORMAT = "%(asctime)s | %(levelname)-7s | %(name)s | %(message)s"
LOG_DATEFMT = "%Y-%m-%d %H:%M:%S"


class DailyDateFileHandler(logging.Handler):
    """Thread-safe daily log handler writing to `<log_dir>/YYYY-MM-DD.log`.

    Automatically opens a new date-stamped file when local date rolls over past midnight
    without renaming open files (avoids Windows file-lock errors).
    """

    def __init__(
        self,
        log_dir: Path,
        encoding: str = "utf-8",
        now_fn: Callable[[], datetime] | None = None,
        retention_days: int = 14,
    ) -> None:
        super().__init__()
        self.log_dir = Path(log_dir)
        self.encoding = encoding
        self._now_fn = now_fn or datetime.now
        self.retention_days = max(1, int(retention_days))
        self._current_date: str | None = None
        self._stream = None
        self.log_dir.mkdir(parents=True, exist_ok=True)

    @property
    def current_file(self) -> Path | None:
        if not self._current_date:
            return None
        return self.log_dir / f"{self._current_date}.log"

    def _prune_old_logs(self, today_dt: datetime) -> None:
        cutoff = (today_dt - timedelta(days=self.retention_days)).strftime("%Y-%m-%d")
        for p in self.log_dir.glob("????-??-??.log"):
            stem = p.stem
            if stem < cutoff:
                try:
                    p.unlink()
                except Exception:
                    pass

    def _ensure_stream(self) -> None:
        now_dt = self._now_fn()
        today = now_dt.strftime("%Y-%m-%d")
        if self._stream is not None and self._current_date == today:
            return
        if self._stream is not None:
            try:
                self._stream.flush()
                self._stream.close()
            except Exception:
                pass
            self._stream = None
        self.log_dir.mkdir(parents=True, exist_ok=True)
        path = self.log_dir / f"{today}.log"
        self._stream = open(path, mode="a", encoding=self.encoding)
        self._current_date = today
        self._prune_old_logs(now_dt)

    def emit(self, record: logging.LogRecord) -> None:
        try:
            msg = self.format(record)
            self.acquire()
            try:
                self._ensure_stream()
                if self._stream is not None:
                    self._stream.write(msg + "\n")
                    self._stream.flush()
            finally:
                self.release()
        except Exception:
            self.handleError(record)

    def flush(self) -> None:
        self.acquire()
        try:
            if self._stream is not None:
                self._stream.flush()
        finally:
            self.release()

    def close(self) -> None:
        self.acquire()
        try:
            if self._stream is not None:
                try:
                    self._stream.flush()
                    self._stream.close()
                except Exception:
                    pass
                self._stream = None
            self._current_date = None
        finally:
            self.release()
        super().close()


def setup_logging(
    log_dir: Path | None = None,
    file_level: int = logging.DEBUG,
    attach_uvicorn: bool = True,
    retention_days: int = 14,
) -> Path:
    """Configure daily file logging for `deal_hunter` (and optionally uvicorn).

    Idempotent: re-calling with the same or a new `log_dir` replaces any previous
    DailyDateFileHandler instead of duplicating log lines.
    """
    target_dir = Path(log_dir) if log_dir is not None else resolve_default_log_dir()
    target_dir.mkdir(parents=True, exist_ok=True)

    handler = DailyDateFileHandler(target_dir, retention_days=retention_days)
    handler.setLevel(file_level)
    handler.setFormatter(logging.Formatter(LOG_FORMAT, datefmt=LOG_DATEFMT))

    target_loggers = ["deal_hunter"]
    if attach_uvicorn:
        target_loggers.extend(["uvicorn.error", "uvicorn.access"])

    for name in target_loggers:
        lgr = logging.getLogger(name)
        for existing in list(lgr.handlers):
            if isinstance(existing, DailyDateFileHandler):
                lgr.removeHandler(existing)
                existing.close()
        lgr.addHandler(handler)
        if name == "deal_hunter":
            lgr.setLevel(logging.DEBUG)
            lgr.propagate = False

    return target_dir


def ensure_uvicorn_file_logging() -> None:
    """Re-attach the active DailyDateFileHandler to uvicorn loggers after dictConfig resets them."""
    dh = logging.getLogger("deal_hunter")
    handler = next((h for h in dh.handlers if isinstance(h, DailyDateFileHandler)), None)
    if handler is None:
        return
    for name in ("uvicorn.error", "uvicorn.access"):
        lgr = logging.getLogger(name)
        if handler not in lgr.handlers:
            for existing in list(lgr.handlers):
                if isinstance(existing, DailyDateFileHandler):
                    lgr.removeHandler(existing)
            lgr.addHandler(handler)


def close_file_logging() -> None:
    """Detach and close all DailyDateFileHandler instances (useful for tests/self-test cleanup)."""
    for name in ("deal_hunter", "uvicorn.error", "uvicorn.access"):
        lgr = logging.getLogger(name)
        for existing in list(lgr.handlers):
            if isinstance(existing, DailyDateFileHandler):
                lgr.removeHandler(existing)
                existing.close()
