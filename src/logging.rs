//! Thread-safe daily rotating file logger writing to `<log_dir>/YYYY-MM-DD.log`.
//!
//! Opens date-stamped files in append mode without renaming open handles so
//! Windows never hits sharing-violation errors on midnight rollover or cleanup.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{Local, NaiveDate, TimeZone};

/// Default number of calendar days to retain daily log files.
pub const DEFAULT_RETENTION_DAYS: i64 = 14;

/// Clock provider returning the current local calendar date.
pub type DateClock = Arc<dyn Fn() -> NaiveDate + Send + Sync>;

/// Log severity levels mirroring Python's `logging` module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG  ",
            Self::Info => "INFO   ",
            Self::Warning => "WARNING",
            Self::Error => "ERROR  ",
        }
    }
}

struct LoggerInner {
    log_dir: PathBuf,
    retention_days: i64,
    clock: DateClock,
    current_date: Option<NaiveDate>,
    file: Option<File>,
}

impl LoggerInner {
    fn ensure_file(&mut self) -> std::io::Result<(&mut File, NaiveDate)> {
        let today = (self.clock)();
        if self.current_date == Some(today) {
            if let Some(ref mut f) = self.file {
                return Ok((f, today));
            }
        }
        // Flush and drop previous handle before opening the new day's file.
        if let Some(mut prev) = self.file.take() {
            let _ = prev.flush();
        }
        fs::create_dir_all(&self.log_dir)?;
        let path = self
            .log_dir
            .join(format!("{}.log", today.format("%Y-%m-%d")));
        let f = OpenOptions::new().create(true).append(true).open(path)?;
        self.file = Some(f);
        self.current_date = Some(today);
        self.prune_old_logs(today);
        Ok((self.file.as_mut().unwrap(), today))
    }

    fn prune_old_logs(&self, today: NaiveDate) {
        let cutoff = today - chrono::Duration::days(self.retention_days.max(1));
        let cutoff_str = cutoff.format("%Y-%m-%d").to_string();
        let Ok(entries) = fs::read_dir(&self.log_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("log") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if is_date_stem(stem) && stem < cutoff_str.as_str() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn is_date_stem(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

/// Thread-safe handle to a daily rotating file logger.
#[derive(Clone)]
pub struct DailyDateLogger {
    inner: Arc<Mutex<LoggerInner>>,
}

impl DailyDateLogger {
    /// Create a new daily logger writing to `log_dir` with `retention_days`.
    pub fn new(log_dir: impl Into<PathBuf>, retention_days: i64) -> Self {
        Self::with_clock(
            log_dir,
            retention_days,
            Arc::new(|| Local::now().date_naive()),
        )
    }

    /// Create a daily logger with an injected clock (for deterministic tests).
    pub fn with_clock(log_dir: impl Into<PathBuf>, retention_days: i64, clock: DateClock) -> Self {
        let dir = log_dir.into();
        let _ = fs::create_dir_all(&dir);
        Self {
            inner: Arc::new(Mutex::new(LoggerInner {
                log_dir: dir,
                retention_days: retention_days.max(1),
                clock,
                current_date: None,
                file: None,
            })),
        }
    }

    /// Return the configured log directory.
    pub fn log_dir(&self) -> PathBuf {
        self.inner
            .lock()
            .map(|g| g.log_dir.clone())
            .unwrap_or_default()
    }

    /// Return the currently open log file path, if any.
    pub fn current_file(&self) -> Option<PathBuf> {
        let guard = self.inner.lock().ok()?;
        let date = guard.current_date?;
        Some(
            guard
                .log_dir
                .join(format!("{}.log", date.format("%Y-%m-%d"))),
        )
    }

    /// Append a formatted log record and flush immediately.
    pub fn log(&self, level: LogLevel, target: &str, message: &str) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        let Ok((file, date)) = guard.ensure_file() else {
            return;
        };
        let now = Local::now();
        let ts = if now.date_naive() == date {
            now.format("%Y-%m-%d %H:%M:%S").to_string()
        } else {
            let dt = Local
                .from_local_datetime(&date.and_time(now.time()))
                .single()
                .unwrap_or(now);
            dt.format("%Y-%m-%d %H:%M:%S").to_string()
        };
        let clean_msg = message.replace(['\r', '\n'], " ");
        let _ = writeln!(file, "{ts} | {} | {target} | {clean_msg}", level.as_str());
        let _ = file.flush();
    }

    /// Close and release the underlying file handle (important on Windows before temp-dir cleanup).
    pub fn close(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(mut f) = guard.file.take() {
                let _ = f.flush();
            }
            guard.current_date = None;
        }
    }
}

static GLOBAL_LOGGER: OnceLock<Mutex<Option<DailyDateLogger>>> = OnceLock::new();

fn global_slot() -> &'static Mutex<Option<DailyDateLogger>> {
    GLOBAL_LOGGER.get_or_init(|| Mutex::new(None))
}

/// Resolve the default log directory (`DEAL_HUNTER_LOG_DIR`, `<cwd>/log`, or `<exe_dir>/log`).
pub fn resolve_default_log_dir() -> PathBuf {
    if let Ok(val) = std::env::var("DEAL_HUNTER_LOG_DIR") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if Path::new("Cargo.toml").exists() {
        return std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("log");
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("log")
}

/// Initialize (or replace) the global daily file logger.
pub fn setup_logging(log_dir: Option<PathBuf>, retention_days: i64) -> PathBuf {
    let target = log_dir.unwrap_or_else(resolve_default_log_dir);
    let logger = DailyDateLogger::new(&target, retention_days);
    if let Ok(mut slot) = global_slot().lock() {
        if let Some(prev) = slot.take() {
            prev.close();
        }
        *slot = Some(logger);
    }
    target
}

/// Detach and close the global file logger.
pub fn close_file_logging() {
    if let Ok(mut slot) = global_slot().lock() {
        if let Some(prev) = slot.take() {
            prev.close();
        }
    }
}

/// Write a record to the global daily logger if configured.
pub fn log_msg(level: LogLevel, target: &str, message: &str) {
    let logger = global_slot().lock().ok().and_then(|g| g.clone());
    if let Some(lgr) = logger {
        lgr.log(level, target, message);
    }
}
