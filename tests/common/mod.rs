//! Pembantu bersama untuk test integrasi: sysfs palsu bergaya garnet dan config uji.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ctsd::logger::{Level, Logger};

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub const LITTLE: &str = "691200 806400 940800 1113600 1324800 1497600 1651200 1804800 1958400";
pub const BIG: &str = "691200 960000 1190400 1344000 1497600 1651200 1900800 2054400 2112000 2208000 2304000 2400000";

pub fn put(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

pub fn get(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap().trim().to_owned()
}

pub fn fresh_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("ctsd-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Garnet + cpuset + cpuctl + kgsl + FEAS qcom.
pub fn device() -> PathBuf {
    let root = fresh_dir("tweaks");
    let base = "sys/devices/system/cpu/cpufreq";
    for (id, cpus, freqs) in [(0, "0 1 2 3", LITTLE), (4, "4 5 6 7", BIG)] {
        let p = format!("{base}/policy{id}");
        put(&root, &format!("{p}/related_cpus"), &format!("{cpus}\n"));
        put(&root, &format!("{p}/scaling_governor"), "walt\n");
        put(&root, &format!("{p}/scaling_available_governors"), "walt schedutil\n");
        put(&root, &format!("{p}/scaling_available_frequencies"), &format!("{freqs} \n"));
        let (lo, hi) = (freqs.split(' ').next().unwrap(), freqs.rsplit(' ').next().unwrap());
        put(&root, &format!("{p}/scaling_min_freq"), &format!("{lo}\n"));
        put(&root, &format!("{p}/scaling_max_freq"), &format!("{hi}\n"));
        put(&root, &format!("{p}/walt/up_rate_limit_us"), "1000\n");
        put(&root, &format!("{p}/walt/hispeed_load"), "90\n");
    }
    for n in 1..8 {
        put(&root, &format!("sys/devices/system/cpu/cpu{n}/online"), "1\n");
    }
    put(&root, "proc/sys/kernel/osrelease", "6.6.163-gki+\n");
    put(&root, "proc/sys/kernel/random/boot_id", "boot-1\n");
    for (node, v) in [
        ("sched_energy_aware", "1"),
        ("sched_schedstats", "0"),
        ("sched_util_clamp_min", "1024"),
        ("sched_util_clamp_max", "1024"),
        ("sched_child_runs_first", "0"),
        ("sched_pelt_multiplier", "1"),
        ("sched_util_clamp_min_rt_default", "1024"),
    ] {
        put(&root, &format!("proc/sys/kernel/{node}"), &format!("{v}\n"));
    }
    for g in ["top-app", "background", "system-background"] {
        put(&root, &format!("dev/cpuctl/{g}/cpu.uclamp.min"), "0.00\n");
        put(&root, &format!("dev/cpuctl/{g}/cpu.uclamp.max"), "max\n");
    }
    for (g, cpus) in [
        ("top-app", "0-7"),
        ("foreground", "0-7"),
        ("background", "0-7"),
        ("system-background", "0-7"),
        ("restricted", "0-7"),
    ] {
        put(&root, &format!("dev/cpuset/{g}/cpus"), &format!("{cpus}\n"));
        put(&root, &format!("dev/cpuset/{g}/sched_load_balance"), "0\n");
    }
    put(&root, "dev/cpuset/cpus", "0-7\n");
    put(&root, "dev/cpuset/sched_load_balance", "0\n");
    put(&root, "dev/cpuset/memory_migrate", "1\n");
    let k = "sys/class/kgsl/kgsl-3d0";
    for (n, v) in [
        ("num_pwrlevels", "7"),
        ("default_pwrlevel", "2"),
        ("min_pwrlevel", "6"),
        ("max_pwrlevel", "0"),
        ("thermal_pwrlevel", "0"),
        ("throttling", "1"),
        ("force_bus_on", "1"),
        ("force_clk_on", "1"),
        ("force_no_nap", "1"),
        ("force_rail_on", "1"),
        ("bus_split", "0"),
    ] {
        put(&root, &format!("{k}/{n}"), &format!("{v}\n"));
    }
    put(&root, "sys/module/perfmgr/parameters/perfmgr_enable", "N\n");
    root
}

pub fn quiet() -> Logger {
    let log = Logger::stderr_only();
    log.set_level(Level::Error);
    log
}

pub fn config_json(function: &str) -> String {
    config_json_extra(function, "")
}

/// `extra` = fragmen JSON tambahan di level atas, mis. `"AutoMode": {...},`.
pub fn config_json_extra(function: &str, extra: &str) -> String {
    format!(
        r#"{{
    "meta": {{"name": "t", "version": 1, "author": "t", "loglevel": "INFO"}},
    "Policy": {{"c0": 0, "c1": 4, "c2": -1, "c3": -1}},
    {extra}
    "Function": {function},
    "Switch": {{
        "powersave": {{
            "MinFreq": {{"c0": "0", "c1": "0"}},
            "MaxFreq": {{"c0": "1113600", "c1": "1497600"}},
            "governor": {{"c0": "walt", "c1": "walt"}}
        }},
        "balance": {{
            "MinFreq": {{"c0": "0", "c1": "0"}},
            "MaxFreq": {{"c0": "1804800", "c1": "2208000"}},
            "governor": {{"c0": "walt", "c1": "walt"}},
            "SchedParam": {{"c0": {{"up_rate_limit_us": "2000"}}}}
        }},
        "fast": {{
            "MinFreq": {{"c0": "1497600", "c1": "1497600"}},
            "MaxFreq": {{"c0": "1958400", "c1": "2400000"}},
            "governor": {{"c0": "walt", "c1": "walt"}}
        }}
    }}
}}"#
    )
}

pub const FULL_FUNCTION: &str = r#"{
    "Cpuset": {"enable": true, "top_app": "0-7", "foreground": "0-6", "restricted": "0-4",
               "system_background": "0-1", "background": "0-1"},
    "OfficialMode": {"enable": false},
    "LoadBalancing": {"enable": true},
    "DisableGpuBoost": {"enable": true},
    "Scheduler": {"enable": true, "sched_energy_aware": false, "sched_schedstats": false,
        "sched_pelt_multiplier": "2", "sched_util_clamp_min_rt_default": "0",
        "sched_util_clamp_min": "0", "sched_util_clamp_max": "1024"},
    "Uclamp": {"enable": true, "top_app_min": "0", "top_app_max": "1024",
               "background_min": "0", "background_max": "460",
               "system_background_min": "0", "system_background_max": "460"}
}"#;

/// Salin pohon file (isi, trimmed) untuk dibandingkan sebelum/sesudah restore.
pub fn tree(root: &Path) -> Vec<(String, String)> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                out.push((rel, fs::read_to_string(&p).unwrap().trim().to_owned()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

