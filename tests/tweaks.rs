//! Tweak statis (M6) dan snapshot/restore (M8) di atas sysfs palsu bergaya garnet.
//! Nilai awal node (mis. uclamp `max`, `sched_util_clamp_min` 1024) mengikuti dump perangkat;
//! node cpuset/kgsl/FEAS di sini adalah data uji karena strukturnya belum diukur di garnet.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::*;
use ctsd::apply::Writer;
use ctsd::config::{Config, Mode};
use ctsd::engine;
use ctsd::snapshot::Snapshot;
use ctsd::sysfs::Sys;
use ctsd::topology;

fn config(function: &str) -> Config {
    Config::parse(&config_json(function)).expect("config terparse").0
}

fn run_static(root: &Path, cfg: &Config) -> Vec<(String, String)> {
    let sys = Sys::with_root(root);
    let log = quiet();
    let mut w = Writer::new(&sys, &log).with_trace();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    engine::apply_static(&mut w, cfg);
    // cpuset/uclamp ditulis saat penerapan mode (bisa dioverride per mode).
    engine::apply_mode(&mut w, &topo, cfg, Mode::Balance, &slots);
    let (_, trace) = w.into_parts();
    trace.into_iter().map(|t| (t.path, t.value)).collect()
}

#[test]
fn cpuset_writes_five_groups_and_respects_enable() {
    let root = device();
    run_static(&root, &config(FULL_FUNCTION));
    assert_eq!(get(&root, "dev/cpuset/top-app/cpus"), "0-7");
    assert_eq!(get(&root, "dev/cpuset/foreground/cpus"), "0-6");
    assert_eq!(get(&root, "dev/cpuset/restricted/cpus"), "0-4");
    assert_eq!(get(&root, "dev/cpuset/system-background/cpus"), "0-1");
    assert_eq!(get(&root, "dev/cpuset/background/cpus"), "0-1");

    let root = device();
    let off = FULL_FUNCTION.replace(r#""Cpuset": {"enable": true"#, r#""Cpuset": {"enable": false"#);
    let trace = run_static(&root, &config(&off));
    assert!(trace.iter().all(|(p, _)| !p.ends_with("/cpus")), "{trace:?}");
    assert_eq!(get(&root, "dev/cpuset/foreground/cpus"), "0-7");
}

#[test]
fn uclamp_uses_percent_and_max_keyword() {
    let root = device();
    run_static(&root, &config(FULL_FUNCTION));
    assert_eq!(get(&root, "dev/cpuctl/background/cpu.uclamp.max"), "44.92");
    assert_eq!(get(&root, "dev/cpuctl/system-background/cpu.uclamp.max"), "44.92");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.max"), "max");
    assert_eq!(get(&root, "dev/cpuctl/background/cpu.uclamp.min"), "0.00");
}

#[test]
fn uclamp_raising_min_above_current_max_writes_max_first() {
    let root = device();
    put(&root, "dev/cpuctl/top-app/cpu.uclamp.max", "20.00\n");
    let f = FULL_FUNCTION
        .replace(r#""top_app_min": "0", "top_app_max": "1024""#, r#""top_app_min": "512", "top_app_max": "1024""#);
    let trace = run_static(&root, &config(&f));
    let pos = |needle: &str| trace.iter().position(|(p, _)| p.ends_with(needle)).unwrap();
    assert!(pos("top-app/cpu.uclamp.max") < pos("top-app/cpu.uclamp.min"), "{trace:?}");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.min"), "50.00");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.max"), "max");
}

