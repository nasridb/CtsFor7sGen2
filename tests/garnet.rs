//! Test memakai sysfs palsu yang meniru dump perangkat garnet (kernel 6.6.163-gki+):
//! policy0 = CPU 0-3, policy4 = CPU 4-7, governor walt, tanpa node CFS lama.
//! Nilai frekuensi/daftar node diambil dari output ADB pengguna. Daftar governor
//! tersedia dan nama tunable di bawah ini adalah data uji, bukan hasil ukur.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ctsd::apply::Writer;
use ctsd::config::{Config, Mode};
use ctsd::cpu;
use ctsd::logger::{Level, Logger};
use ctsd::sysfs::{Outcome, Sys};
use ctsd::topology;

static COUNTER: AtomicU32 = AtomicU32::new(0);
const LEGACY_8SGEN4: &str = include_str!("fixtures/legacy_config.json");

const LITTLE: &str = "691200 806400 940800 1113600 1324800 1497600 1651200 1804800 1958400";
const BIG: &str = "691200 960000 1190400 1344000 1497600 1651200 1900800 2054400 2112000 2208000 2304000 2400000";

fn put(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn get(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap().trim().to_owned()
}

fn garnet_root() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("ctsd-garnet-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let base = "sys/devices/system/cpu/cpufreq";
    for (id, cpus, freqs) in [(0, "0 1 2 3", LITTLE), (4, "4 5 6 7", BIG)] {
        let p = format!("{base}/policy{id}");
        put(&root, &format!("{p}/related_cpus"), &format!("{cpus}\n"));
        put(&root, &format!("{p}/scaling_governor"), "walt\n");
        put(&root, &format!("{p}/scaling_available_governors"), "walt schedutil\n");
        put(&root, &format!("{p}/scaling_available_frequencies"), &format!("{freqs} \n"));
        let (lo, hi) = (freqs.split(' ').next().unwrap(), freqs.rsplit(' ').next().unwrap());
        put(&root, &format!("{p}/cpuinfo_min_freq"), &format!("{lo}\n"));
        put(&root, &format!("{p}/cpuinfo_max_freq"), &format!("{hi}\n"));
        put(&root, &format!("{p}/scaling_min_freq"), &format!("{lo}\n"));
        put(&root, &format!("{p}/scaling_max_freq"), &format!("{hi}\n"));
        put(&root, &format!("{p}/walt/up_rate_limit_us"), "1000\n");
        put(&root, &format!("{p}/walt/hispeed_load"), "90\n");
    }
    for n in 1..8 {
        put(&root, &format!("sys/devices/system/cpu/cpu{n}/online"), "1\n");
    }
    put(&root, "proc/sys/kernel/osrelease", "6.6.163-gki+\n");
    for node in [
        "sched_child_runs_first",
        "sched_energy_aware",
        "sched_pelt_multiplier",
        "sched_rr_timeslice_ms",
        "sched_schedstats",
        "sched_util_clamp_max",
        "sched_util_clamp_min",
        "sched_util_clamp_min_rt_default",
    ] {
        put(&root, &format!("proc/sys/kernel/{node}"), "0\n");
    }
    put(&root, "dev/cpuctl/top-app/cpu.uclamp.max", "max\n");
    put(&root, "dev/cpuctl/background/cpu.uclamp.max", "max\n");
    put(&root, "sys/class/kgsl/kgsl-3d0/default_pwrlevel", "0\n");
    root
}

fn quiet() -> Logger {
    let log = Logger::stderr_only();
    log.set_level(Level::Error);
    log
}

const GARNET_CONFIG: &str = r#"{
    "meta": {"name": "garnet", "version": 1, "author": "test", "loglevel": "INFO"},
    "Policy": {"c0": 0, "c1": 4, "c2": -1, "c3": -1},
    "Function": {"LaunchBoost": {"enable": true, "boost_rate_limit_ms": 48,
                                 "BoostFreq": {"c0": "1958400", "c1": "2250000"}}},
    "Switch": {
        "balance": {
            "MinFreq": {"c0": "0", "c1": "0"},
            "MaxFreq": {"c0": "1900000", "c1": "2208000"},
            "governor": {"c0": "walt", "c1": "walt"},
            "SchedParam": {
                "c0": {"up_rate_limit_us": "2000", "no_such_knob": "1"},
                "c1": {"Path1": "hispeed_load", "value1": "85", "Path2": "", "value2": ""}
            },
            "CoreOnline": {"Core7": 0}
        },
        "performance": {
            "MinFreq": {"c0": "1497600", "c1": "1497600"},
            "MaxFreq": {"c0": "1958400", "c1": "2400000"},
            "governor": {"c0": "walt", "c1": "walt"}
        },
        "fast": {
            "MinFreq": {"c0": "1497600", "c1": "1497600"},
            "MaxFreq": {"c0": "1958400", "c1": "2400000"},
            "governor": {"c0": "walt", "c1": "walt"},
            "SchedParam": {"c0": {"up_rate_limit_us": "500"}}
        }
    }
}"#;

