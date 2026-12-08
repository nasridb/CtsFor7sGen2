//! Penerapan profil CPU: frekuensi min/max, governor, tunable governor, dan LaunchBoost. Semua tulis lewat [`Writer`], jadi aman dites di sysfs palsu.
//!
//! Perbedaan dari versi C++:
//! - Frekuensi dijepit ke `scaling_available_frequencies` perangkat (nearest).
//! - Urutan tulis min/max menghindari kondisi sementara min > max.
//! - Governor yang tidak tersedia di policy dilewati beserta tunable-nya.
//! - Inti tidak pernah di-hotplug (switch online/offline sudah dihapus; tidak bekerja di garnet).
//! - Mode "official reset" tidak menulis tunable (supaya scheduler lain bisa mengambil alih).

use crate::apply::Writer;
use crate::config::{Config, Mode, CLUSTERS};
use crate::sysfs::nearest_freq;
use crate::topology::{PolicyInfo, Topology, CPUFREQ_DIR};

/// Urutan preferensi governor saat mengembalikan ke bawaan sistem.
const OFFICIAL_GOVERNORS: [&str; 2] = ["walt", "sugov_ext"];

fn policy_path(id: u32, leaf: &str) -> String {
    format!("{CPUFREQ_DIR}/policy{id}/{leaf}")
}

/// Jepit `target` ke frekuensi tersedia. `0` berarti "serendah mungkin" (tanpa peringatan).
fn clamp_freq(w: &Writer, pol: &PolicyInfo, target: u32) -> u32 {
    match nearest_freq(&pol.freqs, target) {
        Some(f) if f != target => {
            if target != 0 {
                w.log().warn_once(
                    &format!("clamp:{}:{target}", pol.id),
                    format!("policy{}: {target} kHz tidak ada di daftar frekuensi, dipakai {f}", pol.id),
                );
            }
            f
        }
        Some(f) => f,
        None => target,
    }
}

/// Tulis min/max dengan urutan yang tidak pernah membuat min > max sesaat.
fn write_freq_pair(w: &mut Writer, pol: &PolicyInfo, min: Option<u32>, max: Option<u32>) {
    let min_path = policy_path(pol.id, "scaling_min_freq");
    let max_path = policy_path(pol.id, "scaling_max_freq");
    match (min, max) {
        (Some(lo), Some(hi)) => {
            let cur_max = w.sys().read_u32(&max_path);
            if cur_max.is_some_and(|m| lo > m) {
                // Naikkan batas atas dulu, baru batas bawah.
                w.put(&max_path, &hi.to_string());
                w.put(&min_path, &lo.to_string());
            } else {
                w.put(&min_path, &lo.to_string());
                w.put(&max_path, &hi.to_string());
            }
        }
        (Some(lo), None) => {
            w.put(&min_path, &lo.to_string());
        }
        (None, Some(hi)) => {
            w.put(&max_path, &hi.to_string());
        }
        (None, None) => {}
    }
}

fn official_governor(pol: &PolicyInfo) -> Option<String> {
    OFFICIAL_GOVERNORS
        .iter()
        .find(|g| pol.governors.iter().any(|a| a == *g))
        .map(|g| (*g).to_owned())
}

fn resolve_policy<'t>(w: &Writer, topo: &'t Topology, slot: usize, id: u32) -> Option<&'t PolicyInfo> {
    let pol = topo.policy(id);
    if pol.is_none() {
        w.log().warn_once(&format!("nopolicy:{id}"), format!("c{slot}: policy{id} tidak ada, slot dilewati"));
    }
    pol
}

/// Terapkan satu mode: frekuensi, governor, dan tunable.
///
/// `reset = true` (mode fast + OfficialMode) mengembalikan frekuensi ke rentang penuh
/// dan governor bawaan, tanpa menulis tunable.
pub fn apply_mode(
    w: &mut Writer,
    topo: &Topology,
    cfg: &Config,
    mode: Mode,
    slots: &[Option<u32>; CLUSTERS],
    reset: bool,
) {
    let profile = cfg.profile(mode);

    for (i, slot) in slots.iter().enumerate() {
        let Some(id) = *slot else { continue };
        let Some(pol) = resolve_policy(w, topo, i, id) else { continue };
        let cluster = &profile.clusters[i];

        let (min, max) = if reset {
            (pol.lowest(), pol.highest())
        } else {
            (
                cluster.min_freq.map(|f| clamp_freq(w, pol, f)),
                cluster.max_freq.map(|f| clamp_freq(w, pol, f)),
            )
        };
        write_freq_pair(w, pol, min, max);

        let governor = if reset {
            official_governor(pol)
        } else if cluster.governor.is_empty() {
            None
        } else {
            Some(cluster.governor.clone())
        };
        let Some(governor) = governor else { continue };

        if !pol.has_governor(&governor) {
            w.log().warn_once(
                &format!("nogov:{id}:{governor}"),
                format!("policy{id}: governor '{governor}' tidak tersedia ({}), governor dan tunable dilewati", pol.governors.join(" ")),
            );
            continue;
        }
        w.put(&policy_path(id, "scaling_governor"), &governor);

        if reset {
            continue;
        }
        for tunable in &cluster.tunables {
            w.put(&policy_path(id, &format!("{governor}/{}", tunable.name)), &tunable.value);
        }
    }
}

/// LaunchBoost: batas atas dinaikkan ke `BoostFreq`, batas bawah tetap dari profil mode.
pub fn apply_boost(
    w: &mut Writer,
    topo: &Topology,
    cfg: &Config,
    mode: Mode,
    slots: &[Option<u32>; CLUSTERS],
) {
    let profile = cfg.profile(mode);
    for (i, slot) in slots.iter().enumerate() {
        let Some(id) = *slot else { continue };
        let Some(boost) = cfg.function.launch_boost.freq[i] else { continue };
        let Some(pol) = resolve_policy(w, topo, i, id) else { continue };
        let min = profile.clusters[i].min_freq.map(|f| clamp_freq(w, pol, f));
        let max = clamp_freq(w, pol, boost);
        write_freq_pair(w, pol, min, Some(max));
    }
}

/// Ringkasan satu baris untuk log: frekuensi, governor, dan inti offline per mode.
pub fn describe(topo: &Topology, cfg: &Config, mode: Mode, slots: &[Option<u32>; CLUSTERS]) -> String {
    let profile = cfg.profile(mode);
    let mut parts = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        let Some(id) = *slot else { continue };
        if topo.policy(id).is_none() {
            continue;
        }
        let c = &profile.clusters[i];
        let f = |v: Option<u32>| v.map_or_else(|| "-".to_owned(), |v| v.to_string());
        let gov = if c.governor.is_empty() { "-" } else { c.governor.as_str() };
        parts.push(format!("c{i}=policy{id} {}..{} {gov}", f(c.min_freq), f(c.max_freq)));
    }
    format!("{mode}: {}", parts.join(", "))
}
