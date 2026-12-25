from __future__ import annotations

import logging
from datetime import datetime
from pathlib import Path

import uvicorn

from deal_hunter.logging_setup import (
    DailyDateFileHandler,
    LOG_DATEFMT,
    LOG_FORMAT,
    close_file_logging,
    ensure_uvicorn_file_logging,
    setup_logging,
)


def test_daily_date_file_handler_rolls_over_at_midnight(tmp_path: Path):
    current = [datetime(2026, 12, 24, 23, 59, 58)]
    log_dir = tmp_path / "log"
    # Pre-create an expired log file older than 14 days
    log_dir.mkdir(parents=True, exist_ok=True)
    old_file = log_dir / "2026-12-01.log"
    old_file.write_text("old", encoding="utf-8")

    handler = DailyDateFileHandler(log_dir, now_fn=lambda: current[0], retention_days=14)
    handler.setFormatter(logging.Formatter(LOG_FORMAT, datefmt=LOG_DATEFMT))

    lgr = logging.getLogger("deal_hunter.test_rollover")
    lgr.setLevel(logging.DEBUG)
    lgr.propagate = False
    lgr.handlers.clear()
    lgr.addHandler(handler)

    try:
        lgr.debug("Отладка до полуночи: тест кириллицы")
        lgr.warning("Предупреждение до полуночи")

        # Advance past midnight to next day
        current[0] = datetime(2026, 12, 25, 0, 0, 2)
        lgr.error("Ошибка после полуночи")
    finally:
        lgr.removeHandler(handler)
        handler.close()

    day1 = log_dir / "2026-12-24.log"
    day2 = log_dir / "2026-12-25.log"
    assert day1.is_file()
    assert day2.is_file()
    assert not old_file.exists()

    text1 = day1.read_text(encoding="utf-8")
    text2 = day2.read_text(encoding="utf-8")
    assert "Отладка до полуночи: тест кириллицы" in text1
    assert "Предупреждение до полуночи" in text1
    assert "Ошибка после полуночи" not in text1
    assert "Ошибка после полуночи" in text2
    assert "Отладка до полуночи" not in text2


def test_setup_logging_is_idempotent_and_writes_debug(tmp_path: Path):
    log_dir = tmp_path / "log"
    try:
        setup_logging(log_dir=log_dir, attach_uvicorn=False)
        setup_logging(log_dir=log_dir, attach_uvicorn=False)

        root_dh = logging.getLogger("deal_hunter")
        daily_handlers = [h for h in root_dh.handlers if isinstance(h, DailyDateFileHandler)]
        assert len(daily_handlers) == 1

        logging.getLogger("deal_hunter.sub").debug("unique_debug_marker_123")
        files = list(log_dir.glob("*.log"))
        assert len(files) == 1
        content = files[0].read_text(encoding="utf-8")
        assert content.count("unique_debug_marker_123") == 1
    finally:
        close_file_logging()


def test_ensure_uvicorn_file_logging_survives_dictconfig(tmp_path: Path):
    log_dir = tmp_path / "log"
    try:
        setup_logging(log_dir=log_dir, attach_uvicorn=True)
        cfg = uvicorn.Config("deal_hunter.app:create_app", factory=True, log_level="info")
        cfg.configure_logging()
        # After dictConfig, uvicorn loggers were wiped; lifespan calls ensure_uvicorn_file_logging()
        ensure_uvicorn_file_logging()
        assert any(isinstance(h, DailyDateFileHandler) for h in logging.getLogger("uvicorn.error").handlers)
        assert any(isinstance(h, DailyDateFileHandler) for h in logging.getLogger("uvicorn.access").handlers)
        logging.getLogger("uvicorn.error").info("uvicorn_startup_marker_xyz")
        files = list(log_dir.glob("*.log"))
        assert len(files) == 1
        assert "uvicorn_startup_marker_xyz" in files[0].read_text(encoding="utf-8")
    finally:
        close_file_logging()