#[test]
fn scheduler_cfs_knobs_missing_on_6_6_but_others_apply() {
    let root = device();
    let sys = Sys::with_root(&root);
    let log = quiet();
    let mut w = Writer::new(&sys, &log).with_trace();
    let cfg = config(FULL_FUNCTION);
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    engine::apply_static(&mut w, &cfg);
    // pelt/rt_default ditulis saat penerapan mode (bisa dioverride per mode), bukan di apply_static.
    engine::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &slots);
    let (report, trace) = w.into_parts();

    assert_eq!(get(&root, "proc/sys/kernel/sched_util_clamp_min"), "0");
    assert_eq!(get(&root, "proc/sys/kernel/sched_util_clamp_max"), "1024");
    assert_eq!(get(&root, "proc/sys/kernel/sched_energy_aware"), "0");
    assert_eq!(get(&root, "proc/sys/kernel/sched_schedstats"), "0");
    assert_eq!(get(&root, "proc/sys/kernel/sched_pelt_multiplier"), "2");
    assert_eq!(get(&root, "proc/sys/kernel/sched_util_clamp_min_rt_default"), "0");
    // Knob CFS lama (sudah dihapus dari daemon) tidak boleh disentuh sama sekali, bahkan bila config lama menyebutnya.
    for knob in ["sched_latency_ns", "sched_min_granularity_ns", "sched_wakeup_granularity_ns", "sched_migration_cost_ns", "sched_nr_migrate"] {
        assert!(!root.join("proc/sys/kernel").join(knob).exists(), "tidak boleh dibuat: {knob}");
        assert!(!trace.iter().any(|t| t.path.ends_with(knob)), "tidak boleh ditulis: {knob}");
    }
    assert!(report.ok(), "node hilang bukan kegagalan: {report:?}");
}

#[test]
fn legacy_config_with_cfs_knobs_never_writes_them() {
    // Config 8s Gen 4 asli memuat sched_latency_ns dkk (nilai berisi). Daemon tidak boleh menulisnya,
    // bahkan bila node-nya kebetulan ada (mis. kernel lain): fitur ini sengaja dihapus.
    let legacy = include_str!("fixtures/legacy_config.json");
    assert!(legacy.contains("sched_latency_ns"), "fixture harus memuat knob lama");
    let root = device();
    for knob in ["sched_latency_ns", "sched_min_granularity_ns", "sched_wakeup_granularity_ns", "sched_migration_cost_ns", "sched_nr_migrate"] {
        put(&root, &format!("proc/sys/kernel/{knob}"), "7\n");
    }
    let cfg = Config::parse(legacy).expect("terparse").0;
    assert!(cfg.function.scheduler.enable);
    let trace = run_static(&root, &cfg);
    assert!(trace.iter().any(|(p, _)| p.ends_with("sched_util_clamp_max")), "scheduler tetap berjalan");
    for knob in ["sched_latency_ns", "sched_min_granularity_ns", "sched_wakeup_granularity_ns", "sched_migration_cost_ns", "sched_nr_migrate"] {
        assert_eq!(get(&root, &format!("proc/sys/kernel/{knob}")), "7", "{knob} tidak boleh berubah");
        assert!(!trace.iter().any(|(p, _)| p.ends_with(knob)), "{knob} tidak boleh ditulis");
    }
}

