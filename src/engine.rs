//! Urutan penerapan penuh, sama dengan `applyStatic` dan `applyMode` di versi C++.
//! Loop daemon (M7) cukup memanggil dua fungsi ini.

use crate::apply::Writer;
use crate::config::{Config, Mode, CLUSTERS};
use crate::topology::Topology;
use crate::{cpu, tweaks};

/// Satu kali saat start dan setiap config dimuat ulang.
pub fn apply_static(w: &mut Writer, cfg: &Config) {
    tweaks::apply_cpuset(w, cfg);
    tweaks::apply_gpu(w, cfg);
    tweaks::apply_load_balancing(w, cfg);
    tweaks::apply_scheduler(w, cfg);
    tweaks::apply_uclamp(w, cfg);
}

/// Setiap pergantian mode. `fast` + `OfficialMode` = reset ke bawaan sistem (FEAS menyala).
pub fn apply_mode(w: &mut Writer, topo: &Topology, cfg: &Config, mode: Mode, slots: &[Option<u32>; CLUSTERS]) {
    let reset = mode == Mode::Fast && cfg.function.official_mode;
    cpu::apply_mode(w, topo, cfg, mode, slots, reset);
    tweaks::set_feas(w, reset);
}