fn config(text: &str) -> Config {
    Config::parse(text).expect("config terparse").0
}

#[test]
fn detects_garnet_topology() {
    let root = garnet_root();
    let topo = topology::detect(&Sys::with_root(&root));
    assert_eq!(topo.kernel, Some((6, 6)));
    assert_eq!(topo.policies.len(), 2);

    let little = topo.policy(0).unwrap();
    assert_eq!(little.cpus, vec![0, 1, 2, 3]);
    assert_eq!(little.freqs.len(), 9);
    assert_eq!((little.lowest(), little.highest()), (Some(691200), Some(1958400)));
    assert_eq!(little.governor, "walt");

    let big = topo.policy(4).unwrap();
    assert_eq!(big.cpus, vec![4, 5, 6, 7]);
    assert_eq!(big.freqs.len(), 12);
    assert_eq!(big.highest(), Some(2400000));
    assert_eq!(topo.describe().len(), 2);
}

#[test]
fn probe_matches_what_garnet_has_and_lacks() {
    let root = garnet_root();
    let caps = topology::probe(&Sys::with_root(&root));
    for present in ["sched_energy_aware", "sched_schedstats", "sched_util_clamp_min", "sched_pelt_multiplier", "sched_util_clamp_min_rt_default", "cpuctl_uclamp", "kgsl"] {
        assert!(caps.has(present), "{present} harus ada");
    }
    // Knob CFS lama sudah tidak diprobe sama sekali: tidak ada gunanya di 6.6.
    for (name, _) in &caps.entries {
        assert!(!matches!(*name, "sched_latency_ns" | "sched_min_granularity_ns" | "sched_wakeup_granularity_ns" | "sched_migration_cost_ns" | "sched_nr_migrate"), "{name} tidak boleh diprobe");
    }
}

#[test]
fn config_for_8sgen4_is_remapped_onto_garnet() {
    let root = garnet_root();
    let topo = topology::detect(&Sys::with_root(&root));
    let cfg = config(LEGACY_8SGEN4);
    let resolved = topology::resolve_policies(&cfg.policy, &topo);
    assert!(resolved.auto);
    assert_eq!(resolved.slots, [Some(0), Some(4), None, None]);
}

#[test]
fn balance_clamps_frequencies_writes_tunables_and_tolerates_missing() {
    let root = garnet_root();
    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(GARNET_CONFIG);
    let slots = topology::resolve_policies(&cfg.policy, &topo).slots;

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &slots, false);
    let (report, trace) = w.into_parts();

    let p0 = "sys/devices/system/cpu/cpufreq/policy0";
    let p4 = "sys/devices/system/cpu/cpufreq/policy4";
    assert_eq!(get(&root, &format!("{p0}/scaling_min_freq")), "691200", "'0' -> frekuensi terendah");
    assert_eq!(get(&root, &format!("{p0}/scaling_max_freq")), "1958400", "1900000 -> terdekat 1958400");
    assert_eq!(get(&root, &format!("{p4}/scaling_max_freq")), "2208000");
    assert_eq!(get(&root, &format!("{p0}/walt/up_rate_limit_us")), "2000");
    assert_eq!(get(&root, &format!("{p4}/walt/hispeed_load")), "85", "format tunable lama Path1/value1");
    // CoreOnline di config (peninggalan WebUI lama) diabaikan: tidak ada tulis ke cpuN/online.
    assert_eq!(get(&root, "sys/devices/system/cpu/cpu7/online"), "1");
    assert!(!trace.iter().any(|e| e.path.ends_with("/online")), "tidak boleh ada hotplug: {trace:#?}");

    assert_eq!(report.failed, 0, "{trace:#?}");
    assert!(report.missing >= 1, "no_such_knob hilang");
    assert!(trace.iter().any(|e| e.path.ends_with("no_such_knob") && e.outcome == Outcome::Missing));
    // governor sudah walt: tidak ditulis ulang
    assert!(trace
        .iter()
        .any(|e| e.path.ends_with("policy0/scaling_governor") && e.outcome == Outcome::Unchanged));
}

