//! Snapshot nilai asli kernel (M8): sebelum node ditulis pertama kali, nilai aslinya dicatat.
//! Saat daemon berhenti, `restore` mengembalikan semuanya.
//!
//! Desain:
//! - Hanya nilai **pertama** per path yang dicatat ("apa yang ditemukan daemon").
//! - Restore berjalan terbalik dari urutan catat, jadi tunable dikembalikan sebelum governor
//!   dan batas frekuensi dikembalikan dalam urutan yang aman. Tulis yang gagal diulang sekali
//!   (kasus min > max sesaat).
//! - Snapshot disimpan ke berkas (atomik) agar crash/kill -9 tidak membuat nilai "asli" berikutnya
//!   adalah nilai hasil tulis daemon sendiri. Berkas milik boot lain dibuang (`boot_id` berbeda).
//! - Restore selalu menulis nilai asli, tanpa memeriksa apakah ada pihak lain yang mengubah node
//!   setelah daemon. Perilaku ini sengaja dibuat sederhana dan dapat diprediksi.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::logger::Logger;
use crate::sysfs::{Outcome, Report, Sys};

/// Node yang berisi id unik per boot.
pub const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: String,
    value: String,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    boot_id: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    boot_id: String,
    entries: Vec<Entry>,
    seen: HashSet<String>,
    dirty: bool,
}

impl Snapshot {
    pub fn new(boot_id: impl Into<String>) -> Self {
        Self { boot_id: boot_id.into(), ..Self::default() }
    }

    /// Catat nilai asli. Hanya yang pertama per path yang diterima; return `true` bila baru.
    pub fn record(&mut self, path: &str, value: impl Into<String>) -> bool {
        if !self.seen.insert(path.to_owned()) {
            return false;
        }
        self.entries.push(Entry { path: path.to_owned(), value: value.into() });
        self.dirty = true;
        true
    }

    /// Buang catatan (dipakai bila tulis pertama ke node itu gagal, supaya restore tidak ikut gagal).
    pub fn forget(&mut self, path: &str) {
        if self.seen.remove(path) {
            self.entries.retain(|e| e.path != path);
        }
    }

    pub fn contains(&self, path: &str) -> bool {
        self.seen.contains(path)
    }

