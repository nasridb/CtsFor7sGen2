//! Knob yang nilainya bisa berbeda per mode: cpuset, uclamp cgroup, tunable Walt, devfreq (GPU/DDR),
//! dan afinitas IRQ.
//!
//! Nilai efektif sebuah node pada mode M:
//!   1. override `Switch.<M>.*`, bila ada;
//!   2. kalau tidak, nilai global `Function.*`;
//!   3. kalau tidak ada keduanya tetapi node ini pernah kita tulis (mode lain/config sebelumnya),
//!      nilai aslinya dari snapshot dipulihkan, jadi nilai mode sebelumnya tidak menempel.
//!
//! Pada `fast` + OfficialMode (`reset`) override mode diabaikan; hanya nilai global yang berlaku.
//! Seperti sebelumnya, cpuset dan uclamp hanya aktif bila `enable` section globalnya menyala.

use std::collections::BTreeSet;

use crate::apply::{uclamp_max_value, uclamp_percent, Writer};
use crate::config::{Config, KeyVals, Mode};
use crate::sysfs::Sys;
use crate::tweaks::{CPUCTL_DIR, CPUSET_DIR};

pub const WALT_DIR: &str = "/proc/sys/walt";
pub const DEVFREQ_DIR: &str = "/sys/class/devfreq";
pub const IRQ_DIR: &str = "/proc/irq";

/// Gabungkan: kunci yang sama dari `over` menggantikan `base` di tempat; kunci baru ditambahkan di akhir.
pub fn merge_keyvals(base: &KeyVals, over: &KeyVals) -> KeyVals {
    let mut out = base.clone();
    for (k, v) in over {
        match out.iter_mut().find(|(ek, _)| ek == k) {
            Some(slot) => slot.1 = v.clone(),
            None => out.push((k.clone(), v.clone())),
        }
    }
    out
}

fn irq_paths(sys: &Sys) -> Vec<String> {
    sys.list_dir(IRQ_DIR)
        .into_iter()
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map(|n| format!("{IRQ_DIR}/{n}/smp_affinity_list"))
        .collect()
}

/// Tulisan yang diinginkan memakai override milik `over` (`None` = hanya nilai global), berurutan.
fn entries_for(cfg: &Config, over: Option<Mode>, sys: &Sys) -> Vec<(String, String)> {
    let f = &cfg.function;
    let prof = over.map(|m| cfg.profile(m));
    let mut out = Vec::new();

    if f.cpuset.enable {
        let ov = prof.map(|p| &p.cpuset);
        for (group, global, over) in [
            ("top-app", &f.cpuset.top_app, ov.and_then(|o| o.top_app.as_ref())),
            ("foreground", &f.cpuset.foreground, ov.and_then(|o| o.foreground.as_ref())),
            ("background", &f.cpuset.background, ov.and_then(|o| o.background.as_ref())),
            ("system-background", &f.cpuset.system_background, ov.and_then(|o| o.system_background.as_ref())),
            ("restricted", &f.cpuset.restricted, ov.and_then(|o| o.restricted.as_ref())),
        ] {
            let cpus = over.unwrap_or(global);
            if !cpus.is_empty() {
                out.push((format!("{CPUSET_DIR}/{group}/cpus"), cpus.clone()));
            }
        }
    }

    if f.uclamp.enable {
        let ov = prof.map(|p| p.uclamp);
        for (group, global, over) in [
            ("top-app", f.uclamp.top_app, ov.map(|u| u.top_app)),
            ("background", f.uclamp.background, ov.map(|u| u.background)),
            ("system-background", f.uclamp.system_background, ov.map(|u| u.system_background)),
        ] {
            let min = over.and_then(|r| r.min).or(global.min);
            let max = over.and_then(|r| r.max).or(global.max);
            if let Some(v) = min {
                out.push((format!("{CPUCTL_DIR}/{group}/cpu.uclamp.min"), uclamp_percent(v)));
            }
            if let Some(v) = max {
                out.push((format!("{CPUCTL_DIR}/{group}/cpu.uclamp.max"), uclamp_max_value(v)));
            }
        }
    }

    let none: KeyVals = Vec::new();
    for (dir, global, over) in [
        (WALT_DIR, &f.walt, prof.map_or(&none, |p| &p.walt)),
        (DEVFREQ_DIR, &f.devfreq, prof.map_or(&none, |p| &p.devfreq)),
    ] {
        for (key, value) in merge_keyvals(global, over) {
            out.push((format!("{dir}/{key}"), value));
        }
    }

    if let Some(cpus) = prof.and_then(|p| p.irq_affinity.as_deref()).or(f.irq_affinity.as_deref()) {
        for path in irq_paths(sys) {
            out.push((path, cpus.to_owned()));
        }
    }
    out
}

