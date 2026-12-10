//! Daemon (M7 + bagian M9): state, reload config, LaunchBoost, auto-mode, dan event loop.
//!
//! Seluruh logika ada di [`Daemon`] (bisa dites langsung di sysfs palsu); [`Daemon::run`]
//! hanya menyambungkannya ke inotify (config/mode + top-app cpuset), timerfd (LaunchBoost,
//! polling auto-mode), dan signalfd (SIGTERM/SIGINT = berhenti + restore, SIGHUP = reload).
//!
//! Perbedaan dari versi C++:
//! - Satu thread, satu `poll`; tanpa thread/`sleep` busy.
//! - Config yang gagal dimuat tidak menghentikan daemon: config sebelumnya tetap dipakai.
//! - inotify state dir memantau `CLOSE_WRITE|MOVED_TO` (tanpa `CREATE`, yang memicu pembacaan
//!   berkas kosong).
//! - Profil per-aplikasi (`AppProfiles`) dipilih dari cgroup top-app + `/proc/PID/cmdline`, tanpa `dumpsys`.
//! - Kejadian `power_supply` (netlink uevent) memicu evaluasi auto-mode seketika; polling tetap ada
//!   untuk layar dan sebagai cadangan.
//! - `status.json` ditulis setiap ada perubahan (`ctsd status`, WebUI).
//! - Berhenti dengan sinyal mengembalikan semua nilai kernel dari snapshot (M8).

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crate::apply::Writer;
use crate::auto::{self, AutoState};
use crate::config::{self, Config, ConfigError, Loaded, Mode, StatePaths};
use crate::logger::Logger;
use crate::os::{self, Inotify, SignalFd, SysfsNotify, Timer, UeventSocket, Want};
use crate::snapshot::{Snapshot, BOOT_ID_PATH};
use crate::status::{self, Status};
use crate::sysfs::Report;
use crate::topapp;
use crate::sysfs::Sys;
use crate::topology::{self, Topology};
use crate::{cpu, engine};

pub const TOP_APP_DIR: &str = "/dev/cpuset/top-app";

#[derive(Debug, Clone)]
pub struct Options {
    pub paths: StatePaths,
    /// Awalan root sysfs (hanya untuk uji).
    pub root: Option<PathBuf>,
    pub snapshot_file: PathBuf,
    pub lock_file: PathBuf,
    /// Hitung semua tulisan tetapi jangan menyentuh kernel.
    pub dry_run: bool,
    /// Kembalikan nilai asli saat berhenti.
    pub restore_on_exit: bool,
    /// Log ke stderr, bukan berkas.
    pub foreground: bool,
}

impl Options {
    pub fn new(paths: StatePaths) -> Self {
        Self {
            snapshot_file: paths.snapshot(),
            lock_file: PathBuf::from(DEFAULT_LOCK_FILE),
            paths,
            root: None,
            dry_run: false,
            restore_on_exit: true,
            foreground: false,
        }
    }
}

pub const DEFAULT_LOCK_FILE: &str = "/data/local/tmp/ctsd.lock";

pub struct Daemon {
    opts: Options,
    sys: Sys,
    log: Logger,
    loaded: Loaded,
    base_mode: Mode,
    effective: Mode,
    topo: Topology,
    slots: [Option<u32>; config::CLUSTERS],
    snapshot: Option<Snapshot>,
    auto_state: AutoState,
    boost_active: bool,
    app_mode: Option<Mode>,
    fg_app: Option<String>,
    reasons: Vec<&'static str>,
    /// Keadaan layar terakhir yang dicatat (untuk log transisi dan deteksi perubahan).
    screen: Option<bool>,
    started: u64,
    last: Report,
    last_at: u64,
}

fn load_state(paths: &StatePaths, fallback: Mode, attempts: u32) -> Result<Loaded, ConfigError> {
    let mode = match config::read_mode(&paths.mode()) {
        Ok(m) => m,
        Err(ConfigError::Io { .. }) => fallback,
        Err(e) => return Err(e),
    };
    config::load(&paths.config(), mode, attempts, Duration::from_millis(50))
}

