//! Model konfigurasi bertipe (hasil konversi dari JSON, sebelum validasi semantik).

use std::fmt;
use std::str::FromStr;

use crate::logger::Level;

/// Jumlah slot cluster di config (`c0..c3`).
pub const CLUSTERS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Powersave,
    Balance,
    Performance,
    Fast,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Powersave, Mode::Balance, Mode::Performance, Mode::Fast];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Powersave => "powersave",
            Mode::Balance => "balance",
            Mode::Performance => "performance",
            Mode::Fast => "fast",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Mode::Powersave => 0,
            Mode::Balance => 1,
            Mode::Performance => 2,
            Mode::Fast => 3,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "powersave" => Ok(Mode::Powersave),
            "balance" => Ok(Mode::Balance),
            "performance" => Ok(Mode::Performance),
            "fast" => Ok(Mode::Fast),
            other => Err(format!(
                "mode '{other}' tidak dikenal (pilihan: powersave, balance, performance, fast)"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub name: String,
    pub version: i64,
    pub author: String,
    pub loglevel: Level,
}

impl Default for Meta {
    fn default() -> Self {
        Self { name: String::new(), version: 0, author: String::new(), loglevel: Level::Info }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cpuset {
    pub enable: bool,
    pub top_app: String,
    pub foreground: String,
    pub restricted: String,
    pub system_background: String,
    pub background: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchBoost {
    pub enable: bool,
    pub duration_ms: u32,
    /// Frekuensi boost (kHz) per slot cluster.
    pub freq: [Option<u32>; CLUSTERS],
}

/// Pasangan nama/nilai berurutan (urutan berkas dipertahankan).
pub type KeyVals = Vec<(String, String)>;

/// Knob scheduler global. `None` berarti "jangan disentuh".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchedulerTweaks {
    pub enable: bool,
    pub energy_aware: bool,
    pub schedstats: bool,
    /// `sched_pelt_multiplier` (1, 2 atau 4). Ada di garnet; `None` = tidak diatur.
    pub pelt_multiplier: Option<u32>,
    /// `sched_util_clamp_min_rt_default` (0..=1024). Ada di garnet; `None` = tidak diatur.
    pub util_clamp_min_rt_default: Option<u32>,
    pub util_clamp_min: Option<u32>,
    pub util_clamp_max: Option<u32>,
}

/// Batas uclamp pada skala kernel 0..=1024.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UclampRange {
    pub min: Option<u32>,
    pub max: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uclamp {
    pub enable: bool,
    pub top_app: UclampRange,
    pub background: UclampRange,
    pub system_background: UclampRange,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Function {
    pub cpuset: Cpuset,
    pub launch_boost: LaunchBoost,
    pub official_mode: bool,
    pub load_balancing: bool,
    pub disable_gpu_boost: bool,
    pub scheduler: SchedulerTweaks,
    pub uclamp: Uclamp,
    /// Tunable `/proc/sys/walt/<nama>` global (nama boleh berisi `/`, mis. `input_boost/input_boost_ms`).
    pub walt: KeyVals,
    /// `/sys/class/devfreq/<perangkat>/{min_freq,max_freq,governor}` global; kunci `perangkat/daun`.
    pub devfreq: KeyVals,
    /// Daftar CPU untuk `smp_affinity_list` semua IRQ yang bisa dipindah; `None` = tidak diatur.
    pub irq_affinity: Option<String>,
}

/// Satu pasang nama/nilai tunable governor (mis. `up_rate_limit_us` = `2000`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunable {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterProfile {
    /// kHz. `None` = tidak diatur.
    pub min_freq: Option<u32>,
    pub max_freq: Option<u32>,
    pub governor: String,
    pub tunables: Vec<Tunable>,
}

/// Override knob scheduler per mode (`Switch.<mode>.Scheduler`). `None` = ikut nilai global
/// `Function.Scheduler`; bila global juga kosong, node dikembalikan ke nilai aslinya.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeScheduler {
    pub pelt_multiplier: Option<u32>,
    pub util_clamp_min_rt_default: Option<u32>,
    pub energy_aware: Option<bool>,
}

/// Override cpuset per mode; `None` = ikut `Function.Cpuset`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpusetOverride {
    pub top_app: Option<String>,
    pub foreground: Option<String>,
    pub restricted: Option<String>,
    pub system_background: Option<String>,
    pub background: Option<String>,
}

/// Override uclamp cgroup per mode; field `None` = ikut `Function.Uclamp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UclampGroups {
    pub top_app: UclampRange,
    pub background: UclampRange,
    pub system_background: UclampRange,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeProfile {
    pub clusters: [ClusterProfile; CLUSTERS],
    pub scheduler: ModeScheduler,
    pub cpuset: CpusetOverride,
    pub uclamp: UclampGroups,
    pub walt: KeyVals,
    pub devfreq: KeyVals,
    pub irq_affinity: Option<String>,
    /// Apakah section `Switch.<mode>` ada di berkas.
    pub present: bool,
}


/// Aturan auto-mode: bila `enable` dan kondisinya terpenuhi, mode efektif diturunkan ke `mode`.
/// `threshold` dipakai oleh `low_battery` (persen) dan `high_temp` (derajat Celsius).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoRule {
    pub enable: bool,
    pub threshold: u32,
    pub mode: Mode,
}

