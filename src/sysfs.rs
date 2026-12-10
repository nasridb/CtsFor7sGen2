//! Akses node kernel (sysfs / procfs / cgroup) yang aman dan bisa diuji.
//!
//! Perbedaan utama dari versi C++:
//! - Node yang tidak ada dilaporkan sebagai `Missing`, bukan "gagal". Di kernel 6.6
//!   (EEVDF) beberapa knob CFS lama sudah hilang; itu kondisi normal, bukan error.
//! - Semua path dirutekan lewat `root`, sehingga unit test memakai direktori
//!   sementara sebagai sysfs palsu.
//! - Ada mode `dry_run` untuk memeriksa apa yang akan ditulis tanpa menyentuh kernel.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Batas atas id CPU yang diterima parser daftar CPU.
pub const MAX_CPUS: u32 = 256;

/// Hasil satu operasi tulis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nilai sudah sama, tidak ada tulis.
    Unchanged,
    /// Nilai ditulis (atau akan ditulis, pada dry-run).
    Written,
    /// Node tidak ada di perangkat ini.
    Missing,
    /// Node ada tetapi tulis gagal (errno).
    Failed(i32),
}

/// Ringkasan sekumpulan operasi tulis.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub attempted: u32,
    pub written: u32,
    pub unchanged: u32,
    pub missing: u32,
    pub failed: u32,
}

impl Report {
    pub fn record(&mut self, outcome: Outcome) {
        self.attempted += 1;
        match outcome {
            Outcome::Unchanged => self.unchanged += 1,
            Outcome::Written => self.written += 1,
            Outcome::Missing => self.missing += 1,
            Outcome::Failed(_) => self.failed += 1,
        }
    }

    pub fn merge(&mut self, other: &Report) {
        self.attempted += other.attempted;
        self.written += other.written;
        self.unchanged += other.unchanged;
        self.missing += other.missing;
        self.failed += other.failed;
    }

    /// `true` bila tidak ada tulis yang gagal. Node yang hilang tidak dihitung gagal.
    pub fn ok(&self) -> bool {
        self.failed == 0
    }
}

/// Pintu masuk ke filesystem kernel.
#[derive(Debug, Clone)]
pub struct Sys {
    root: PathBuf,
    dry_run: bool,
}

impl Default for Sys {
    fn default() -> Self {
        Self::new()
    }
}

impl Sys {
    /// Root asli (`/`).
    pub fn new() -> Self {
        Self { root: PathBuf::from("/"), dry_run: false }
    }

