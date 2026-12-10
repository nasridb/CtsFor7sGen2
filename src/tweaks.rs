//! Tweak (M6): load balancing, GPU Qualcomm, scheduler, FEAS. Cpuset/uclamp/Walt/devfreq/IRQ ada di `modeset`.
//!
//! Perbedaan dari versi C++:
//! - Node yang tidak ada (mis. knob CFS di kernel 6.6/EEVDF) = `Missing`, bukan kegagalan.
//! - `cpu.uclamp.{min,max}` cgroup ditulis dalam persen (skala 0..1024 dikonversi), `1024` -> `max`.
//! - Pasangan min/max (uclamp, `sched_util_clamp_*`) ditulis dalam urutan yang tidak pernah
//!   melanggar min <= max di tengah jalan.
//! - Load balancing hanya menyentuh direktori cpuset yang benar-benar direktori.
//! - FEAS dibandingkan sebagai boolean (`Y`/`N`/`1`/`0`), jadi tidak ditulis ulang tanpa perlu.

use crate::apply::Writer;
use crate::config::{Config, Mode, ModeScheduler};

pub const CPUSET_DIR: &str = "/dev/cpuset";
pub const CPUCTL_DIR: &str = "/dev/cpuctl";
pub const KGSL_DIR: &str = "/sys/class/kgsl/kgsl-3d0";
pub const FEAS_QCOM: &str = "/sys/module/perfmgr/parameters/perfmgr_enable";
pub const FEAS_MTK: &str = "/sys/module/mtk_fpsgo/parameters/perfmgr_enable";

const SCHED: &str = "/proc/sys/kernel";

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
    // `sched_pelt_multiplier` dan `sched_util_clamp_min_rt_default` bisa dioverride per mode,
    // jadi ditulis di `apply_scheduler_mode` (setiap pergantian mode), bukan di sini.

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

    // `sched_energy_aware` ditulis di `apply_scheduler_mode` (bisa dioverride per mode).
}

/// Knob scheduler yang bisa berbeda per mode: `Switch.<mode>.Scheduler` menimpa `Function.Scheduler`.
/// Nilai efektif: override mode -> nilai global -> nilai asli kernel (dari snapshot, hanya bila
/// node ini pernah kita tulis; kalau belum, tidak disentuh). Dengan begitu pindah dari mode ber-override
/// ke mode tanpa override tidak meninggalkan nilai mode sebelumnya.
/// `reset` (fast + OfficialMode) mengabaikan override mode; nilai global tetap berlaku.
/// Seperti knob scheduler lain, tidak berefek bila `Function.Scheduler.enable` mati.
pub fn apply_scheduler_mode(w: &mut Writer, cfg: &Config, mode: Mode, reset: bool) {
    let sc = &cfg.function.scheduler;
    if !sc.enable {
        return;
    }
    let ov = if reset { ModeScheduler::default() } else { cfg.profile(mode).scheduler };
    let eas = format!("{SCHED}/sched_energy_aware");
    if w.sys().exists(&eas) {
        w.put(&eas, bool_str(ov.energy_aware.unwrap_or(sc.energy_aware)));
    }
    for (name, over, global) in [
        ("sched_pelt_multiplier", ov.pelt_multiplier, sc.pelt_multiplier),
        ("sched_util_clamp_min_rt_default", ov.util_clamp_min_rt_default, sc.util_clamp_min_rt_default),
    ] {
        let path = format!("{SCHED}/{name}");
        let value = over
            .or(global)
            .map(|v| v.to_string())
            .or_else(|| w.snapshot().and_then(|s| s.get(&path)).map(str::to_owned));
        if let Some(v) = value {
            w.put(&path, &v);
        }
    }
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
