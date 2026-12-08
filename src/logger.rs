//! Logger berkas dengan rotasi ukuran.
//!
//! Berbeda dari versi C++ (yang mengosongkan log tiap start dan menyimpan buffer
//! 32 KiB per instance), log di sini dibatasi ukuran: saat melewati `max_bytes`,
//! berkas lama dipindah ke `<log>.1` dan log baru dimulai. Satu `Logger` bisa
//! di-clone murah dan dipakai lintas thread.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    fn from_u8(n: u8) -> Level {
        match n {
            0 => Level::Debug,
            1 => Level::Info,
            2 => Level::Warn,
            _ => Level::Error,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Level {
    type Err = ();

    /// Menerima juga ejaan `WARNING` dan `WARNNING` (typo di README asli).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "DEBUG" => Ok(Level::Debug),
            "INFO" => Ok(Level::Info),
            "WARN" | "WARNING" | "WARNNING" => Ok(Level::Warn),
            "ERROR" => Ok(Level::Error),
            _ => Err(()),
        }
    }
}

struct State {
    file: Option<File>,
    size: u64,
    once: HashSet<String>,
}

struct Inner {
    path: Option<PathBuf>,
    level: AtomicU8,
    max_bytes: u64,
    tee: AtomicBool,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct Logger {
    inner: Arc<Inner>,
}

impl Logger {
    fn build(path: Option<PathBuf>, max_bytes: u64) -> Self {
        Self {
            inner: Arc::new(Inner {
                path,
                level: AtomicU8::new(Level::Info as u8),
                max_bytes: max_bytes.max(1024),
                tee: AtomicBool::new(false),
                state: Mutex::new(State { file: None, size: 0, once: HashSet::new() }),
            }),
        }
    }

    /// Log ke berkas dengan batas ukuran default.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::build(Some(path.into()), DEFAULT_MAX_BYTES)
    }

    /// Log ke berkas dengan batas ukuran sendiri (minimal 1 KiB).
    pub fn with_max_bytes(path: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self::build(Some(path.into()), max_bytes)
    }

    /// Hanya ke stderr (mode CLI / pengembangan).
    pub fn stderr_only() -> Self {
        let logger = Self::build(None, DEFAULT_MAX_BYTES);
        logger.set_tee(true);
        logger
    }

    pub fn set_level(&self, level: Level) {
        self.inner.level.store(level as u8, Ordering::Relaxed);
    }

    pub fn level(&self) -> Level {
        Level::from_u8(self.inner.level.load(Ordering::Relaxed))
    }

    /// Tiru juga ke stderr.
    pub fn set_tee(&self, on: bool) {
        self.inner.tee.store(on, Ordering::Relaxed);
    }

    pub fn log(&self, level: Level, msg: &str) {
        if level < self.level() {
            return;
        }
        let line = format_line(level, &timestamp(), msg);
        if self.inner.tee.load(Ordering::Relaxed) {
            eprint!("{line}");
        }
        if let Some(path) = &self.inner.path {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.write(path, self.inner.max_bytes, &line);
        }
    }

    pub fn debug(&self, msg: impl AsRef<str>) {
        self.log(Level::Debug, msg.as_ref());
    }

    pub fn info(&self, msg: impl AsRef<str>) {
        self.log(Level::Info, msg.as_ref());
    }

    pub fn warn(&self, msg: impl AsRef<str>) {
        self.log(Level::Warn, msg.as_ref());
    }

    pub fn error(&self, msg: impl AsRef<str>) {
        self.log(Level::Error, msg.as_ref());
    }

    /// Catat `msg` hanya sekali per `key` selama proses hidup (mis. node yang hilang).
    /// Mengembalikan `true` bila pesan benar-benar dicatat.
    pub fn log_once(&self, level: Level, key: &str, msg: &str) -> bool {
        {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.once.insert(key.to_owned()) {
                return false;
            }
        }
        self.log(level, msg);
        true
    }

    pub fn warn_once(&self, key: &str, msg: impl AsRef<str>) -> bool {
        self.log_once(Level::Warn, key, msg.as_ref())
    }

