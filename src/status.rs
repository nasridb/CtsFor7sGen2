//! Status daemon untuk `ctsd status` dan WebUI: `status.json` ditulis atomik di direktori state.
//! Nama berkas tidak dipantau inotify daemon (hanya `config.json` dan `mode.txt`).

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub pid: u32,
    pub started_unix: u64,
    pub config_name: String,
    pub config_version: i64,
    /// Pilihan pengguna (`mode.txt`).
    pub mode: String,
    /// Mode dari profil aplikasi yang sedang di depan (bila ada).
    pub app_mode: Option<String>,
    /// Mode yang benar-benar diterapkan.
    pub effective_mode: String,
    /// Alasan mode efektif lebih rendah (auto-mode).
    pub reasons: Vec<String>,
    pub foreground_app: Option<String>,
    pub boost: bool,
    pub snapshot_nodes: usize,
    pub last_apply_unix: u64,
    pub last_apply_written: u32,
    pub last_apply_failed: u32,
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn write(path: &Path, status: &Status) -> std::io::Result<()> {
    let body = serde_json::to_string_pretty(status).map_err(std::io::Error::other)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
    }
    fs::rename(&tmp, path)
}

pub fn read(path: &Path) -> Option<Status> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

pub fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Ringkasan satu baris untuk manusia.
pub fn describe(s: &Status, running_pid: Option<u32>) -> String {
    let state = match running_pid {
        Some(pid) => format!("berjalan (pid {pid})"),
        None => "TIDAK berjalan (status basi)".to_owned(),
    };
    let mut line = format!("{state}, {} v{}, mode {}", s.config_name, s.config_version, s.mode);
    if let Some(app) = &s.app_mode {
        line.push_str(&format!(" -> app {app}"));
    }
    if s.effective_mode != s.mode || s.app_mode.is_some() {
        line.push_str(&format!(" => efektif {}", s.effective_mode));
    }
    if !s.reasons.is_empty() {
        line.push_str(&format!(" ({})", s.reasons.join(", ")));
    }
    if let Some(app) = &s.foreground_app {
        line.push_str(&format!(", app depan {app}"));
    }
    if s.boost {
        line.push_str(", boost aktif");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Status {
        Status {
            version: "0.1.0".into(),
            pid: 42,
            started_unix: 1,
            config_name: "t".into(),
            config_version: 3,
            mode: "balance".into(),
            app_mode: None,
            effective_mode: "balance".into(),
            reasons: vec![],
            foreground_app: None,
            boost: false,
            snapshot_nodes: 10,
            last_apply_unix: 2,
            last_apply_written: 5,
            last_apply_failed: 0,
        }
    }

    #[test]
    fn roundtrip_and_atomic_write() {
        let dir = std::env::temp_dir().join(format!("ctsd-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("status.json");
        assert_eq!(read(&file), None);
        write(&file, &sample()).unwrap();
        assert_eq!(read(&file), Some(sample()));
        assert!(!dir.join("status.json.tmp").exists());
        remove(&file);
        assert_eq!(read(&file), None);
    }

    #[test]
    fn describe_variants() {
        let mut s = sample();
        assert_eq!(describe(&s, Some(42)), "berjalan (pid 42), t v3, mode balance");
        s.app_mode = Some("fast".into());
        s.effective_mode = "powersave".into();
        s.reasons = vec!["layar mati".into()];
        s.foreground_app = Some("com.game.x".into());
        s.boost = true;
        let line = describe(&s, None);
        assert!(line.starts_with("TIDAK berjalan"), "{line}");
        assert!(line.contains("-> app fast => efektif powersave (layar mati), app depan com.game.x, boost aktif"), "{line}");
    }
}