impl Daemon {
    /// Muat config dan siapkan state. Belum menulis apa pun ke kernel.
    pub fn new(opts: Options) -> Result<Self, String> {
        let loaded = load_state(&opts.paths, Mode::Balance, 3).map_err(|e| e.to_string())?;
        let log = if opts.foreground { Logger::stderr_only() } else { Logger::new(opts.paths.log()) };
        log.set_level(loaded.config.meta.loglevel);

        let mut sys = match &opts.root {
            Some(r) => Sys::with_root(r.clone()),
            None => Sys::new(),
        };
        sys = sys.dry_run(opts.dry_run);

        let snapshot = if opts.dry_run {
            None
        } else {
            let boot_id = sys.read(BOOT_ID_PATH).unwrap_or_default();
            Some(Snapshot::load_or_new(&opts.snapshot_file, &boot_id, &log))
        };

        let mut d = Daemon {
            base_mode: loaded.mode,
            effective: loaded.mode,
            topo: Topology::default(),
            slots: [None; config::CLUSTERS],
            snapshot,
            auto_state: AutoState::default(),
            boost_active: false,
            app_mode: None,
            fg_app: None,
            reasons: Vec::new(),
            screen: None,
            started: status::now_unix(),
            last: Report::default(),
            last_at: 0,
            opts,
            sys,
            log,
            loaded,
        };
        d.refresh_topology();
        Ok(d)
    }

    pub fn config(&self) -> &Config {
        &self.loaded.config
    }

    /// Mode pilihan pengguna (`mode.txt`).
    pub fn mode(&self) -> Mode {
        self.base_mode
    }

    /// Mode yang sedang diterapkan setelah auto-mode.
    pub fn effective_mode(&self) -> Mode {
        self.effective
    }

    /// Mode dari profil aplikasi yang sedang di depan.
    pub fn app_mode(&self) -> Option<Mode> {
        self.app_mode
    }

    pub fn foreground_app(&self) -> Option<&str> {
        self.fg_app.as_deref()
    }

    pub fn boost_active(&self) -> bool {
        self.boost_active
    }

    pub fn snapshot_len(&self) -> usize {
        self.snapshot.as_ref().map_or(0, Snapshot::len)
    }

    fn refresh_topology(&mut self) {
        self.topo = topology::detect(&self.sys);
        let resolved = topology::resolve_policies(&self.loaded.config.policy, &self.topo);
        for note in &resolved.notes {
            self.log.warn_once(&format!("topo:{note}"), format!("topologi: {note}"));
        }
        self.slots = resolved.slots;
    }

    /// Hitung mode efektif dari sensor. `true` bila berubah.
    fn recompute_effective(&mut self) -> bool {
        let sensors = if self.loaded.config.auto.enable { auto::read_sensors(&self.sys) } else { auto::Sensors::default() };
        if self.loaded.config.auto.enable && self.loaded.config.auto.screen_off.enable && sensors.screen_on != self.screen {
            self.log.info(format!(
                "layar: {} -> {}",
                auto::describe_screen(self.screen),
                auto::describe_screen(sensors.screen_on)
            ));
            self.screen = sensors.screen_on;
        }
        let decision = auto::decide(
            &mut self.auto_state,
            &self.loaded.config.auto,
            &sensors,
            &auto::clock_now(self.loaded.config.auto.schedule.enable),
            self.app_mode.unwrap_or(self.base_mode),
        );
        let changed = decision.mode != self.effective;
        if changed {
            if decision.reasons.is_empty() {
                self.log.info(format!("auto-mode: kembali ke {}", decision.mode));
            } else {
                self.log.info(format!("auto-mode: {} -> {} ({})", self.effective, decision.mode, decision.reasons.join(", ")));
            }
        }
        self.effective = decision.mode;
        self.reasons = decision.reasons;
        changed
    }

