//! Daemon (M7) dan auto-mode (M9 awal): logika langsung di sysfs palsu, plus uji end-to-end
//! proses `ctsd run` (inotify, timerfd, signalfd, flock) yang benar-benar dijalankan.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use ctsd::config::{Mode, StatePaths};
use ctsd::daemon::{Daemon, Options};

const BOOST_FUNCTION_PREFIX: &str = r#"{"LaunchBoost": {"enable": true, "boost_rate_limit_ms": 400,
    "BoostFreq": {"c0": "1958400", "c1": "2400000"}},"#;

fn function_with_boost() -> String {
    FULL_FUNCTION.replacen('{', BOOST_FUNCTION_PREFIX, 1)
}

const AUTO: &str = r#""AutoMode": {"enable": true, "poll_interval_s": 5,
    "ScreenOff": {"enable": true, "mode": "powersave"},
    "LowBattery": {"enable": true, "threshold": 20, "mode": "powersave"},
    "HighTemp": {"enable": false}},"#;

struct Env {
    root: PathBuf,
    state: PathBuf,
}

impl Env {
    fn new(function: &str, extra: &str, mode: &str) -> Env {
        let root = device();
        let state = fresh_dir("daemon-state");
        fs::write(state.join("config.json"), config_json_extra(function, extra)).unwrap();
        fs::write(state.join("mode.txt"), mode).unwrap();
        Env { root, state }
    }

    fn options(&self) -> Options {
        let mut o = Options::new(StatePaths::new(&self.state));
        o.root = Some(self.root.clone());
        o.lock_file = self.state.join("ctsd.lock");
        o.foreground = true;
        o
    }

    fn max0(&self) -> String {
        get(&self.root, "sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq")
    }

    fn set_mode(&self, mode: &str) {
        fs::write(self.state.join("mode.txt"), mode).unwrap();
    }
}

// ---------------------------------------------------------------- logika Daemon

#[test]
fn start_applies_mode_and_persists_snapshot() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    assert_eq!((d.mode(), d.effective_mode()), (Mode::Balance, Mode::Balance));
    d.apply_all();
    assert_eq!(env.max0(), "1804800");
    assert!(d.snapshot_len() > 20);
    assert!(env.state.join("snapshot.json").exists());
}

#[test]
fn reload_follows_mode_file_and_keeps_old_config_on_error() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();

    env.set_mode("fast");
    assert!(d.reload());
    assert_eq!(d.mode(), Mode::Fast);
    assert_eq!(env.max0(), "1958400");

    fs::write(env.state.join("config.json"), "{ rusak").unwrap();
    assert!(!d.reload());
    assert_eq!(d.mode(), Mode::Fast, "state lama tetap");
    assert_eq!(env.max0(), "1958400");

    env.set_mode("tidak-ada");
    fs::write(env.state.join("config.json"), config_json(FULL_FUNCTION)).unwrap();
    assert!(!d.reload(), "mode tidak dikenal ditolak");
    assert_eq!(d.mode(), Mode::Fast);
}

#[test]
fn start_fails_clearly_on_invalid_config() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    fs::write(env.state.join("config.json"), "{ rusak").unwrap();
    assert!(Daemon::new(env.options()).is_err());
}

#[test]
fn launch_boost_raises_max_then_returns_to_mode() {
    let env = Env::new(&function_with_boost(), "", "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!(env.max0(), "1804800");

    assert_eq!(d.on_top_app(), Some(Duration::from_millis(400)));
    assert!(d.boost_active());
    assert_eq!(env.max0(), "1958400");
    // Pemicu berulang saat boost aktif hanya memperpanjang timer, tanpa tulis ulang.
    assert_eq!(d.on_top_app(), Some(Duration::from_millis(400)));

    d.on_boost_expired();
    assert!(!d.boost_active());
    assert_eq!(env.max0(), "1804800");
    d.on_boost_expired(); // idempoten
    assert_eq!(env.max0(), "1804800");
}

#[test]
fn launch_boost_disabled_returns_none() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!(d.on_top_app(), None);
    assert_eq!(env.max0(), "1804800");
}

