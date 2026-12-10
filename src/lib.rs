//! ctsd - rewrite Rust dari CTS调度 (CtsFor8sGen4).
//!
//! - [`sysfs`]    : tulis/baca node kernel (write-if-changed, probe, laporan hasil)
//! - [`logger`]   : logger berkas dengan rotasi ukuran
//! - [`config`]   : model konfigurasi bertipe + loader toleran + validasi
//! - [`topology`] : deteksi policy cpufreq, versi kernel, probe kemampuan
//! - [`apply`]    : `Writer` (laporan + jejak) dan konversi uclamp
//! - [`tweaks`]   : tweak statis/per mode (load balancing, GPU, scheduler, FEAS)
//! - [`modeset`]  : knob per mode (cpuset, uclamp, Walt, devfreq, IRQ) dengan fallback ke nilai asli
//! - [`engine`]   : urutan penerapan penuh (statis + mode)
//! - [`snapshot`] : snapshot nilai asli dan restore
//! - [`auto`]     : auto-mode (layar mati / baterai rendah / suhu tinggi)
//! - [`os`]       : inotify, timerfd, signalfd, poll, flock
//! - [`daemon`]   : event loop, reload, LaunchBoost, restore saat berhenti
//! - [`topapp`]   : paket aplikasi di depan (cgroup top-app + /proc/PID/cmdline)
//! - [`status`]   : status.json untuk `ctsd status` dan WebUI
//! - [`cpu`]      : penerapan profil CPU (frekuensi, governor, tunable, inti, boost)

pub mod apply;
pub mod auto;
pub mod config;
pub mod cpu;
pub mod daemon;
pub mod engine;
pub mod logger;
pub mod modeset;
pub mod os;
pub mod snapshot;
pub mod status;
pub mod sysfs;
pub mod topapp;
pub mod topology;
pub mod tweaks;
