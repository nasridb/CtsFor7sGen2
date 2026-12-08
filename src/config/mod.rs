//! Konfigurasi ctsd: model bertipe, loader toleran, validasi.
//!
//! Berkas yang dibaca tetap `config.json` + `mode.txt` di direktori state, sama
//! seperti CTS lama, sehingga WebUI dan skrip modul yang sudah ada tetap cocok.

mod check;
mod convert;
pub mod model;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

pub use model::*;

/// Direktori state bawaan modul (kompatibel dengan versi C++).
pub const DEFAULT_STATE_DIR: &str = "/sdcard/Android/ctsFor8sGen4";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Warn,
    Error,
}

/// Temuan validasi. `path` memakai notasi titik, mis. `Switch.balance.MaxFreq.c1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub path: String,
    pub message: String,
}

impl Issue {
    pub fn warn(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warn, path: path.into(), message: message.into() }
    }

    pub fn error(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, path: path.into(), message: message.into() }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tag = match self.severity {
            Severity::Warn => "WARN ",
            Severity::Error => "ERROR",
        };
        write!(f, "{tag} {}: {}", self.path, self.message)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io { path: PathBuf, source: std::io::Error },
    Json(serde_json::Error),
    Invalid { path: String, message: String },
    /// Satu atau lebih temuan berseverity Error.
    Check(Vec<Issue>),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io { path, source } => write!(f, "tidak bisa membaca {}: {source}", path.display()),
            ConfigError::Json(e) => write!(f, "JSON tidak valid: {e}"),
            ConfigError::Invalid { path, message } => write!(f, "{path}: {message}"),
            ConfigError::Check(issues) => {
                let mut first = true;
                for issue in issues.iter().filter(|i| i.is_error()) {
                    if !first {
                        writeln!(f)?;
                    }
                    first = false;
                    write!(f, "{issue}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io { source, .. } => Some(source),
            ConfigError::Json(e) => Some(e),
            _ => None,
        }
    }
}

/// Lokasi berkas state.
#[derive(Debug, Clone)]
pub struct StatePaths {
    pub dir: PathBuf,
}

impl StatePaths {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn android_default() -> Self {
        Self::new(DEFAULT_STATE_DIR)
    }

    pub fn config(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    pub fn mode(&self) -> PathBuf {
        self.dir.join("mode.txt")
    }

    /// Snapshot nilai asli kernel (M8).
    pub fn snapshot(&self) -> PathBuf {
        self.dir.join("snapshot.json")
    }

    /// Status daemon (ditulis `ctsd run`, dibaca `ctsd status`/WebUI).
    pub fn status(&self) -> PathBuf {
        self.dir.join("status.json")
    }

    pub fn log(&self) -> PathBuf {
        self.dir.join("log.txt")
    }
}

/// Hasil pemuatan yang lolos validasi (mungkin masih ada Warn).
#[derive(Debug, Clone)]
pub struct Loaded {
    pub config: Config,
    pub mode: Mode,
    pub warnings: Vec<Issue>,
}

impl Config {
    /// Parse teks JSON menjadi `Config` beserta temuan non-fatal dari tahap konversi.
    pub fn parse(text: &str) -> Result<(Config, Vec<Issue>), ConfigError> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(ConfigError::Json)?;
        let mut issues = Vec::new();
        let config = convert::convert(&value, &mut issues)?;
        Ok((config, issues))
    }
}

/// Baca baris pertama `mode.txt`.
pub fn read_mode(path: &Path) -> Result<Mode, ConfigError> {
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Io { path: path.to_owned(), source })?;
    let line = text.lines().next().unwrap_or("");
    line.parse::<Mode>()
        .map_err(|message| ConfigError::Invalid { path: path.display().to_string(), message })
}

/// Baca + parse + validasi `config.json` untuk `mode`.
///
/// Parse JSON diulang sampai `attempts` kali dengan jeda `delay`: editor/WebUI bisa
/// sedang menulis berkas saat inotify memicu pembacaan (perilaku sama dengan C++).
pub fn load(config_path: &Path, mode: Mode, attempts: u32, delay: Duration) -> Result<Loaded, ConfigError> {
    let attempts = attempts.max(1);
    let mut last_err = None;

    for attempt in 1..=attempts {
        let text = fs::read_to_string(config_path)
            .map_err(|source| ConfigError::Io { path: config_path.to_owned(), source })?;
        match Config::parse(&text) {
            Ok((config, mut issues)) => {
                issues.extend(config.check(mode));
                if issues.iter().any(Issue::is_error) {
                    return Err(ConfigError::Check(issues));
                }
                return Ok(Loaded { config, mode, warnings: issues });
            }
            // Hanya kesalahan sintaks yang mungkin sementara; kesalahan makna tidak diulang.
            Err(e @ ConfigError::Json(_)) => {
                last_err = Some(e);
                if attempt < attempts {
                    thread::sleep(delay);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.expect("loop berjalan minimal sekali"))
}

/// Muat `config.json` dan `mode.txt` dari direktori state.
pub fn load_state(paths: &StatePaths, attempts: u32, delay: Duration) -> Result<Loaded, ConfigError> {
    let mode = read_mode(&paths.mode())?;
    load(&paths.config(), mode, attempts, delay)
}