#[test]
fn zero_boost_duration_is_rejected_by_config_check() {
    // Durasi 0 akan mematikan timerfd dan membuat boost menempel; ditolak sejak validasi
    // (Timer::arm_once juga memaksa minimal 1 ms sebagai lapis kedua).
    let f = function_with_boost().replace("400", "0");
    let env = Env::new(&f, "", "balance");
    let err = Daemon::new(env.options()).err().expect("harus gagal");
    assert!(err.contains("boost_rate_limit_ms"), "{err}");
}

fn set_screen(env: &Env, brightness: u32) {
    put(&env.root, "sys/class/backlight/panel0-backlight/brightness", &format!("{brightness}\n"));
}

#[test]
fn auto_mode_lowers_on_screen_off_and_returns_on_screen_on() {
    let env = Env::new(FULL_FUNCTION, AUTO, "balance");
    set_screen(&env, 800);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!(d.effective_mode(), Mode::Balance);
    assert!(!d.on_poll(), "tidak ada perubahan");

    set_screen(&env, 0);
    assert!(d.on_poll());
    assert_eq!((d.mode(), d.effective_mode()), (Mode::Balance, Mode::Powersave));
    assert_eq!(env.max0(), "1113600");

    set_screen(&env, 500);
    assert!(d.on_poll());
    assert_eq!(d.effective_mode(), Mode::Balance);
    assert_eq!(env.max0(), "1804800");
}

#[test]
fn auto_mode_low_battery_and_charging() {
    let env = Env::new(FULL_FUNCTION, AUTO, "performance");
    // performance tidak ada di config uji -> pakai balance sebagai pilihan pengguna
    env.set_mode("balance");
    put(&env.root, "sys/class/power_supply/battery/capacity", "50\n");
    put(&env.root, "sys/class/power_supply/battery/status", "Discharging\n");
    set_screen(&env, 800);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();

    put(&env.root, "sys/class/power_supply/battery/capacity", "19\n");
    assert!(d.on_poll());
    assert_eq!(d.effective_mode(), Mode::Powersave);

    put(&env.root, "sys/class/power_supply/battery/status", "Charging\n");
    assert!(d.on_poll());
    assert_eq!(d.effective_mode(), Mode::Balance);
}

#[test]
fn auto_mode_needs_target_mode_section() {
    let env = Env::new(FULL_FUNCTION, AUTO, "balance");
    let text = fs::read_to_string(env.state.join("config.json")).unwrap();
    // Buang section powersave: aturan menunjuk mode yang tidak ada.
    let start = text.find("\"powersave\": {").unwrap();
    let end = text.find("\"balance\": {").unwrap();
    fs::write(env.state.join("config.json"), format!("{}{}", &text[..start], &text[end..])).unwrap();
    let err = Daemon::new(env.options()).err().expect("harus gagal");
    assert!(err.contains("AutoMode.ScreenOff.mode"), "{err}");
}

#[test]
fn reload_cancels_active_boost_and_shutdown_restores_everything() {
    let env = Env::new(&function_with_boost(), "", "balance");
    let before = tree(&env.root);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    d.on_top_app();
    assert!(d.boost_active());
    d.cancel_boost();
    assert!(d.reload());
    assert!(!d.boost_active());
    assert_eq!(env.max0(), "1804800");

    d.shutdown();
    assert_eq!(tree(&env.root), before);
    assert!(!env.state.join("snapshot.json").exists());
}

#[test]
fn shutdown_without_restore_keeps_values_and_snapshot() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut o = env.options();
    o.restore_on_exit = false;
    let mut d = Daemon::new(o).unwrap();
    d.apply_all();
    d.shutdown();
    assert_eq!(env.max0(), "1804800");
    assert!(env.state.join("snapshot.json").exists());
}

#[test]
fn dry_run_daemon_touches_nothing() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let before = tree(&env.root);
    let mut o = env.options();
    o.dry_run = true;
    let mut d = Daemon::new(o).unwrap();
    d.apply_all();
    d.shutdown();
    assert_eq!(tree(&env.root), before);
    assert!(!env.state.join("snapshot.json").exists());
}