#[test]
fn sysctl_clamp_pair_order_when_lowering_max_below_current_min() {
    let root = device();
    put(&root, "proc/sys/kernel/sched_util_clamp_min", "800\n");
    put(&root, "proc/sys/kernel/sched_util_clamp_max", "1024\n");
    let f = FULL_FUNCTION
        .replace(r#""sched_util_clamp_min": "0", "sched_util_clamp_max": "1024""#, r#""sched_util_clamp_min": "100", "sched_util_clamp_max": "500""#);
    let trace = run_static(&root, &config(&f));
    let pos = |needle: &str| trace.iter().position(|(p, _)| p.ends_with(needle)).unwrap();
    assert!(pos("sched_util_clamp_min") < pos("sched_util_clamp_max"), "{trace:?}");
    assert_eq!(get(&root, "proc/sys/kernel/sched_util_clamp_min"), "100");
    assert_eq!(get(&root, "proc/sys/kernel/sched_util_clamp_max"), "500");
}

#[test]
fn load_balancing_touches_root_and_child_dirs_only() {
    let root = device();
    run_static(&root, &config(FULL_FUNCTION));
    assert_eq!(get(&root, "dev/cpuset/sched_load_balance"), "1");
    assert_eq!(get(&root, "dev/cpuset/memory_migrate"), "0");
    for g in ["top-app", "foreground", "background", "system-background", "restricted"] {
        assert_eq!(get(&root, &format!("dev/cpuset/{g}/sched_load_balance")), "1");
        // node yang tidak ada di anak tidak dibuat
        assert!(!root.join(format!("dev/cpuset/{g}/memory_migrate")).exists());
    }
}

#[test]
fn load_balancing_off_leaves_everything() {
    let root = device();
    let f = FULL_FUNCTION.replace(r#""LoadBalancing": {"enable": true}"#, r#""LoadBalancing": {"enable": false}"#);
    run_static(&root, &config(&f));
    assert_eq!(get(&root, "dev/cpuset/sched_load_balance"), "0");
}

#[test]
fn gpu_locks_to_lowest_level_only_when_enabled() {
    let root = device();
    run_static(&root, &config(FULL_FUNCTION));
    let k = "sys/class/kgsl/kgsl-3d0";
    assert_eq!(get(&root, &format!("{k}/default_pwrlevel")), "6");
    assert_eq!(get(&root, &format!("{k}/min_pwrlevel")), "6");
    assert_eq!(get(&root, &format!("{k}/max_pwrlevel")), "0");
    assert_eq!(get(&root, &format!("{k}/throttling")), "0");
    assert_eq!(get(&root, &format!("{k}/force_bus_on")), "0");
    assert_eq!(get(&root, &format!("{k}/bus_split")), "1");

    let root = device();
    let off = FULL_FUNCTION.replace(r#""DisableGpuBoost": {"enable": true}"#, r#""DisableGpuBoost": {"enable": false}"#);
    run_static(&root, &config(&off));
    assert_eq!(get(&root, &format!("{k}/default_pwrlevel")), "2");
}

#[test]
fn gpu_without_level_count_is_skipped() {
    let root = device();
    fs::remove_file(root.join("sys/class/kgsl/kgsl-3d0/num_pwrlevels")).unwrap();
    let trace = run_static(&root, &config(FULL_FUNCTION));
    assert!(trace.iter().all(|(p, _)| !p.contains("kgsl")), "{trace:?}");
    assert_eq!(get(&root, "sys/class/kgsl/kgsl-3d0/default_pwrlevel"), "2");
}

#[test]
fn feas_follows_official_reset_and_compares_as_bool() {
    let feas = "sys/module/perfmgr/parameters/perfmgr_enable";
    let sys_for = |root: &Path| Sys::with_root(root);

    // Balance: FEAS mati, sudah "N" -> tidak ditulis.
    let root = device();
    let cfg = config(FULL_FUNCTION);
    let sys = sys_for(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_trace();
    engine::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &slots);
    let (_, trace) = w.into_parts();
    assert!(trace.iter().all(|t| t.path != format!("/{feas}") && !t.path.ends_with("perfmgr_enable")), "{trace:?}");
    assert_eq!(get(&root, feas), "N");

    // fast + OfficialMode: reset + FEAS nyala, governor bawaan, tanpa tunable.
    let root = device();
    let official = FULL_FUNCTION.replace(r#""OfficialMode": {"enable": false}"#, r#""OfficialMode": {"enable": true}"#);
    let cfg = config(&official);
    let sys = sys_for(&root);
    let mut w = Writer::new(&sys, &log);
    engine::apply_mode(&mut w, &topo, &cfg, Mode::Fast, &slots);
    assert_eq!(get(&root, feas), "1");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy0/scaling_min_freq"), "691200");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_max_freq"), "2400000");
}

#[test]
fn no_feas_node_is_a_noop() {
    let root = device();
    fs::remove_file(root.join("sys/module/perfmgr/parameters/perfmgr_enable")).unwrap();
    let sys = Sys::with_root(&root);
    let log = quiet();
    let mut w = Writer::new(&sys, &log).with_trace();
    assert_eq!(ctsd::tweaks::set_feas(&mut w, true), None);
    assert!(w.trace().is_empty());
}

fn apply_live(root: &Path, cfg: &Config, mode: Mode, snap: Snapshot) -> Snapshot {
    let sys = Sys::with_root(root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_snapshot(snap);
    engine::apply_static(&mut w, cfg);
    engine::apply_mode(&mut w, &topo, cfg, mode, &slots);
    w.take_snapshot().unwrap()
}

#[test]
fn snapshot_then_restore_returns_every_node_to_original() {
    let root = device();
    let before = tree(&root);
    let cfg = config(FULL_FUNCTION);

    let snap = apply_live(&root, &cfg, Mode::Balance, Snapshot::new("boot-1"));
    let changed = tree(&root);
    assert_ne!(before, changed, "apply harus mengubah sesuatu");
    assert!(snap.len() > 20, "snapshot terlalu kecil: {}", snap.len());
    // tulis min dulu lalu max: urutan catat = urutan tulis pertama
    assert_eq!(snap.get("/dev/cpuctl/background/cpu.uclamp.max"), Some("max"));
    assert_eq!(snap.get("/proc/sys/kernel/sched_util_clamp_min"), Some("1024"));

    let sys = Sys::with_root(&root);
    let report = snap.restore(&sys, &quiet());
    assert!(report.ok());
    assert_eq!(tree(&root), before);
}

#[test]
fn snapshot_keeps_first_original_across_reapply_and_process_restart() {
    let root = device();
    let before = tree(&root);
    let dir = fresh_dir("snapfile");
    let file = dir.join("snapshot.json");
    let log = quiet();

    // Proses 1: mode balance, simpan, lalu "crash".
    let cfg = config(FULL_FUNCTION);
    let mut snap = apply_live(&root, &cfg, Mode::Balance, Snapshot::new("boot-1"));
    snap.save(&file).unwrap();

    // Proses 2: start ulang, mode fast. Nilai "asli" tidak boleh menjadi hasil tulis proses 1.
    let resumed = Snapshot::load_or_new(&file, "boot-1", &log);
    assert_eq!(resumed.len(), snap.len());
    let snap2 = apply_live(&root, &cfg, Mode::Fast, resumed);
    assert_eq!(snap2.get("/sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq"), Some("1958400"));
    assert_eq!(snap2.get("/sys/devices/system/cpu/cpufreq/policy0/walt/up_rate_limit_us"), Some("1000"));

    assert!(snap2.restore(&Sys::with_root(&root), &log).ok());
    assert_eq!(tree(&root), before);
}

#[test]
fn dry_run_neither_modifies_nor_records() {
    let root = device();
    let before = tree(&root);
    let cfg = config(FULL_FUNCTION);
    let sys = Sys::with_root(&root).dry_run(true);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_snapshot(Snapshot::new("boot-1")).with_trace();
    engine::apply_static(&mut w, &cfg);
    engine::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &slots);
    assert!(w.snapshot().unwrap().is_empty());
    assert!(w.trace().iter().any(|t| t.outcome == ctsd::sysfs::Outcome::Written));
    assert_eq!(tree(&root), before);
}

// ---- CLI end-to-end ----

fn ctsd(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ctsd")).args(args).output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn cli_apply_live_then_restore_roundtrip() {
    let root = device();
    let state = fresh_dir("state");
    fs::write(state.join("config.json"), config_json(FULL_FUNCTION)).unwrap();
    fs::write(state.join("mode.txt"), "balance").unwrap();
    let (r, d) = (root.to_str().unwrap(), state.to_str().unwrap());
    let before = tree(&root);

    // Dry-run: tidak mengubah apa pun, tidak membuat snapshot.
    let (code, out) = ctsd(&["apply", "--root", r, "--dir", d]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("DRY-RUN"), "{out}");
    assert!(out.contains("akan tulis /dev/cpuctl/background/cpu.uclamp.max <- 44.92"), "{out}");
    assert_eq!(tree(&root), before);
    assert!(!state.join("snapshot.json").exists());

    // Live.
    let (code, out) = ctsd(&["apply", "--root", r, "--dir", d, "--live"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("snapshot:"), "{out}");
    assert!(state.join("snapshot.json").exists());
    assert_eq!(get(&root, "dev/cpuctl/background/cpu.uclamp.max"), "44.92");

    // Dry-run restore: melaporkan, tidak mengubah, snapshot tetap ada.
    let after_apply = tree(&root);
    let (code, out) = ctsd(&["restore", "--root", r, "--dir", d]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("DRY-RUN restore"), "{out}");
    assert_eq!(tree(&root), after_apply);
    assert!(state.join("snapshot.json").exists());

    // Restore sungguhan.
    let (code, out) = ctsd(&["restore", "--root", r, "--dir", d, "--live"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(tree(&root), before);
    assert!(!state.join("snapshot.json").exists());

    // Restore tanpa snapshot: bukan error.
    let (code, out) = ctsd(&["restore", "--root", r, "--dir", d, "--live"]);
    assert_eq!(code, 0);
    assert!(out.contains("tidak ada snapshot"), "{out}");
}

fn switch_mode(root: &Path, cfg: &Config, mode: Mode, snap: Snapshot) -> Snapshot {
    let sys = Sys::with_root(root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_snapshot(snap);
    engine::apply_mode(&mut w, &topo, cfg, mode, &slots);
    w.take_snapshot().unwrap()
}

const PELT: &str = "proc/sys/kernel/sched_pelt_multiplier";
const RT_MIN: &str = "proc/sys/kernel/sched_util_clamp_min_rt_default";

fn with_mode_scheduler(function: &str, mode: &str, body: &str) -> Config {
    let json = config_json(function).replace(
        &format!(r#""{mode}": {{"#),
        &format!(r#""{mode}": {{"Scheduler": {{{body}}},"#),
    );
    Config::parse(&json).expect("config terparse").0
}

#[test]
fn pelt_and_rt_default_follow_the_active_mode() {
    let root = device();
    // global: pelt 2 / rt 0 (FULL_FUNCTION); powersave menimpa pelt=4; fast menimpa rt=512.
    let cfg = with_mode_scheduler(FULL_FUNCTION, "powersave", r#""sched_pelt_multiplier": "4""#);
    let json = config_json(FULL_FUNCTION).replace(
        r#""fast": {"#,
        r#""fast": {"Scheduler": {"sched_util_clamp_min_rt_default": "512"},"#,
    );
    let cfg = {
        // gabungkan dua override ke satu config
        let mut c = cfg;
        let f = Config::parse(&json).unwrap().0;
        c.modes[Mode::Fast.index()].scheduler = f.profile(Mode::Fast).scheduler;
        c
    };
    assert_eq!(cfg.profile(Mode::Powersave).scheduler.pelt_multiplier, Some(4));
    assert_eq!(cfg.profile(Mode::Balance).scheduler.pelt_multiplier, None);

    let snap = apply_live(&root, &cfg, Mode::Powersave, Snapshot::new("boot-1"));
    assert_eq!(get(&root, PELT), "4");
    assert_eq!(get(&root, RT_MIN), "0", "rt_default ikut global");

    let snap = switch_mode(&root, &cfg, Mode::Balance, snap);
    assert_eq!(get(&root, PELT), "2", "tanpa override kembali ke global");
    assert_eq!(get(&root, RT_MIN), "0");

    let snap = switch_mode(&root, &cfg, Mode::Fast, snap);
    assert_eq!(get(&root, PELT), "2");
    assert_eq!(get(&root, RT_MIN), "512");

    let snap = switch_mode(&root, &cfg, Mode::Powersave, snap);
    assert_eq!(get(&root, PELT), "4");
    assert_eq!(get(&root, RT_MIN), "0");

    // Snapshot tetap memegang nilai asli kernel (1 / 1024), bukan nilai tulis kita.
    assert_eq!(snap.get("/proc/sys/kernel/sched_pelt_multiplier"), Some("1"));
    assert_eq!(snap.get("/proc/sys/kernel/sched_util_clamp_min_rt_default"), Some("1024"));
}

#[test]
fn mode_without_override_and_without_global_restores_kernel_default() {
    let root = device();
    // Global tidak diatur; hanya powersave yang punya override.
    let f = FULL_FUNCTION
        .replace(r#""sched_pelt_multiplier": "2", "sched_util_clamp_min_rt_default": "0","#, "");
    assert!(!f.contains("sched_pelt_multiplier"));
    let cfg = with_mode_scheduler(&f, "powersave", r#""sched_pelt_multiplier": "4", "sched_util_clamp_min_rt_default": "0""#);

    // Mulai di balance: tidak ada yang ditulis, node utuh.
    let snap = apply_live(&root, &cfg, Mode::Balance, Snapshot::new("boot-1"));
    assert_eq!((get(&root, PELT).as_str(), get(&root, RT_MIN).as_str()), ("1", "1024"));
    assert!(snap.get("/proc/sys/kernel/sched_pelt_multiplier").is_none(), "belum pernah ditulis");

    let snap = switch_mode(&root, &cfg, Mode::Powersave, snap);
    assert_eq!((get(&root, PELT).as_str(), get(&root, RT_MIN).as_str()), ("4", "0"));

    // Kembali ke balance: nilai asli kernel dipulihkan, bukan nilai powersave yang menempel.
    let _ = switch_mode(&root, &cfg, Mode::Balance, snap);
    assert_eq!((get(&root, PELT).as_str(), get(&root, RT_MIN).as_str()), ("1", "1024"));
}

#[test]
fn mode_scheduler_override_needs_scheduler_enabled_and_is_skipped_by_official_reset() {
    // Scheduler.enable=false: override per mode tidak berefek.
    let root = device();
    let off = FULL_FUNCTION.replace(r#""Scheduler": {"enable": true"#, r#""Scheduler": {"enable": false"#);
    let cfg = with_mode_scheduler(&off, "powersave", r#""sched_pelt_multiplier": "4""#);
    apply_live(&root, &cfg, Mode::Powersave, Snapshot::new("boot-1"));
    assert_eq!(get(&root, PELT), "1");

    // fast + OfficialMode: override mode fast diabaikan, nilai global tetap.
    let root = device();
    let official = FULL_FUNCTION.replace(r#""OfficialMode": {"enable": false}"#, r#""OfficialMode": {"enable": true}"#);
    let cfg = with_mode_scheduler(&official, "fast", r#""sched_pelt_multiplier": "4""#);
    assert_eq!(cfg.profile(Mode::Fast).scheduler.pelt_multiplier, Some(4));
    apply_live(&root, &cfg, Mode::Fast, Snapshot::new("boot-1"));
    assert_eq!(get(&root, PELT), "2");
}

// ---------------------------------------------------------------- knob per mode (modeset)

/// Sisipkan fragmen JSON ke awal `Switch.<mode>` pada config uji.
fn mode_json(json: String, mode: &str, fragment: &str) -> String {
    json.replace(&format!(r#""{mode}": {{"#), &format!(r#""{mode}": {{{fragment},"#))
}

fn parse(json: &str) -> Config {
    Config::parse(json).expect("config terparse").0
}

fn applied(root: &Path, cfg: &Config, mode: Mode, snap: Snapshot) -> (Snapshot, Vec<(String, String)>) {
    let sys = Sys::with_root(root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_snapshot(snap).with_trace();
    engine::apply_mode(&mut w, &topo, cfg, mode, &slots);
    let trace = w.trace().iter().map(|t| (t.path.clone(), t.value.clone())).collect();
    (w.take_snapshot().unwrap(), trace)
}

#[test]
fn cpuset_and_uclamp_override_per_mode_then_fall_back() {
    let root = device();
    // global: background kosong (tidak diatur); powersave menimpa background, top_app, dan top_app_max.
    let f = FULL_FUNCTION.replace(r#""system_background": "0-1", "background": "0-1""#, r#""system_background": "0-1", "background": """#);
    let json = mode_json(
        config_json(&f),
        "powersave",
        r#""Cpuset": {"top_app": "0-6", "background": "0"}, "Uclamp": {"top_app_max": "600"}"#,
    );
    let cfg = parse(&json);
    assert_eq!(cfg.profile(Mode::Powersave).cpuset.background.as_deref(), Some("0"));
    assert_eq!(cfg.profile(Mode::Powersave).uclamp.top_app.max, Some(600));

    let snap = apply_live(&root, &cfg, Mode::Powersave, Snapshot::new("boot-1"));
    assert_eq!(get(&root, "dev/cpuset/top-app/cpus"), "0-6");
    assert_eq!(get(&root, "dev/cpuset/background/cpus"), "0");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.max"), "58.59");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.min"), "0.00", "min ikut global");

    let (snap, _) = applied(&root, &cfg, Mode::Balance, snap);
    assert_eq!(get(&root, "dev/cpuset/top-app/cpus"), "0-7", "kembali ke global");
    assert_eq!(get(&root, "dev/cpuctl/top-app/cpu.uclamp.max"), "max");
    assert_eq!(get(&root, "dev/cpuset/background/cpus"), "0-7", "global kosong: nilai asli kernel dipulihkan");
    assert_eq!(snap.get("/dev/cpuset/background/cpus"), Some("0-7"), "snapshot tetap memegang nilai asli");
}

#[test]
fn walt_tunables_follow_the_mode_and_restore_originals() {
    let root = device();
    put(&root, "proc/sys/walt/sched_init_task_load", "10\n");
    put(&root, "proc/sys/walt/input_boost/input_boost_ms", "40\n");
    let f = FULL_FUNCTION.replace(r#""OfficialMode""#, r#""Walt": {"sched_init_task_load": "15"}, "OfficialMode""#);
    let json = mode_json(
        config_json(&f),
        "fast",
        r#""Walt": {"sched_init_task_load": "30", "input_boost/input_boost_ms": "100"}"#,
    );
    let cfg = parse(&json);
    let task_load = "proc/sys/walt/sched_init_task_load";
    let boost = "proc/sys/walt/input_boost/input_boost_ms";

    let snap = apply_live(&root, &cfg, Mode::Balance, Snapshot::new("boot-1"));
    assert_eq!((get(&root, task_load).as_str(), get(&root, boost).as_str()), ("15", "40"));
    let (snap, _) = applied(&root, &cfg, Mode::Fast, snap);
    assert_eq!((get(&root, task_load).as_str(), get(&root, boost).as_str()), ("30", "100"));
    let (snap, _) = applied(&root, &cfg, Mode::Balance, snap);
    assert_eq!((get(&root, task_load).as_str(), get(&root, boost).as_str()), ("15", "40"));
    assert_eq!(snap.get("/proc/sys/walt/input_boost/input_boost_ms"), Some("40"));

    // Node Walt yang tidak ada di perangkat dilewati tanpa kegagalan.
    let json = config_json(&FULL_FUNCTION.replace(r#""OfficialMode""#, r#""Walt": {"tidak_ada": "1"}, "OfficialMode""#));
    let (_, trace) = applied(&root, &parse(&json), Mode::Balance, Snapshot::new("boot-1"));
    assert!(trace.iter().any(|(p, _)| p.ends_with("walt/tidak_ada")));
    assert!(!root.join("proc/sys/walt/tidak_ada").exists());
}

#[test]
fn devfreq_writes_max_first_when_new_min_exceeds_current_max() {
    let root = device();
    let d = "sys/class/devfreq/ddr";
    put(&root, &format!("{d}/min_freq"), "300000000\n");
    put(&root, &format!("{d}/max_freq"), "400000000\n");
    put(&root, &format!("{d}/governor"), "bw_hwmon\n");
    let json = mode_json(
        config_json(FULL_FUNCTION),
        "fast",
        r#""Devfreq": {"ddr/min_freq": "800000000", "ddr/max_freq": "1200000000"}"#,
    );
    let cfg = parse(&json);
    let (snap, trace) = applied(&root, &cfg, Mode::Fast, Snapshot::new("boot-1"));
    let pos = |needle: &str| trace.iter().position(|(p, _)| p.ends_with(needle)).unwrap();
    assert!(pos("ddr/max_freq") < pos("ddr/min_freq"), "{trace:?}");
    assert_eq!(get(&root, &format!("{d}/min_freq")), "800000000");
    assert_eq!(get(&root, &format!("{d}/max_freq")), "1200000000");

    // Kembali ke mode tanpa override: dua node dipulihkan, min diturunkan dulu aman karena max lama lebih kecil.
    let (_, trace) = applied(&root, &cfg, Mode::Balance, snap);
    assert_eq!(get(&root, &format!("{d}/min_freq")), "300000000");
    assert_eq!(get(&root, &format!("{d}/max_freq")), "400000000");
    let pos = |needle: &str| trace.iter().position(|(p, _)| p.ends_with(needle)).unwrap();
    assert!(pos("ddr/min_freq") < pos("ddr/max_freq"), "min turun lebih dulu: {trace:?}");
}

#[test]
fn irq_affinity_is_best_effort_and_restored() {
    let root = device();
    for n in [5, 6] {
        put(&root, &format!("proc/irq/{n}/smp_affinity_list"), "0-7\n");
    }
    // IRQ yang tidak bisa dipindah: tulis gagal (di sini: node berupa direktori).
    fs::create_dir_all(root.join("proc/irq/9/smp_affinity_list")).unwrap();
    put(&root, "proc/irq/default_smp_affinity", "ff\n");
    let json = mode_json(config_json(FULL_FUNCTION), "powersave", r#""IrqAffinity": "0-3""#);
    let cfg = parse(&json);

    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;
    let mut w = Writer::new(&sys, &log).with_snapshot(Snapshot::new("boot-1"));
    engine::apply_mode(&mut w, &topo, &cfg, Mode::Powersave, &slots);
    let report = w.report();
    let snap = w.take_snapshot().unwrap();
    assert_eq!(get(&root, "proc/irq/5/smp_affinity_list"), "0-3");
    assert_eq!(get(&root, "proc/irq/6/smp_affinity_list"), "0-3");
    assert_eq!(get(&root, "proc/irq/default_smp_affinity"), "ff", "bukan IRQ bernomor");
    assert_eq!(report.failed, 0, "IRQ yang menolak tidak dihitung gagal: {report:?}");
    assert!(snap.get("/proc/irq/9/smp_affinity_list").is_none(), "tulis pertama gagal: tidak masuk snapshot");

    let (snap, _) = applied(&root, &cfg, Mode::Balance, snap);
    assert_eq!(get(&root, "proc/irq/5/smp_affinity_list"), "0-7");
    assert!(snap.restore(&Sys::with_root(&root), &log).failed == 0, "restore tidak boleh tersangkut IRQ yang menolak");
}

#[test]
fn energy_aware_override_per_mode() {
    let root = device();
    // global: false (FULL_FUNCTION); powersave menyalakan EAS.
    let json = mode_json(config_json(FULL_FUNCTION), "powersave", r#""Scheduler": {"sched_energy_aware": true}"#);
    let cfg = parse(&json);
    assert_eq!(cfg.profile(Mode::Powersave).scheduler.energy_aware, Some(true));
    assert_eq!(cfg.profile(Mode::Balance).scheduler.energy_aware, None);
    let snap = apply_live(&root, &cfg, Mode::Powersave, Snapshot::new("boot-1"));
    assert_eq!(get(&root, "proc/sys/kernel/sched_energy_aware"), "1");
    let _ = switch_mode(&root, &cfg, Mode::Balance, snap);
    assert_eq!(get(&root, "proc/sys/kernel/sched_energy_aware"), "0");
}

#[test]
fn official_reset_ignores_mode_overrides_for_modeset_nodes() {
    let root = device();
    put(&root, "proc/sys/walt/sched_init_task_load", "10\n");
    let official = FULL_FUNCTION
        .replace(r#""OfficialMode": {"enable": false}"#, r#""OfficialMode": {"enable": true}"#)
        .replace(r#""OfficialMode""#, r#""Walt": {"sched_init_task_load": "15"}, "OfficialMode""#);
    let json = mode_json(config_json(&official), "fast", r#""Walt": {"sched_init_task_load": "99"}"#);
    apply_live(&root, &parse(&json), Mode::Fast, Snapshot::new("boot-1"));
    assert_eq!(get(&root, "proc/sys/walt/sched_init_task_load"), "15");
}

#[test]
fn cli_walt_and_devfreq_list_nodes() {
    let root = device();
    put(&root, "proc/sys/walt/sched_init_task_load", "10\n");
    put(&root, "proc/sys/walt/input_boost/input_boost_ms", "40\n");
    put(&root, "sys/class/devfreq/ddr/governor", "bw_hwmon\n");
    put(&root, "sys/class/devfreq/ddr/max_freq", "1000\n");
    let bin = env!("CARGO_BIN_EXE_ctsd");
    let run = |cmd: &str| {
        let out = Command::new(bin).args([cmd, "--root", root.to_str().unwrap()]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let walt = run("walt");
    assert!(walt.contains("sched_init_task_load = 10") && walt.contains("input_boost/input_boost_ms = 40"), "{walt}");
    let dev = run("devfreq");
    assert!(dev.contains("ddr: governor=bw_hwmon") && dev.contains("max=1000"), "{dev}");
}