    /// Pilih profil aplikasi dari paket di top-app. `true` bila pilihan berubah.
    fn refresh_app(&mut self) -> bool {
        let (app, mode) = if self.loaded.config.apps.enable {
            let present = topapp::foreground_packages(&self.sys);
            match self.loaded.config.apps.apps.iter().find(|(pkg, _)| present.contains(pkg)) {
                Some((pkg, mode)) => (Some(pkg.clone()), Some(*mode)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let changed = app != self.fg_app || mode != self.app_mode;
        if changed {
            match &app {
                Some(pkg) => self.log.info(format!("profil aplikasi: {pkg} -> {}", mode.unwrap_or(self.base_mode))),
                None => self.log.info("profil aplikasi: tidak ada yang cocok, kembali ke pilihan pengguna"),
            }
        }
        self.fg_app = app;
        self.app_mode = mode;
        changed
    }

    fn publish(&self) {
        if self.opts.dry_run {
            return;
        }
        let cfg = &self.loaded.config;
        let st = Status {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            pid: std::process::id(),
            started_unix: self.started,
            config_name: cfg.meta.name.clone(),
            config_version: cfg.meta.version,
            mode: self.base_mode.to_string(),
            app_mode: self.app_mode.map(|m| m.to_string()),
            effective_mode: self.effective.to_string(),
            reasons: self.reasons.iter().map(|r| (*r).to_owned()).collect(),
            foreground_app: self.fg_app.clone(),
            boost: self.boost_active,
            snapshot_nodes: self.snapshot_len(),
            last_apply_unix: self.last_at,
            last_apply_written: self.last.written,
            last_apply_failed: self.last.failed,
        };
        if let Err(e) = status::write(&self.opts.paths.status(), &st) {
            self.log.warn_once("status-write", format!("status.json tidak tertulis: {e}"));
        }
    }

    fn finish(&mut self, mut w: Writer<'_>, label: &str) {
        self.snapshot = w.take_snapshot();
        let (report, _) = w.into_parts();
        self.last = report;
        self.last_at = status::now_unix();
        if report.ok() {
            self.log.info(format!(
                "{label}: {} node ({} ditulis, {} sama, {} tidak ada)",
                report.attempted, report.written, report.unchanged, report.missing
            ));
        } else {
            self.log.warn(format!("{label}: {} node, {} gagal", report.attempted, report.failed));
        }
        if let Some(snap) = self.snapshot.as_mut() {
            if snap.is_dirty() {
                if let Err(e) = snap.save(&self.opts.snapshot_file) {
                    self.log.warn(format!("snapshot tidak tersimpan ({}): {e}", self.opts.snapshot_file.display()));
                }
            }
        }
        self.publish();
    }

    /// Tweak statis + mode efektif.
    pub fn apply_all(&mut self) {
        self.refresh_app();
        self.recompute_effective();
        let (sys, log) = (self.sys.clone(), self.log.clone());
        let mut w = Writer::new(&sys, &log);
        if let Some(s) = self.snapshot.take() {
            w = w.with_snapshot(s);
        }
        engine::apply_static(&mut w, &self.loaded.config);
        engine::apply_mode(&mut w, &self.topo, &self.loaded.config, self.effective, &self.slots);
        self.boost_active = false;
        self.log.info(cpu::describe(&self.topo, &self.loaded.config, self.effective, &self.slots));
        self.finish(w, &format!("diterapkan mode {}", self.effective));
    }

    fn apply_mode_only(&mut self) {
        let (sys, log) = (self.sys.clone(), self.log.clone());
        let mut w = Writer::new(&sys, &log);
        if let Some(s) = self.snapshot.take() {
            w = w.with_snapshot(s);
        }
        engine::apply_mode(&mut w, &self.topo, &self.loaded.config, self.effective, &self.slots);
        self.log.info(cpu::describe(&self.topo, &self.loaded.config, self.effective, &self.slots));
        self.finish(w, &format!("mode {}", self.effective));
    }

    /// Muat ulang config + mode. Gagal = config lama tetap dipakai. Return `true` bila berhasil.
    pub fn reload(&mut self) -> bool {
        match load_state(&self.opts.paths, self.base_mode, 3) {
            Ok(loaded) => {
                for w in &loaded.warnings {
                    self.log.warn_once(&format!("cfg:{w}"), w.to_string());
                }
                self.base_mode = loaded.mode;
                self.log.set_level(loaded.config.meta.loglevel);
                self.loaded = loaded;
                self.refresh_topology();
                self.apply_all();
                self.log_auto_summary();
                true
            }
            Err(e) => {
                self.log.warn(format!("config gagal dimuat, memakai yang lama: {e}"));
                false
            }
        }
    }

    /// Top-app berubah. Mengembalikan durasi timer yang harus dipasang (None = boost tidak aktif).
    pub fn on_top_app(&mut self) -> Option<Duration> {
        let boost_on = self.loaded.config.function.launch_boost.enable;
        if !boost_on && !self.loaded.config.apps.enable {
            return None;
        }
        if self.refresh_app() {
            self.recompute_effective();
            self.boost_active = false;
            self.apply_mode_only();
        }
        if !boost_on {
            return None;
        }
        let lb = &self.loaded.config.function.launch_boost;
        let duration = Duration::from_millis(u64::from(lb.duration_ms.max(1)));
        if !self.boost_active {
            let (sys, log) = (self.sys.clone(), self.log.clone());
            let mut w = Writer::new(&sys, &log);
            if let Some(s) = self.snapshot.take() {
                w = w.with_snapshot(s);
            }
            cpu::apply_boost(&mut w, &self.topo, &self.loaded.config, self.effective, &self.slots);
            self.boost_active = true;
            self.finish(w, "LaunchBoost");
        }
        Some(duration)
    }

    /// Timer boost habis: kembalikan ke mode efektif.
    pub fn on_boost_expired(&mut self) {
        if self.boost_active {
            self.boost_active = false;
            self.apply_mode_only();
        }
    }

    /// Batalkan boost tanpa menulis apa pun (dipakai sebelum `reload`/`apply_all`).
    pub fn cancel_boost(&mut self) {
        self.boost_active = false;
    }

    /// Polling auto-mode dan profil aplikasi. `true` bila mode efektif berubah dan sudah diterapkan.
    pub fn on_poll(&mut self) -> bool {
        let cfg = &self.loaded.config;
        if !cfg.auto.enable && !cfg.apps.enable {
            return false;
        }
        let app_changed = self.refresh_app();
        let mode_changed = self.recompute_effective();
        if !app_changed && !mode_changed {
            return false;
        }
        self.boost_active = false;
        self.apply_mode_only();
        true
    }

    /// Layar berubah (event sysfs). Hanya bertindak bila keadaan layar memang beda dari yang tercatat.
    pub fn on_screen_event(&mut self) -> bool {
        let a = &self.loaded.config.auto;
        if !a.enable || !a.screen_off.enable {
            return false;
        }
        if auto::read_sensors(&self.sys).screen_on == self.screen {
            return false;
        }
        self.on_poll()
    }

    /// Ringkasan auto-mode satu kali di log (start dan reload), supaya jelas aktif atau tidak.
    fn log_auto_summary(&self) {
        let a = &self.loaded.config.auto;
        if !a.enable {
            self.log.info("auto-mode: NONAKTIF (AutoMode.enable=false); layar-off tidak mengubah mode");
            return;
        }
        let rule = |name: &str, r: &config::AutoRule, with_threshold: bool| {
            if !r.enable {
                format!("{name}=off")
            } else if with_threshold {
                format!("{name}={} ({})", r.threshold, r.mode)
            } else {
                format!("{name}=on ({})", r.mode)
            }
        };
        self.log.info(format!(
            "auto-mode: aktif, poll {}s; {}, {}, {}, {}, {}; layar sekarang: {}",
            a.poll_interval_s.max(5),
            if a.screen_off_delay_s > 0 && a.screen_off.enable {
                format!("layar-off=on ({}, setelah {}s)", a.screen_off.mode, a.screen_off_delay_s)
            } else {
                rule("layar-off", &a.screen_off, false)
            },
            rule("baterai-rendah", &a.low_battery, true),
            rule("suhu-tinggi", &a.high_temp, true),
            if a.charging.enable { format!("mengisi=naik ke >= {}", a.charging.mode) } else { "mengisi=off".to_owned() },
            if a.schedule.enable {
                format!(
                    "jadwal={:02}:{:02}-{:02}:{:02} ({})",
                    a.schedule.from_min / 60, a.schedule.from_min % 60, a.schedule.to_min / 60, a.schedule.to_min % 60, a.schedule.mode
                )
            } else {
                "jadwal=off".to_owned()
            },
            auto::describe_screen(auto::read_sensors(&self.sys).screen_on),
        ));
    }

    /// Buka pemantau sysfs layar bila aturan layar-off aktif. Kosong = hanya polling.
    fn open_screen_watch(&self) -> Vec<SysfsNotify> {
        let a = &self.loaded.config.auto;
        if !a.enable || !a.screen_off.enable {
            return Vec::new();
        }
        let mut out = Vec::new();
        for path in auto::screen_watch_paths(&self.sys) {
            match SysfsNotify::open(&path) {
                Ok(n) => out.push(n),
                Err(e) => {
                    self.log.warn_once(&format!("screen-watch:{}", path.display()), format!("tidak bisa memantau {}: {e}", path.display()));
                }
            }
        }
        if out.is_empty() {
            self.log.warn_once("screen-watch-none", format!("event layar tidak tersedia, layar-off hanya lewat polling {}s (tertunda saat HP tidur)", a.poll_interval_s.max(5)));
        } else {
            self.log.info(format!("memantau perubahan layar lewat {} node sysfs", out.len()));
        }
        out
    }

    /// Berhenti: restore nilai asli bila diminta.
    pub fn shutdown(&mut self) {
        self.boost_active = false;
        if !self.opts.dry_run {
            status::remove(&self.opts.paths.status());
        }
        if self.opts.dry_run || !self.opts.restore_on_exit {
            self.log.info("berhenti tanpa restore");
            return;
        }
        let Some(snap) = self.snapshot.take() else { return };
        if snap.is_empty() {
            return;
        }
        let report = snap.restore(&self.sys, &self.log);
        if report.ok() {
            self.log.info(format!("restore selesai: {} node dikembalikan", report.written));
            if let Err(e) = Snapshot::discard(&self.opts.snapshot_file) {
                self.log.warn(format!("snapshot tidak terhapus: {e}"));
            }
        } else {
            self.log.warn(format!("restore: {} gagal, snapshot disimpan untuk percobaan berikutnya", report.failed));
        }
    }

    // ------------------------------------------------------------ event loop

    /// Jalankan sampai menerima SIGTERM/SIGINT. Mengembalikan nomor sinyal.
    /// Harus dipanggil sebelum thread lain dibuat (sinyal diblokir lewat `pthread_sigmask`).
    pub fn run(&mut self) -> io::Result<i32> {
        let signals = SignalFd::new(&[libc::SIGTERM, libc::SIGINT, libc::SIGHUP])?;
        self.log.info(format!(
            "ctsd {} mulai: {} v{}, mode {}",
            env!("CARGO_PKG_VERSION"),
            self.loaded.config.meta.name,
            self.loaded.config.meta.version,
            self.base_mode
        ));
        self.apply_all();
        self.log_auto_summary();

        let stop = loop {
            match self.event_loop(&signals) {
                Ok(sig) => break sig,
                Err(e) => {
                    self.log.warn(format!("event loop berhenti ({e}), dibangun ulang dalam 1 detik"));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        };
        self.log.info(format!("sinyal {stop} diterima, berhenti"));
        self.shutdown();
        Ok(stop)
    }

    fn sync_top_watch(&self, ino: &Inotify, wd: &mut Option<i32>) {
        let want = self.loaded.config.function.launch_boost.enable || self.loaded.config.apps.enable;
        match (want, *wd) {
            (true, None) => match ino.add(&self.sys.path(TOP_APP_DIR), os::IN_CLOSE_WRITE | os::IN_MODIFY) {
                Ok(id) => {
                    *wd = Some(id);
                    self.log.info("memantau perpindahan top-app");
                }
                Err(e) => {
                    self.log.warn_once("top-watch", format!("tidak bisa memantau {TOP_APP_DIR}, LaunchBoost nonaktif: {e}"));
                }
            },
            (false, Some(id)) => {
                ino.remove(id);
                *wd = None;
            }
            _ => {}
        }
    }

    fn sync_auto_timer(&self, timer: &Timer) {
        let a = &self.loaded.config.auto;
        if a.enable || self.loaded.config.apps.enable {
            let secs = u64::from(a.poll_interval_s.max(5));
            if let Err(e) = timer.arm_interval(Duration::from_secs(secs)) {
                self.log.warn(format!("timer auto-mode gagal: {e}"));
            }
        } else {
            timer.disarm();
        }
    }

    fn event_loop(&mut self, signals: &SignalFd) -> io::Result<i32> {
        let ino = Inotify::new()?;
        let state_wd = ino.add(&self.opts.paths.dir, os::IN_CLOSE_WRITE | os::IN_MOVED_TO)?;
        let mut top_wd = None;
        self.sync_top_watch(&ino, &mut top_wd);
        let boost_timer = Timer::new()?;
        let auto_timer = Timer::new()?;
        self.sync_auto_timer(&auto_timer);
        // Tanpa izin netlink, fd cadangan (timer mati) mengisi slot supaya urutan poll tetap.
        let (uevent, idle) = match UeventSocket::open() {
            Ok(u) => (Some(u), None),
            Err(e) => {
                self.log.warn_once("uevent", format!("uevent tidak tersedia ({e}), auto-mode hanya lewat polling"));
                (None, Some(Timer::new()?))
            }
        };
        let uevent_fd = uevent.as_ref().map(UeventSocket::fd).or_else(|| idle.as_ref().map(Timer::fd)).expect("salah satu ada");

        let mut screen_watch = self.open_screen_watch();
        let mut burst = (std::time::Instant::now(), 0u32);

        loop {
            let mut fds = vec![
                (signals.fd(), Want::Read),
                (boost_timer.fd(), Want::Read),
                (auto_timer.fd(), Want::Read),
                (ino.fd(), Want::Read),
                (uevent_fd, Want::Read),
            ];
            fds.extend(screen_watch.iter().map(|n| (n.fd(), Want::SysfsChange)));
            let ready = os::poll_wait(&fds)?;

            if ready[0] {
                let mut stop = None;
                let mut hup = false;
                for sig in signals.read_all()? {
                    if sig == libc::SIGHUP {
                        hup = true;
                    } else {
                        stop = Some(sig);
                    }
                }
                if let Some(sig) = stop {
                    return Ok(sig);
                }
                if hup {
                    self.log.info("SIGHUP: muat ulang config");
                    boost_timer.disarm();
                    self.cancel_boost();
                    self.reload();
                    self.sync_top_watch(&ino, &mut top_wd);
                    self.sync_auto_timer(&auto_timer);
                    screen_watch = self.open_screen_watch();
                    continue;
                }
            }
            if ready[1] && boost_timer.drain() {
                self.on_boost_expired();
            }
            if ready[2] && auto_timer.drain() && self.on_poll() {
                boost_timer.disarm();
            }
            if ready[4] {
                if let Some(u) = &uevent {
                    if u.drain_power_supply()? && self.on_poll() {
                        boost_timer.disarm();
                    }
                }
            }
            if ready.len() > 5 && ready[5..].iter().any(|r| *r) {
                for n in screen_watch.iter_mut() {
                    let _ = n.rearm();
                }
                // Node yang terus-menerus memicu (tanpa perubahan nyata) tidak boleh membakar CPU.
                if burst.0.elapsed() > Duration::from_secs(2) {
                    burst = (std::time::Instant::now(), 0);
                }
                burst.1 += 1;
                if burst.1 > 100 {
                    self.log.warn("event layar terlalu ramai, pemantauan sysfs dimatikan (polling saja)");
                    screen_watch.clear();
                } else if self.on_screen_event() {
                    boost_timer.disarm();
                }
            }
            if ready[3] {
                let mut reload = false;
                let mut boost = false;
                for ev in ino.read()? {
                    if ev.wd == state_wd && (ev.name == "config.json" || ev.name == "mode.txt") {
                        reload = true;
                    }
                    if Some(ev.wd) == top_wd && (ev.name.is_empty() || ev.name == "tasks" || ev.name == "cgroup.procs") {
                        boost = true;
                    }
                }
                if reload {
                    boost_timer.disarm();
                    self.cancel_boost();
                    self.reload();
                    self.sync_top_watch(&ino, &mut top_wd);
                    self.sync_auto_timer(&auto_timer);
                    screen_watch = self.open_screen_watch();
                } else if boost {
                    if let Some(d) = self.on_top_app() {
                        if let Err(e) = boost_timer.arm_once(d) {
                            self.log.warn(format!("timer LaunchBoost gagal: {e}"));
                        }
                    }
                }
            }
        }
    }
}