// ---------------------------------------------------------------- proses nyata

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_daemon(env: &Env, extra: &[&str]) -> Proc {
    let child = Command::new(env!("CARGO_BIN_EXE_ctsd"))
        .args(["run", "--root", env.root.to_str().unwrap(), "--dir", env.state.to_str().unwrap()])
        .args(["--lock", env.state.join("ctsd.lock").to_str().unwrap()])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Proc(child)
}

fn wait_until(what: &str, env: &Env, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = fs::read_to_string(env.state.join("log.txt")).unwrap_or_default();
    panic!("timeout menunggu: {what}\n--- log.txt ---\n{log}");
}

fn kill(p: &Proc, sig: i32) {
    assert_eq!(unsafe { libc::kill(p.0.id() as i32, sig) }, 0);
}

fn wait_exit(p: &mut Proc) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Some(status) = p.0.try_wait().unwrap() {
            return status.code().unwrap_or(-1);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("proses tidak berhenti");
}

#[test]
fn process_reacts_to_files_boost_signals_and_restores_on_sigterm() {
    let env = Env::new(&function_with_boost(), "", "balance");
    let before = tree(&env.root);
    let mut p = spawn_daemon(&env, &[]);

    wait_until("mode balance diterapkan", &env, || env.max0() == "1804800");

    // Instance kedua ditolak.
    let second = Command::new(env!("CARGO_BIN_EXE_ctsd"))
        .args(["run", "--root", env.root.to_str().unwrap(), "--dir", env.state.to_str().unwrap()])
        .args(["--lock", env.state.join("ctsd.lock").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("sudah berjalan"), "{:?}", second);

    // Perubahan mode.txt (inotify).
    env.set_mode("fast");
    wait_until("mode fast", &env, || env.max0() == "1958400");

    // Config rusak tidak mematikan daemon; mode lama tetap.
    fs::write(env.state.join("config.json"), "{ rusak").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(p.0.try_wait().unwrap().is_none(), "daemon harus tetap hidup");
    assert_eq!(env.max0(), "1958400");
    fs::write(env.state.join("config.json"), config_json(&function_with_boost())).unwrap();
    env.set_mode("balance");
    wait_until("kembali ke balance", &env, || env.max0() == "1804800");

    // LaunchBoost lewat event top-app, lalu kedaluwarsa lewat timerfd.
    fs::write(env.root.join("dev/cpuset/top-app/cgroup.procs"), "1234\n").unwrap();
    wait_until("boost aktif", &env, || env.max0() == "1958400");
    wait_until("boost berakhir", &env, || env.max0() == "1804800");

    // SIGHUP = reload, bukan berhenti.
    kill(&p, libc::SIGHUP);
    std::thread::sleep(Duration::from_millis(300));
    assert!(p.0.try_wait().unwrap().is_none());

    // SIGTERM = berhenti bersih + restore penuh.
    kill(&p, libc::SIGTERM);
    assert_eq!(wait_exit(&mut p), 0);
    let mut after = tree(&env.root);
    let mut expect = before;
    // cgroup.procs dibuat oleh test sendiri, bukan oleh daemon.
    after.retain(|(path, _)| !path.ends_with("top-app/cgroup.procs"));
    expect.retain(|(path, _)| !path.ends_with("top-app/cgroup.procs"));
    assert_eq!(after, expect);
    assert!(!env.state.join("snapshot.json").exists());
}

#[test]
fn process_sigint_and_no_restore_flag() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut p = spawn_daemon(&env, &["--no-restore"]);
    wait_until("diterapkan", &env, || env.max0() == "1804800");
    kill(&p, libc::SIGINT);
    assert_eq!(wait_exit(&mut p), 0);
    assert_eq!(env.max0(), "1804800", "tanpa restore, nilai tetap");
    assert!(env.state.join("snapshot.json").exists());

    // Setelah berhenti, lock bebas: instance baru bisa jalan dan memakai snapshot lama.
    let mut p2 = spawn_daemon(&env, &[]);
    wait_until("instance baru hidup", &env, || fs::read_to_string(env.state.join("log.txt")).is_ok_and(|l| l.matches("mulai").count() >= 2));
    kill(&p2, libc::SIGTERM);
    assert_eq!(wait_exit(&mut p2), 0);
    // Nilai asli dari proses pertama dikembalikan (bukan hasil tulis proses pertama).
    assert_eq!(env.max0(), "1958400");
}