    /// Root alternatif, dipakai test.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), dry_run: false }
    }

    pub fn dry_run(mut self, on: bool) -> Self {
        self.dry_run = on;
        self
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    /// Path absolut kernel -> path nyata di bawah `root`.
    pub fn path(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    pub fn exists(&self, p: &str) -> bool {
        self.path(p).exists()
    }

    pub fn is_dir(&self, p: &str) -> bool {
        self.path(p).is_dir()
    }

    /// Baca isi node, trailing whitespace dibuang. `None` bila tidak terbaca.
    pub fn read(&self, p: &str) -> Option<String> {
        fs::read_to_string(self.path(p)).ok().map(|s| s.trim().to_owned())
    }

    pub fn read_u32(&self, p: &str) -> Option<u32> {
        self.read(p)?.split_whitespace().next()?.parse().ok()
    }

    /// Baca daftar angka dipisah spasi (mis. `scaling_available_frequencies`).
    /// Token non-angka dan nol dilewati, sama seperti versi C++.
    pub fn read_u32_list(&self, p: &str) -> Vec<u32> {
        match self.read(p) {
            Some(s) => s
                .split_whitespace()
                .filter_map(|t| t.parse::<u32>().ok())
                .filter(|&n| n > 0)
                .collect(),
            None => Vec::new(),
        }
    }

    /// Nama entri direktori (terurut), tanpa `.`/`..`.
    pub fn list_dir(&self, p: &str) -> Vec<String> {
        let mut names: Vec<String> = match fs::read_dir(self.path(p)) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    /// Tulis `value` ke node `p` hanya jika berbeda dari isi sekarang.
    pub fn write(&self, p: &str, value: &str) -> Outcome {
        let full = self.path(p);
        if !full.exists() {
            return Outcome::Missing;
        }

        // Banyak node bisa dibaca; node write-only gagal dibaca dan langsung ditulis.
        if let Ok(current) = fs::read_to_string(&full) {
            if current.trim_end_matches(['\n', '\r']) == value {
                return Outcome::Unchanged;
            }
        }

        if self.dry_run {
            return Outcome::Written;
        }

        let mut file = match open_wo(&full) {
            Ok(f) => f,
            Err(first) => {
                if first.raw_os_error() == Some(libc::ENOENT) {
                    return Outcome::Missing;
                }
                // Sama seperti versi C++: coba longgarkan izin lalu buka ulang.
                let _ = fs::set_permissions(&full, fs::Permissions::from_mode(0o666));
                match open_wo(&full) {
                    Ok(f) => f,
                    Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Outcome::Missing,
                    Err(e) => return Outcome::Failed(e.raw_os_error().unwrap_or(-1)),
                }
            }
        };

        match file.write_all(value.as_bytes()) {
            Ok(()) => Outcome::Written,
            Err(e) => Outcome::Failed(e.raw_os_error().unwrap_or(-1)),
        }
    }

    /// Seperti [`Sys::write`] tetapi langsung mencatat ke `report`.
    pub fn write_to(&self, report: &mut Report, p: &str, value: &str) -> Outcome {
        let outcome = self.write(p, value);
        report.record(outcome);
        outcome
    }
}

fn open_wo(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

/// Frekuensi di `avail` yang paling dekat dengan `target`.
/// Bila seri, yang muncul lebih dulu di daftar menang (perilaku C++).
pub fn nearest_freq(avail: &[u32], target: u32) -> Option<u32> {
    let mut best: Option<(u32, u32)> = None;
    for &f in avail {
        let diff = f.abs_diff(target);
        match best {
            Some((best_diff, _)) if best_diff <= diff => {}
            _ => best = Some((diff, f)),
        }
    }
    best.map(|(_, f)| f)
}

/// Parse daftar CPU gaya kernel: `"0-3,5"` -> `[0,1,2,3,5]`.
pub fn parse_cpu_list(s: &str) -> Result<Vec<u32>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("daftar CPU kosong".into());
    }
    let mut out = Vec::new();
    for part in s.split(',') {
        let part = part.trim();
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let lo: u32 = a.parse().map_err(|_| format!("id CPU tidak valid: '{part}'"))?;
        let hi: u32 = b.parse().map_err(|_| format!("id CPU tidak valid: '{part}'"))?;
        if lo > hi {
            return Err(format!("rentang terbalik: '{part}'"));
        }
        if hi >= MAX_CPUS {
            return Err(format!("id CPU {hi} di luar batas (maks {})", MAX_CPUS - 1));
        }
        out.extend(lo..=hi);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// Direktori sementara unik sebagai sysfs palsu.
    fn fake_root() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ctsd-sysfs-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }

    fn get(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn write_truncates_longer_old_value() {
        let root = fake_root();
        put(&root, "sys/gov", "performance\n");
        let sys = Sys::with_root(&root);
        assert_eq!(sys.write("/sys/gov", "walt"), Outcome::Written);
        assert_eq!(get(&root, "sys/gov"), "walt");
    }

    #[test]
    fn write_skips_when_equal_ignoring_newline() {
        let root = fake_root();
        put(&root, "sys/gov", "walt\n");
        let sys = Sys::with_root(&root);
        assert_eq!(sys.write("/sys/gov", "walt"), Outcome::Unchanged);
        assert_eq!(get(&root, "sys/gov"), "walt\n");
    }

    #[test]
    fn missing_node_is_not_a_failure() {
        let root = fake_root();
        let sys = Sys::with_root(&root);
        let mut report = Report::default();
        assert_eq!(sys.write_to(&mut report, "/proc/sys/kernel/sched_latency_ns", "1"), Outcome::Missing);
        assert_eq!(report.attempted, 1);
        assert_eq!(report.missing, 1);
        assert!(report.ok());
    }

    #[test]
    fn dry_run_does_not_modify() {
        let root = fake_root();
        put(&root, "sys/x", "1");
        let sys = Sys::with_root(&root).dry_run(true);
        assert_eq!(sys.write("/sys/x", "2"), Outcome::Written);
        assert_eq!(get(&root, "sys/x"), "1");
    }

    #[test]
    fn report_counts_and_merges() {
        let mut a = Report::default();
        a.record(Outcome::Written);
        a.record(Outcome::Failed(13));
        let mut b = Report::default();
        b.record(Outcome::Unchanged);
        b.record(Outcome::Missing);
        a.merge(&b);
        assert_eq!((a.attempted, a.written, a.unchanged, a.missing, a.failed), (4, 1, 1, 1, 1));
        assert!(!a.ok());
    }

    #[test]
    fn read_helpers() {
        let root = fake_root();
        put(&root, "sys/avail", "364800 0 480000 abc 1000000\n");
        put(&root, "sys/n", "42\n");
        let sys = Sys::with_root(&root);
        assert_eq!(sys.read_u32_list("/sys/avail"), vec![364800, 480000, 1000000]);
        assert_eq!(sys.read_u32("/sys/n"), Some(42));
        assert_eq!(sys.read_u32("/sys/none"), None);
        assert!(sys.read_u32_list("/sys/none").is_empty());
    }

    #[test]
    fn list_dir_sorted() {
        let root = fake_root();
        put(&root, "d/policy4/x", "");
        put(&root, "d/policy0/x", "");
        let sys = Sys::with_root(&root);
        assert_eq!(sys.list_dir("/d"), vec!["policy0", "policy4"]);
    }

    #[test]
    fn nearest_freq_cases() {
        let avail = [364800, 480000, 1000000, 2000000];
        assert_eq!(nearest_freq(&avail, 480000), Some(480000));
        assert_eq!(nearest_freq(&avail, 700000), Some(480000));
        assert_eq!(nearest_freq(&avail, 800000), Some(1000000));
        assert_eq!(nearest_freq(&avail, 5_000_000), Some(2000000));
        assert_eq!(nearest_freq(&avail, 0), Some(364800));
        assert_eq!(nearest_freq(&[], 1), None);
        // seri: yang lebih dulu menang
        assert_eq!(nearest_freq(&[100, 300], 200), Some(100));
    }

    #[test]
    fn cpu_list_parser() {
        assert_eq!(parse_cpu_list("0-3,5").unwrap(), vec![0, 1, 2, 3, 5]);
        assert_eq!(parse_cpu_list(" 7 ").unwrap(), vec![7]);
        assert_eq!(parse_cpu_list("0-1,1-2").unwrap(), vec![0, 1, 2]);
        assert!(parse_cpu_list("").is_err());
        assert!(parse_cpu_list("3-1").is_err());
        assert!(parse_cpu_list("a").is_err());
        assert!(parse_cpu_list("0-999").is_err());
    }
}