/// Auto-mode (M9). Section `AutoMode` opsional di config; tidak ada = nonaktif.
/// Aturan hanya bisa **menurunkan** mode dari pilihan pengguna, tidak pernah menaikkannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoMode {
    pub enable: bool,
    pub poll_interval_s: u32,
    pub screen_off: AutoRule,
    /// Layar harus sudah mati selama ini (detik) sebelum aturan `screen_off` berlaku. 0 = langsung.
    pub screen_off_delay_s: u32,
    pub low_battery: AutoRule,
    pub high_temp: AutoRule,
    /// Saat mengisi daya, mode dinaikkan ke minimal `mode` (satu-satunya aturan yang menaikkan;
    /// aturan penurun di atas tetap bisa menurunkannya lagi). `threshold` tidak dipakai.
    pub charging: AutoRule,
    pub schedule: ScheduleRule,
}

/// Jendela jam harian (waktu lokal); di dalamnya mode diturunkan ke `mode`. `from > to` melewati tengah malam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleRule {
    pub enable: bool,
    /// Menit sejak 00:00.
    pub from_min: u32,
    pub to_min: u32,
    pub mode: Mode,
}

impl Default for AutoMode {
    fn default() -> Self {
        let rule = |threshold| AutoRule { enable: false, threshold, mode: Mode::Powersave };
        Self {
            enable: false,
            poll_interval_s: 30,
            screen_off: rule(0),
            screen_off_delay_s: 0,
            low_battery: rule(20),
            high_temp: rule(42),
            charging: AutoRule { enable: false, threshold: 0, mode: Mode::Balance },
            schedule: ScheduleRule { enable: false, from_min: 23 * 60, to_min: 6 * 60, mode: Mode::Powersave },
        }
    }
}

/// Profil per-aplikasi (M10): paket yang sedang di top-app memilih mode sendiri
/// (menggantikan `mode.txt` selama aplikasi itu di depan; auto-mode tetap bisa menurunkannya).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppProfiles {
    pub enable: bool,
    /// Urutan berkas dipertahankan; yang pertama cocok menang.
    pub apps: Vec<(String, Mode)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub meta: Meta,
    /// Slot cluster -> id policy cpufreq (`policyN`). `None` = slot tidak dipakai.
    pub policy: [Option<u32>; CLUSTERS],
    pub function: Function,
    pub auto: AutoMode,
    pub apps: AppProfiles,
    pub modes: [ModeProfile; 4],
}

impl Config {
    pub fn profile(&self, mode: Mode) -> &ModeProfile {
        &self.modes[mode.index()]
    }

    /// Slot cluster yang aktif beserta id policy-nya.
    pub fn active_clusters(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.policy.iter().enumerate().filter_map(|(i, p)| p.map(|p| (i, p)))
    }
}