/// "max" = tanpa batas; selain itu angka (persen uclamp atau kHz/Hz devfreq).
fn num(s: &str) -> Option<f64> {
    match s.trim() {
        "max" => Some(f64::INFINITY),
        other => other.parse().ok(),
    }
}

/// Pasangan min/max (uclamp cgroup, devfreq): min baru di atas max sekarang -> tulis max lebih dulu;
/// selain itu min lebih dulu (max baru di bawah min sekarang juga beres, karena min turun lebih dulu).
fn order_pairs(sys: &Sys, list: &mut Vec<(String, String)>) {
    let mut i = 0;
    while i < list.len() {
        let max_path = if let Some(base) = list[i].0.strip_suffix("cpu.uclamp.min") {
            Some(format!("{base}cpu.uclamp.max"))
        } else {
            list[i].0.strip_suffix("/min_freq").map(|base| format!("{base}/max_freq"))
        };
        if let Some(max_path) = max_path {
            if let Some(j) = list.iter().position(|(p, _)| *p == max_path) {
                let cur_max = sys.read(&max_path).and_then(|s| num(&s));
                let raise_first = matches!((num(&list[i].1), cur_max), (Some(lo), Some(m)) if lo > m);
                if raise_first && j > i {
                    let item = list.remove(j);
                    list.insert(i, item);
                } else if !raise_first && j < i {
                    // Urutan masuk (mis. hasil restore) menaruh max lebih dulu; min harus turun lebih dulu.
                    let item = list.remove(i);
                    list.insert(j, item);
                }
            }
        }
        i += 1;
    }
}

/// Terapkan semua knob per-mode untuk `mode`.
pub fn apply(w: &mut Writer, cfg: &Config, mode: Mode, reset: bool) {
    let sys = w.sys();
    let mut list = entries_for(cfg, (!reset).then_some(mode), sys);

    let mut universe: BTreeSet<String> = entries_for(cfg, None, sys).into_iter().map(|(p, _)| p).collect();
    for m in Mode::ALL {
        universe.extend(entries_for(cfg, Some(m), sys).into_iter().map(|(p, _)| p));
    }
    for path in &universe {
        if list.iter().any(|(p, _)| p == path) {
            continue;
        }
        if let Some(original) = w.snapshot().and_then(|s| s.get(path)).map(str::to_owned) {
            list.push((path.clone(), original));
        }
    }

    order_pairs(sys, &mut list);
    for (path, value) in list {
        if path.starts_with(IRQ_DIR) {
            w.put_soft(&path, &value);
        } else {
            w.put(&path, &value);
        }
    }
}

/// Isi `/proc/sys/walt` (berkas biasa, satu tingkat subdirektori) beserta nilainya, untuk `ctsd walt`.
pub fn list_walt(sys: &Sys) -> Vec<String> {
    let mut out = Vec::new();
    for name in sys.list_dir(WALT_DIR) {
        let path = format!("{WALT_DIR}/{name}");
        if sys.is_dir(&path) {
            for leaf in sys.list_dir(&path) {
                let p = format!("{path}/{leaf}");
                if !sys.is_dir(&p) {
                    out.push(format!("{name}/{leaf} = {}", sys.read(&p).unwrap_or_else(|| "(tidak terbaca)".into())));
                }
            }
        } else {
            out.push(format!("{name} = {}", sys.read(&path).unwrap_or_else(|| "(tidak terbaca)".into())));
        }
    }
    out
}

/// Perangkat devfreq beserta governor, batas, dan frekuensi tersedia, untuk `ctsd devfreq`.
pub fn list_devfreq(sys: &Sys) -> Vec<String> {
    let mut out = Vec::new();
    for dev in sys.list_dir(DEVFREQ_DIR) {
        let rd = |leaf: &str| sys.read(&format!("{DEVFREQ_DIR}/{dev}/{leaf}")).unwrap_or_else(|| "?".into());
        out.push(format!(
            "{dev}: governor={} min={} max={} cur={}",
            rd("governor"),
            rd("min_freq"),
            rd("max_freq"),
            rd("cur_freq")
        ));
        if let Some(freqs) = sys.read(&format!("{DEVFREQ_DIR}/{dev}/available_frequencies")) {
            out.push(format!("    tersedia: {freqs}"));
        }
    }
    out
}