    /// Lupakan semua kunci `*_once` (dipanggil saat config dimuat ulang).
    pub fn reset_once(&self) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.once.clear();
    }
}

impl State {
    fn ensure_open(&mut self, path: &Path) -> bool {
        if self.file.is_some() {
            return true;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match OpenOptions::new().create(true).append(true).open(path) {
            Ok(f) => {
                self.size = f.metadata().map(|m| m.len()).unwrap_or(0);
                self.file = Some(f);
                true
            }
            Err(_) => false,
        }
    }

    fn write(&mut self, path: &Path, max_bytes: u64, line: &str) {
        if !self.ensure_open(path) {
            return;
        }
        let len = line.len() as u64;
        if self.size > 0 && self.size + len > max_bytes {
            self.file = None;
            let mut backup = path.as_os_str().to_owned();
            backup.push(".1");
            let _ = fs::rename(path, &backup);
            self.size = 0;
            if !self.ensure_open(path) {
                return;
            }
        }
        if let Some(f) = self.file.as_mut() {
            if f.write_all(line.as_bytes()).is_ok() {
                self.size += len;
            } else {
                self.file = None;
            }
        }
    }
}

/// Satu baris log: `2026-12-06 11:26:00 INFO -> pesan\n`.
pub fn format_line(level: Level, ts: &str, msg: &str) -> String {
    format!("{ts} {} -> {msg}\n", level.as_str())
}

fn timestamp() -> String {
    // SAFETY: localtime_r menulis ke `tm` milik kita; `now` valid selama panggilan.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_log() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ctsd-log-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("log.txt")
    }

    #[test]
    fn level_parsing_accepts_readme_typo() {
        assert_eq!("debug".parse::<Level>(), Ok(Level::Debug));
        assert_eq!("WARNNING".parse::<Level>(), Ok(Level::Warn));
        assert_eq!(" Warning ".parse::<Level>(), Ok(Level::Warn));
        assert_eq!("ERROR".parse::<Level>(), Ok(Level::Error));
        assert!("verbose".parse::<Level>().is_err());
    }

    #[test]
    fn line_format() {
        assert_eq!(
            format_line(Level::Info, "2026-01-01 00:00:00", "halo"),
            "2026-01-01 00:00:00 INFO -> halo\n"
        );
    }

    #[test]
    fn level_filter_and_file_output() {
        let path = temp_log();
        let log = Logger::new(&path);
        log.set_level(Level::Warn);
        log.info("diabaikan");
        log.warn("tercatat");
        log.error("juga tercatat");
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("diabaikan"));
        assert!(text.contains("WARN -> tercatat"));
        assert!(text.contains("ERROR -> juga tercatat"));
        assert_eq!(text.lines().count(), 2);
    }

    #[test]
    fn rotates_when_over_limit() {
        let path = temp_log();
        let log = Logger::with_max_bytes(&path, 1024);
        let chunk = "x".repeat(200);
        for _ in 0..12 {
            log.info(&chunk);
        }
        let mut backup = path.as_os_str().to_owned();
        backup.push(".1");
        assert!(Path::new(&backup).exists(), "log.1 harus ada setelah rotasi");
        let size = fs::metadata(&path).unwrap().len();
        assert!(size <= 1024, "log aktif tidak boleh melewati batas, size={size}");
    }

    #[test]
    fn warn_once_dedupes_until_reset() {
        let path = temp_log();
        let log = Logger::new(&path);
        assert!(log.warn_once("k", "pertama"));
        assert!(!log.warn_once("k", "kedua"));
        assert!(log.warn_once("lain", "ketiga"));
        log.reset_once();
        assert!(log.warn_once("k", "setelah reset"));
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("pertama").count(), 1);
        assert_eq!(text.matches("kedua").count(), 0);
        assert_eq!(text.matches("setelah reset").count(), 1);
    }

    #[test]
    fn clone_shares_state() {
        let path = temp_log();
        let a = Logger::new(&path);
        let b = a.clone();
        b.set_level(Level::Error);
        assert_eq!(a.level(), Level::Error);
    }
}