    pub fn get(&self, path: &str) -> Option<&str> {
        self.entries.iter().find(|e| e.path == path).map(|e| e.value.as_str())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Ada catatan baru sejak terakhir `save`/`load`.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|e| (e.path.as_str(), e.value.as_str()))
    }

    /// Muat dari berkas. Berkas tidak ada, rusak, versi lain, atau milik boot lain -> snapshot kosong.
    pub fn load_or_new(path: &Path, boot_id: &str, log: &Logger) -> Self {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => return Self::new(boot_id),
        };
        let parsed: FileFormat = match serde_json::from_str(&text) {
            Ok(p) => p,
            Err(e) => {
                log.warn(format!("snapshot {} rusak ({e}), dimulai dari kosong", path.display()));
                return Self::new(boot_id);
            }
        };
        if parsed.version != FORMAT_VERSION {
            log.warn(format!("snapshot {} versi {} tidak dikenal, diabaikan", path.display(), parsed.version));
            return Self::new(boot_id);
        }
        if parsed.boot_id != boot_id {
            log.info("snapshot dari boot sebelumnya dibuang");
            return Self::new(boot_id);
        }
        let seen = parsed.entries.iter().map(|e| e.path.clone()).collect();
        log.info(format!("snapshot dilanjutkan: {} node", parsed.entries.len()));
        Self { boot_id: parsed.boot_id, entries: parsed.entries, seen, dirty: false }
    }

    /// Simpan atomik (tulis berkas sementara lalu rename).
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        let body = serde_json::to_string_pretty(&FileFormat {
            version: FORMAT_VERSION,
            boot_id: self.boot_id.clone(),
            entries: self.entries.clone(),
        })
        .map_err(std::io::Error::other)?;

        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(body.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    /// Hapus berkas snapshot (abaikan bila memang tidak ada).
    pub fn discard(path: &Path) -> std::io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Kembalikan semua nilai asli. Pada `Sys` dry-run hanya melaporkan apa yang akan ditulis.
    pub fn restore(&self, sys: &Sys, log: &Logger) -> Report {
        self.restore_traced(sys, log).0
    }

    /// Seperti [`Snapshot::restore`], plus daftar `(path, nilai, hasil)` untuk ditampilkan.
    pub fn restore_traced(&self, sys: &Sys, log: &Logger) -> (Report, Vec<(String, String, Outcome)>) {
        let mut report = Report::default();
        let mut trace = Vec::with_capacity(self.entries.len());
        let mut retry: Vec<&Entry> = Vec::new();

        for e in self.entries.iter().rev() {
            match sys.write(&e.path, &e.value) {
                Outcome::Failed(_) => retry.push(e),
                outcome => {
                    report.record(outcome);
                    trace.push((e.path.clone(), e.value.clone(), outcome));
                }
            }
        }
        // Ulang yang gagal dalam urutan catat awal (mis. max asli < min sekarang).
        for e in retry.into_iter().rev() {
            let outcome = sys.write(&e.path, &e.value);
            report.record(outcome);
            if let Outcome::Failed(errno) = outcome {
                log.warn(format!("restore gagal: {} <- {} (errno {errno})", e.path, e.value));
            }
            trace.push((e.path.clone(), e.value.clone(), outcome));
        }
        (report, trace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("ctsd-snap-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn quiet() -> Logger {
        let l = Logger::stderr_only();
        l.set_level(crate::logger::Level::Error);
        l
    }

    #[test]
    fn first_value_wins() {
        let mut s = Snapshot::new("b1");
        assert!(s.record("/a", "1"));
        assert!(!s.record("/a", "2"));
        assert_eq!(s.get("/a"), Some("1"));
        assert_eq!(s.len(), 1);
        assert!(s.is_dirty());
    }

    #[test]
    fn save_and_load_roundtrip_keeps_order() {
        let dir = tmp();
        let file = dir.join("sub/snapshot.json");
        let mut s = Snapshot::new("boot-A");
        s.record("/z", "9");
        s.record("/a", "1");
        s.save(&file).unwrap();
        assert!(!s.is_dirty());

        let loaded = Snapshot::load_or_new(&file, "boot-A", &quiet());
        assert_eq!(loaded.entries().collect::<Vec<_>>(), vec![("/z", "9"), ("/a", "1")]);
        assert!(!loaded.is_dirty());
        assert!(!dir.join("sub/snapshot.json.tmp").exists());
    }

    #[test]
    fn other_boot_corrupt_or_missing_gives_fresh() {
        let dir = tmp();
        let file = dir.join("s.json");
        let mut s = Snapshot::new("old");
        s.record("/a", "1");
        s.save(&file).unwrap();
        assert!(Snapshot::load_or_new(&file, "new", &quiet()).is_empty());

        fs::write(&file, "{not json").unwrap();
        assert!(Snapshot::load_or_new(&file, "new", &quiet()).is_empty());
        assert!(Snapshot::load_or_new(&dir.join("none.json"), "new", &quiet()).is_empty());
    }

    #[test]
    fn restore_runs_in_reverse_and_retries_failures_once() {
        let dir = tmp();
        let sys = Sys::with_root(&dir);
        fs::create_dir_all(dir.join("n")).unwrap();
        fs::write(dir.join("n/a"), "changed\n").unwrap();
        fs::write(dir.join("n/b"), "changed\n").unwrap();

        let mut s = Snapshot::new("b");
        s.record("/n/a", "orig-a");
        s.record("/n/b", "orig-b");
        s.record("/n/gone", "x");
        let (report, trace) = s.restore_traced(&sys, &quiet());
        assert_eq!(fs::read_to_string(dir.join("n/a")).unwrap(), "orig-a");
        assert_eq!(fs::read_to_string(dir.join("n/b")).unwrap(), "orig-b");
        assert_eq!((report.written, report.missing, report.failed), (2, 1, 0));
        // urutan terbalik: gone, b, a
        assert_eq!(trace[0].0, "/n/gone");
        assert_eq!(trace[2].0, "/n/a");
    }

    #[test]
    fn dry_run_restore_changes_nothing() {
        let dir = tmp();
        fs::create_dir_all(dir.join("n")).unwrap();
        fs::write(dir.join("n/a"), "changed\n").unwrap();
        let mut s = Snapshot::new("b");
        s.record("/n/a", "orig");
        let report = s.restore(&Sys::with_root(&dir).dry_run(true), &quiet());
        assert_eq!(report.written, 1);
        assert_eq!(fs::read_to_string(dir.join("n/a")).unwrap(), "changed\n");
    }
}