#[test]
fn process_exits_1_on_invalid_config() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    fs::write(env.state.join("config.json"), "{ rusak").unwrap();
    let mut p = spawn_daemon(&env, &[]);
    assert_eq!(wait_exit(&mut p), 1);
}

// ---------------------------------------------------------------- profil aplikasi (M10)

const APPS: &str = r#""AppProfiles": {"enable": true, "apps": {"com.game.x": "fast", "com.reader.y": "powersave"}},"#;

fn set_top_app(env: &Env, procs: &[(u32, &str)]) {
    let pids: Vec<String> = procs.iter().map(|(p, _)| p.to_string()).collect();
    put(&env.root, "dev/cpuset/top-app/cgroup.procs", &format!("{}\n", pids.join("\n")));
    for (pid, name) in procs {
        put(&env.root, &format!("proc/{pid}/cmdline"), &format!("{name}\0"));
    }
}

#[test]
fn app_profile_overrides_user_mode_while_app_is_in_front() {
    let env = Env::new(&function_with_boost(), APPS, "balance");
    set_top_app(&env, &[(100, "com.android.systemui")]);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!((d.app_mode(), d.effective_mode()), (None, Mode::Balance));
    assert_eq!(env.max0(), "1804800");

    set_top_app(&env, &[(100, "com.android.systemui"), (200, "com.game.x:ui")]);
    assert_eq!(d.on_top_app(), Some(Duration::from_millis(400)));
    assert_eq!(d.foreground_app(), Some("com.game.x"));
    assert_eq!((d.mode(), d.app_mode(), d.effective_mode()), (Mode::Balance, Some(Mode::Fast), Mode::Fast));
    // Mode fast diterapkan dan boost (yang sama dengan max fast di config uji) aktif di atasnya.
    assert_eq!(env.max0(), "1958400");
    assert!(d.boost_active());

    set_top_app(&env, &[(300, "com.reader.y")]);
    d.on_top_app();
    assert_eq!(d.effective_mode(), Mode::Powersave);

    // Kembali ke launcher: mode pilihan pengguna kembali.
    set_top_app(&env, &[(100, "com.android.systemui")]);
    d.on_top_app();
    d.on_boost_expired();
    assert_eq!((d.app_mode(), d.effective_mode()), (None, Mode::Balance));
    assert_eq!(env.max0(), "1804800");
}

