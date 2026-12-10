//! `Writer`: pembungkus tulis-ke-kernel yang mencatat laporan, jejak, dan log.
//! Dipakai bersama oleh penerapan CPU (M5) dan tweak statis (M6).

use crate::logger::{Level, Logger};
use crate::snapshot::Snapshot;
use crate::sysfs::{Outcome, Report, Sys};

/// Satu operasi tulis yang tercatat (hanya bila `with_trace`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntry {
    pub path: String,
    pub value: String,
    pub outcome: Outcome,
}

pub struct Writer<'a> {
    sys: &'a Sys,
    log: &'a Logger,
    report: Report,
    trace: Option<Vec<TraceEntry>>,
    snapshot: Option<Snapshot>,
}

impl<'a> Writer<'a> {
    pub fn new(sys: &'a Sys, log: &'a Logger) -> Self {
        Self { sys, log, report: Report::default(), trace: None, snapshot: None }
    }

    /// Catat setiap operasi (untuk `ctsd apply` dan test).
    pub fn with_trace(mut self) -> Self {
        self.trace = Some(Vec::new());
        self
    }

    /// Catat nilai asli setiap node sebelum ditulis pertama kali (tidak aktif pada dry-run).
    pub fn with_snapshot(mut self, snapshot: Snapshot) -> Self {
        self.snapshot = Some(snapshot);
        self
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub fn snapshot_mut(&mut self) -> Option<&mut Snapshot> {
        self.snapshot.as_mut()
    }

    pub fn take_snapshot(&mut self) -> Option<Snapshot> {
        self.snapshot.take()
    }

    pub fn sys(&self) -> &'a Sys {
        self.sys
    }

    pub fn log(&self) -> &'a Logger {
        self.log
    }

    pub fn report(&self) -> Report {
        self.report
    }

    pub fn trace(&self) -> &[TraceEntry] {
        self.trace.as_deref().unwrap_or(&[])
    }

    pub fn into_parts(self) -> (Report, Vec<TraceEntry>) {
        (self.report, self.trace.unwrap_or_default())
    }

    /// Tulis `value` ke `path`. Node hilang dicatat sekali; gagal selalu di-warn.
    pub fn put(&mut self, path: &str, value: &str) -> Outcome {
        self.put_inner(path, value, false)
    }

    /// Seperti `put`, tetapi kegagalan tulis (mis. IRQ per-CPU yang tidak bisa dipindah) hanya dicatat
    /// di level debug dan dihitung sebagai node yang dilewati, bukan kegagalan.
    pub fn put_soft(&mut self, path: &str, value: &str) -> Outcome {
        self.put_inner(path, value, true)
    }

    fn put_inner(&mut self, path: &str, value: &str, soft: bool) -> Outcome {
        let mut fresh = false;
        if let Some(snap) = self.snapshot.as_mut() {
            if !self.sys.is_dry_run() && !snap.contains(path) {
                if let Some(original) = self.sys.read(path) {
                    fresh = snap.record(path, original);
                }
            }
        }
        let outcome = self.sys.write(path, value);
        let soft_fail = soft && matches!(outcome, Outcome::Failed(_));
        self.report.record(if soft_fail { Outcome::Missing } else { outcome });
        if soft_fail && fresh {
            if let Some(snap) = self.snapshot.as_mut() {
                snap.forget(path);
            }
        }
        if let Some(trace) = self.trace.as_mut() {
            trace.push(TraceEntry { path: path.to_owned(), value: value.to_owned(), outcome });
        }
        match outcome {
            Outcome::Written => self.log.debug(format!("{path} <- {value}")),
            Outcome::Unchanged => {}
            Outcome::Missing => {
                self.log.log_once(Level::Info, &format!("missing:{path}"), &format!("node tidak ada, dilewati: {path}"));
            }
            Outcome::Failed(errno) if soft => self.log.debug(format!("dilewati: {path} <- {value} (errno {errno})")),
            Outcome::Failed(errno) => {
                self.log.warn(format!("tulis gagal: {path} <- {value} (errno {errno})"));
            }
        }
        outcome
    }
}

/// Skala uclamp kernel (0..=1024) -> string persen untuk `cpu.uclamp.{min,max}`
/// di cgroup, mis. 460 -> "44.92", 1024 -> "100.00".
pub fn uclamp_percent(value: u32) -> String {
    let v = value.min(1024) as u64;
    let hundredths = (v * 10_000 + 512) / 1024;
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// Nilai untuk `cpu.uclamp.max`: 1024 (tanpa batas) ditulis `max`.
pub fn uclamp_max_value(value: u32) -> String {
    if value >= 1024 {
        "max".to_owned()
    } else {
        uclamp_percent(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uclamp_conversion() {
        assert_eq!(uclamp_percent(0), "0.00");
        assert_eq!(uclamp_percent(460), "44.92");
        assert_eq!(uclamp_percent(512), "50.00");
        assert_eq!(uclamp_percent(1024), "100.00");
        assert_eq!(uclamp_percent(5000), "100.00");
        assert_eq!(uclamp_max_value(1024), "max");
        assert_eq!(uclamp_max_value(460), "44.92");
    }
}