#[test]
fn raising_min_above_current_max_writes_max_first() {
    let root = garnet_root();
    put(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_max_freq", "960000\n");
    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(GARNET_CONFIG);
    let slots = [Some(0), Some(4), None, None];

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_mode(&mut w, &topo, &cfg, Mode::Performance, &slots, false);

    let order: Vec<&str> = w
        .trace()
        .iter()
        .filter(|e| e.path.contains("policy4/scaling_m"))
        .map(|e| e.path.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(order, ["scaling_max_freq", "scaling_min_freq"]);
}

#[test]
fn unavailable_governor_skips_governor_and_tunables() {
    let root = garnet_root();
    put(&root, "sys/devices/system/cpu/cpufreq/policy0/scaling_available_governors", "walt\n");
    let text = GARNET_CONFIG.replacen(r#""governor": {"c0": "walt", "c1": "walt"}"#, r#""governor": {"c0": "schedutil", "c1": "walt"}"#, 1);
    assert_ne!(text, GARNET_CONFIG);
    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(&text);

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &[Some(0), Some(4), None, None], false);
    assert!(!w.trace().iter().any(|e| e.path.contains("policy0/scaling_governor")));
    assert!(!w.trace().iter().any(|e| e.path.contains("policy0/schedutil")));
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy0/walt/up_rate_limit_us"), "1000");
}

#[test]
fn official_reset_restores_full_range_without_tunables() {
    let root = garnet_root();
    put(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_min_freq", "1497600\n");
    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(GARNET_CONFIG);

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_mode(&mut w, &topo, &cfg, Mode::Fast, &[Some(0), Some(4), None, None], true);
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_min_freq"), "691200");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_max_freq"), "2400000");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq"), "1958400");
    assert!(!w.trace().iter().any(|e| e.path.contains("/walt/")), "reset tidak boleh menulis tunable");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy0/walt/up_rate_limit_us"), "1000");
}

#[test]
fn launch_boost_raises_max_only() {
    let root = garnet_root();
    let sys = Sys::with_root(&root);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(GARNET_CONFIG);

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_boost(&mut w, &topo, &cfg, Mode::Balance, &[Some(0), Some(4), None, None]);
    // 2250000 -> terdekat 2208000 (selisih 42000) bukan 2304000 (54000)
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy4/scaling_max_freq"), "2208000");
    assert!(!w.trace().iter().any(|e| e.path.contains("scaling_governor") || e.path.contains("online")));
}

#[test]
fn dry_run_leaves_everything_untouched() {
    let root = garnet_root();
    let sys = Sys::with_root(&root).dry_run(true);
    let log = quiet();
    let topo = topology::detect(&sys);
    let cfg = config(GARNET_CONFIG);

    let mut w = Writer::new(&sys, &log).with_trace();
    cpu::apply_mode(&mut w, &topo, &cfg, Mode::Balance, &[Some(0), Some(4), None, None], false);
    assert!(w.report().written > 0, "dry-run tetap melaporkan apa yang akan ditulis");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpufreq/policy0/walt/up_rate_limit_us"), "1000");
    assert_eq!(get(&root, "sys/devices/system/cpu/cpu7/online"), "1");
}
