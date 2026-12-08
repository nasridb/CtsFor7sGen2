//! Tweak statis (M6): cpuset, load balancing, GPU Qualcomm, scheduler global, uclamp cgroup, FEAS.
//!
//! Perbedaan dari versi C++:
//! - Node yang tidak ada (mis. knob CFS di kernel 6.6/EEVDF) = `Missing`, bukan kegagalan.
//! - `cpu.uclamp.{min,max}` cgroup ditulis dalam persen (skala 0..1024 dikonversi), `1024` -> `max`.
//! - Pasangan min/max (uclamp, `sched_util_clamp_*`) ditulis dalam urutan yang tidak pernah
//!   melanggar min <= max di tengah jalan.
//! - Load balancing hanya menyentuh direktori cpuset yang benar-benar direktori.
//! - FEAS dibandingkan sebagai boolean (`Y`/`N`/`1`/`0`), jadi tidak ditulis ulang tanpa perlu.

use crate::apply::{uclamp_max_value, uclamp_percent, Writer};
use crate::config::{Config, UclampRange};

pub const CPUSET_DIR: &str = "/dev/cpuset";
pub const CPUCTL_DIR: &str = "/dev/cpuctl";
pub const KGSL_DIR: &str = "/sys/class/kgsl/kgsl-3d0";
pub const FEAS_QCOM: &str = "/sys/module/perfmgr/parameters/perfmgr_enable";
pub const FEAS_MTK: &str = "/sys/module/mtk_fpsgo/parameters/perfmgr_enable";

const SCHED: &str = "/proc/sys/kernel";

/// Cpuset: `cpus` per kelompok proses.
pub fn apply_cpuset(w: &mut Writer, cfg: &Config) {
    let cs = &cfg.function.cpuset;
    if !cs.enable {
        return;
    }
    for (group, cpus) in [
        ("top-app", &cs.top_app),
        ("foreground", &cs.foreground),
        ("background", &cs.background),
        ("system-background", &cs.system_background),
        ("restricted", &cs.restricted),
    ] {
        if !cpus.is_empty() {
            w.put(&format!("{CPUSET_DIR}/{group}/cpus"), cpus);
        }
    }
}

/// `sched_load_balance=1`, `sched_relax_domain_level=0`, `memory_migrate=0` pada root cpuset
/// dan semua anak langsungnya.
pub fn apply_load_balancing(w: &mut Writer, cfg: &Config) {
    if !cfg.function.load_balancing {
        return;
    }
    if !w.sys().is_dir(CPUSET_DIR) {
        w.log().warn_once("no-cpuset", "cpuset tidak ada di perangkat ini, LoadBalancing dilewati");
        return;
    }
    let mut dirs = vec![CPUSET_DIR.to_owned()];
    for name in w.sys().list_dir(CPUSET_DIR) {
        let child = format!("{CPUSET_DIR}/{name}");
        if w.sys().is_dir(&child) {
            dirs.push(child);
        }
    }
    for dir in dirs {
        for (leaf, value) in [("sched_load_balance", "1"), ("sched_relax_domain_level", "0"), ("memory_migrate", "0")] {
            let path = format!("{dir}/{leaf}");
            if w.sys().exists(&path) {
                w.put(&path, value);
            }
        }
    }
}

/// GPU Qualcomm (kgsl): kunci ke level daya terendah sebagai default, tanpa boost paksa.
/// Hanya aktif bila `DisableGpuBoost` menyala dan `kgsl-3d0` ada.
pub fn apply_gpu(w: &mut Writer, cfg: &Config) {
    if !cfg.function.disable_gpu_boost || !w.sys().is_dir(KGSL_DIR) {
        return;
    }
    let levels = match w.sys().read_u32(&format!("{KGSL_DIR}/num_pwrlevels")) {
        Some(n) if n > 0 => n,
        _ => {
            w.log().warn_once("kgsl-levels", "kgsl: num_pwrlevels tidak terbaca, tweak GPU dilewati");
            return;
        }
    };
    let lowest = (levels - 1).to_string();
    for (leaf, value) in [
        ("default_pwrlevel", lowest.as_str()),
        ("min_pwrlevel", lowest.as_str()),
        ("max_pwrlevel", "0"),
        ("thermal_pwrlevel", "0"),
        ("throttling", "0"),
        ("force_bus_on", "0"),
        ("force_clk_on", "0"),
        ("force_no_nap", "0"),
        ("force_rail_on", "0"),
        ("bus_split", "1"),
    ] {
        w.put(&format!("{KGSL_DIR}/{leaf}"), value);
    }
}

fn bool_str(b: bool) -> &'static str {
    if b {
        "1"
    } else {
        "0"
    }
}