#[test]
fn app_profile_works_without_launch_boost_and_via_poll() {
    let env = Env::new(FULL_FUNCTION, APPS, "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    set_top_app(&env, &[(200, "com.game.x")]);
    assert_eq!(d.on_top_app(), None, "tanpa LaunchBoost tidak ada timer");
    assert_eq!(d.effective_mode(), Mode::Fast);

    set_top_app(&env, &[(300, "com.reader.y")]);
    assert!(d.on_poll(), "polling juga mengikuti perpindahan aplikasi");
    assert_eq!(d.effective_mode(), Mode::Powersave);
    assert!(!d.on_poll(), "tanpa perubahan tidak menulis ulang");
}

#[test]
fn auto_mode_still_lowers_app_profile() {
    let env = Env::new(FULL_FUNCTION, &format!("{AUTO}{APPS}"), "balance");
    put(&env.root, "sys/class/power_supply/battery/capacity", "10\n");
    put(&env.root, "sys/class/power_supply/battery/status", "Discharging\n");
    set_screen(&env, 800);
    set_top_app(&env, &[(200, "com.game.x")]);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!(d.app_mode(), Some(Mode::Fast));
    assert_eq!(d.effective_mode(), Mode::Powersave, "baterai rendah menurunkan mode game");
}

#[test]
fn app_profile_validation() {
    let env = Env::new(FULL_FUNCTION, r#""AppProfiles": {"enable": true, "apps": {"bad/name": "fast"}},"#, "balance");
    let err = Daemon::new(env.options()).err().expect("harus gagal");
    assert!(err.contains("nama paket"), "{err}");
    let env = Env::new(FULL_FUNCTION, r#""AppProfiles": {"enable": true, "apps": {"com.a": "turbo"}},"#, "balance");
    assert!(Daemon::new(env.options()).is_err());
}

#[test]
fn status_json_tracks_state_and_is_removed_on_shutdown() {
    let env = Env::new(FULL_FUNCTION, APPS, "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    let st = ctsd::status::read(&env.state.join("status.json")).expect("status ditulis");
    assert_eq!((st.mode.as_str(), st.effective_mode.as_str(), st.pid), ("balance", "balance", std::process::id()));
    assert!(st.snapshot_nodes > 20 && st.last_apply_written > 0 && st.last_apply_failed == 0);

    set_top_app(&env, &[(200, "com.game.x")]);
    d.on_top_app();
    let st = ctsd::status::read(&env.state.join("status.json")).unwrap();
    assert_eq!((st.app_mode.as_deref(), st.effective_mode.as_str()), (Some("fast"), "fast"));
    assert_eq!(st.foreground_app.as_deref(), Some("com.game.x"));

    d.shutdown();
    assert!(!env.state.join("status.json").exists());
}

// ---------------------------------------------------------------- perintah kontrol (proses nyata)

fn ctsd_cmd(env: &Env, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ctsd"))
        .args(args)
        .args(["--dir", env.state.to_str().unwrap(), "--lock", env.state.join("ctsd.lock").to_str().unwrap()])
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn control_commands_against_running_daemon() {
    let env = Env::new(&function_with_boost(), APPS, "balance");

    // Belum berjalan.
    let (code, out, _) = ctsd_cmd(&env, &["status"]);
    assert_eq!((code, out.trim()), (1, "tidak berjalan"));
    let (code, _, err) = ctsd_cmd(&env, &["reload"]);
    assert_eq!(code, 1);
    assert!(err.contains("tidak berjalan"), "{err}");

    // set-mode tanpa daemon: menulis mode.txt, menolak mode yang tidak ada.
    let (code, out, _) = ctsd_cmd(&env, &["set-mode", "fast"]);
    assert_eq!(code, 0);
    assert!(out.contains("tidak berjalan"), "{out}");
    assert_eq!(get_state(&env, "mode.txt"), "fast");
    let (code, _, err) = ctsd_cmd(&env, &["set-mode", "performance"]);
    assert_eq!(code, 1, "performance tidak ada di config uji");
    assert!(err.contains("ditolak"), "{err}");
    assert_eq!(get_state(&env, "mode.txt"), "fast", "mode.txt tidak berubah saat ditolak");
    let (code, _, _) = ctsd_cmd(&env, &["set-mode", "turbo"]);
    assert_eq!(code, 2);

    let mut p = spawn_daemon(&env, &[]);
    wait_until("mode fast dari mode.txt", &env, || env.max0() == "1958400");

    // status (teks + JSON) saat berjalan.
    wait_until("status.json ada", &env, || env.state.join("status.json").exists());
    let (code, out, _) = ctsd_cmd(&env, &["status"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("berjalan") && out.contains("mode fast"), "{out}");
    let (code, out, _) = ctsd_cmd(&env, &["status", "--json"]);
    assert_eq!(code, 0);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["running"], true);
    assert_eq!(v["pid"], p.0.id());
    assert_eq!(v["status"]["effective_mode"], "fast");

    // set-mode saat berjalan -> daemon memuat ulang lewat inotify.
    let (code, out, _) = ctsd_cmd(&env, &["set-mode", "balance"]);
    assert_eq!(code, 0);
    assert!(out.contains("memuat ulang otomatis"), "{out}");
    wait_until("balance", &env, || env.max0() == "1804800");

    // Profil aplikasi lewat event top-app pada proses nyata.
    set_top_app(&env, &[(200, "com.game.x")]);
    wait_until("profil game", &env, || {
        ctsd::status::read(&env.state.join("status.json")).is_some_and(|s| s.foreground_app.as_deref() == Some("com.game.x"))
    });

    // reload (SIGHUP) tidak mematikan; stop (SIGTERM) berhenti bersih.
    let (code, _, _) = ctsd_cmd(&env, &["reload"]);
    assert_eq!(code, 0);
    std::thread::sleep(Duration::from_millis(200));
    assert!(p.0.try_wait().unwrap().is_none());
    let (code, out, _) = ctsd_cmd(&env, &["stop"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(wait_exit(&mut p), 0);
    assert!(!env.state.join("status.json").exists());
    let (code, _, _) = ctsd_cmd(&env, &["status"]);
    assert_eq!(code, 1);
}

fn get_state(env: &Env, name: &str) -> String {
    fs::read_to_string(env.state.join(name)).unwrap().trim().to_owned()
}

// ---------------------------------------------------------------- layar (event sysfs)

fn set_panel(env: &Env, bl_power: u32, brightness: u32) {
    put(&env.root, "sys/class/backlight/panel0-backlight/bl_power", &format!("{bl_power}\n"));
    put(&env.root, "sys/class/backlight/panel0-backlight/brightness", &format!("{brightness}\n"));
}

#[test]
fn screen_event_uses_bl_power_and_applies_immediately() {
    let env = Env::new(FULL_FUNCTION, AUTO, "balance");
    set_panel(&env, 0, 111);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert!(!d.on_screen_event(), "layar tidak berubah");

    set_panel(&env, 4, 0); // garnet: mati = bl_power 4, brightness 0
    assert!(d.on_screen_event());
    assert_eq!(d.effective_mode(), Mode::Powersave);
    assert_eq!(env.max0(), "1113600");
    assert!(!d.on_screen_event(), "event kedua tanpa perubahan tidak menulis ulang");

    set_panel(&env, 0, 0); // bl_power menang atas brightness
    assert!(d.on_screen_event());
    assert_eq!(d.effective_mode(), Mode::Balance);
}

#[test]
fn screen_event_is_ignored_when_rule_is_off() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    set_panel(&env, 0, 111);
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    set_panel(&env, 4, 0);
    assert!(!d.on_screen_event());
    assert_eq!(d.effective_mode(), Mode::Balance);
}

#[test]
fn screen_transitions_are_visible_in_log() {
    let env = Env::new(FULL_FUNCTION, AUTO, "balance");
    set_panel(&env, 0, 111);
    let mut opts = env.options();
    opts.foreground = false; // log ke berkas, seperti di perangkat
    let mut d = Daemon::new(opts).unwrap();
    d.apply_all();
    set_panel(&env, 4, 0);
    assert!(d.on_screen_event());
    let log = fs::read_to_string(env.state.join("log.txt")).unwrap();
    for needle in ["layar: nyala -> mati", "auto-mode: balance -> powersave (layar mati)", "powersave: c0=policy0"] {
        assert!(log.contains(needle), "log tanpa '{needle}':\n{log}");
    }
}

#[test]
fn daemon_never_touches_cpu_hotplug_and_poll_is_idle_without_rules() {
    let env = Env::new(FULL_FUNCTION, "", "balance");
    let mut d = Daemon::new(env.options()).unwrap();
    d.apply_all();
    assert_eq!(get(&env.root, "sys/devices/system/cpu/cpu7/online"), "1", "tidak ada hotplug");

    // Pihak lain mematikan cpu7: daemon tidak peduli dan tidak memperbaiki apa pun.
    put(&env.root, "sys/devices/system/cpu/cpu7/online", "0\n");
    assert!(!d.on_poll(), "tanpa AutoMode/AppProfiles polling tidak melakukan apa pun");
    assert_eq!(get(&env.root, "sys/devices/system/cpu/cpu7/online"), "0");
}