/// Tulis pasangan min/max bilangan bulat dengan urutan aman terhadap nilai sekarang.
fn put_int_pair(w: &mut Writer, min: (&str, Option<u64>), max: (&str, Option<u64>)) {
    let cur_max = w.sys().read(max.0).and_then(|s| s.parse::<u64>().ok());
    // min baru di atas max sekarang -> naikkan max dulu. Kasus lain: min dulu
    // (max baru di bawah min sekarang juga beres, karena min turun lebih dulu).
    let max_first = matches!(min.1, Some(lo) if cur_max.is_some_and(|m| lo > m));
    let put = |w: &mut Writer, (path, value): (&str, Option<u64>)| {
        if let Some(v) = value {
            w.put(path, &v.to_string());
        }
    };
    if max_first {
        put(w, max);
        put(w, min);
    } else {
        put(w, min);
        put(w, max);
    }
}

/// Scheduler global lewat `/proc/sys/kernel`.
pub fn apply_scheduler(w: &mut Writer, cfg: &Config) {
    let sc = &cfg.function.scheduler;
    if !sc.enable {
        return;
    }
    w.put(&format!("{SCHED}/sched_schedstats"), bool_str(sc.schedstats));

    // Knob CFS lama (`sched_latency_ns`, `sched_min_granularity_ns`, `sched_wakeup_granularity_ns`,
    // `sched_migration_cost_ns`, `sched_nr_migrate`) sengaja tidak ada: di kernel 6.6 (EEVDF) tidak ada
    // lagi di /proc/sys/kernel, dan di garnet debugfs-nya pun tidak ada.
    for (name, value) in [
        ("sched_pelt_multiplier", sc.pelt_multiplier),
        ("sched_util_clamp_min_rt_default", sc.util_clamp_min_rt_default),
    ] {
        if let Some(v) = value {
            w.put(&format!("{SCHED}/{name}"), &v.to_string());
        }
    }

    let min_path = format!("{SCHED}/sched_util_clamp_min");
    if let (Some(new), Some(cur)) = (sc.util_clamp_min, w.sys().read_u32(&min_path)) {
        if new < cur {
            w.log().warn_once(
                "uclamp-sys-min",
                format!(
                    "sched_util_clamp_min diturunkan {cur} -> {new}: ini membatasi uclamp.min efektif semua task \
                     (boost uclamp dari cgroup/framework tidak berlaku di atas {new})"
                ),
            );
        }
    }
    put_int_pair(
        w,
        (&min_path, sc.util_clamp_min.map(u64::from)),
        (&format!("{SCHED}/sched_util_clamp_max"), sc.util_clamp_max.map(u64::from)),
    );

    let eas = format!("{SCHED}/sched_energy_aware");
    if w.sys().exists(&eas) {
        w.put(&eas, bool_str(sc.energy_aware));
    }
}

/// Persen dari string `cpu.uclamp.*` ("44.92" / "max").
fn parse_percent(s: &str) -> Option<f64> {
    match s.trim() {
        "max" => Some(100.0),
        other => other.parse().ok(),
    }
}

fn uclamp_group(w: &mut Writer, group: &str, range: UclampRange) {
    let min_path = format!("{CPUCTL_DIR}/{group}/cpu.uclamp.min");
    let max_path = format!("{CPUCTL_DIR}/{group}/cpu.uclamp.max");
    let min = range.min.map(uclamp_percent);
    let max = range.max.map(uclamp_max_value);

    let cur_max = w.sys().read(&max_path).and_then(|s| parse_percent(&s));
    let new_min_pct = min.as_deref().and_then(parse_percent);
    let raise_max_first = matches!((new_min_pct, cur_max), (Some(lo), Some(m)) if lo > m);

    if raise_max_first {
        if let Some(v) = &max {
            w.put(&max_path, v);
        }
        if let Some(v) = &min {
            w.put(&min_path, v);
        }
    } else {
        if let Some(v) = &min {
            w.put(&min_path, v);
        }
        if let Some(v) = &max {
            w.put(&max_path, v);
        }
    }
}

/// Batas uclamp per kelompok cgroup (`/dev/cpuctl/<grup>`).
pub fn apply_uclamp(w: &mut Writer, cfg: &Config) {
    let uc = &cfg.function.uclamp;
    if !uc.enable {
        return;
    }
    uclamp_group(w, "top-app", uc.top_app);
    uclamp_group(w, "background", uc.background);
    uclamp_group(w, "system-background", uc.system_background);
}

fn truthy(s: &str) -> Option<bool> {
    match s.trim() {
        "1" | "Y" | "y" | "true" => Some(true),
        "0" | "N" | "n" | "false" => Some(false),
        _ => None,
    }
}

/// FEAS: Qualcomm `perfmgr`, bila tidak ada MediaTek `fpsgo`. Tidak ada keduanya = tidak melakukan apa pun.
/// Return path yang disentuh (atau `None`).
pub fn set_feas(w: &mut Writer, enable: bool) -> Option<&'static str> {
    let path = [FEAS_QCOM, FEAS_MTK].into_iter().find(|p| w.sys().exists(p))?;
    let already = w.sys().read(path).and_then(|s| truthy(&s)) == Some(enable);
    if !already {
        w.put(path, bool_str(enable));
    }
    Some(path)
}
