//! Deteksi topologi CPU dan kemampuan kernel dari sysfs.
//!
//! Menggantikan layout cluster yang di-hardcode di config lama (8s Gen 4:
//! policy 0,2,5,7). Dasar format: dump perangkat garnet (SM7435 "parrot",
//! kernel 6.6): `policy0` = CPU 0-3, `policy4` = CPU 4-7, governor `walt`.

use crate::config::CLUSTERS;
use crate::sysfs::Sys;

pub const CPUFREQ_DIR: &str = "/sys/devices/system/cpu/cpufreq";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyInfo {
    pub id: u32,
    pub cpus: Vec<u32>,
    /// kHz, urut naik, tanpa duplikat. Kosong bila tidak terbaca.
    pub freqs: Vec<u32>,
    pub governors: Vec<String>,
    pub governor: String,
    pub min_khz: Option<u32>,
    pub max_khz: Option<u32>,
}

impl PolicyInfo {
    pub fn lowest(&self) -> Option<u32> {
        self.freqs.first().copied().or(self.min_khz)
    }

    pub fn highest(&self) -> Option<u32> {
        self.freqs.last().copied().or(self.max_khz)
    }

    /// `true` bila governor tersedia. Daftar governor tidak terbaca = tidak diblokir.
    pub fn has_governor(&self, name: &str) -> bool {
        self.governors.is_empty() || self.governors.iter().any(|g| g == name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topology {
    pub policies: Vec<PolicyInfo>,
    /// Versi kernel (mayor, minor), mis. `(6, 6)`.
    pub kernel: Option<(u32, u32)>,
    pub release: String,
}

impl Topology {
    pub fn policy(&self, id: u32) -> Option<&PolicyInfo> {
        self.policies.iter().find(|p| p.id == id)
    }

    /// Ringkasan satu baris per policy, untuk log dan `ctsd probe`.
    pub fn describe(&self) -> Vec<String> {
        self.policies
            .iter()
            .map(|p| {
                let cpus: Vec<String> = p.cpus.iter().map(u32::to_string).collect();
                format!(
                    "policy{}: cpu [{}], {} frekuensi {}..{} kHz, governor {} (tersedia: {})",
                    p.id,
                    cpus.join(","),
                    p.freqs.len(),
                    p.lowest().map_or("?".into(), |f| f.to_string()),
                    p.highest().map_or("?".into(), |f| f.to_string()),
                    if p.governor.is_empty() { "?" } else { &p.governor },
                    p.governors.join(" "),
                )
            })
            .collect()
    }
}

/// `"6.6.163-gki+"` -> `Some((6, 6))`.
pub fn parse_kernel_release(s: &str) -> Option<(u32, u32)> {
    fn leading(part: &str) -> Option<u32> {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    }
    let mut parts = s.trim().split('.');
    Some((leading(parts.next()?)?, leading(parts.next()?)?))
}

fn parse_ids(s: &str) -> Vec<u32> {
    let mut ids: Vec<u32> = s.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn read_policy(sys: &Sys, id: u32) -> PolicyInfo {
    let base = format!("{CPUFREQ_DIR}/policy{id}");
    let cpus = sys
        .read(&format!("{base}/related_cpus"))
        .or_else(|| sys.read(&format!("{base}/affected_cpus")))
        .map(|s| parse_ids(&s))
        .unwrap_or_default();

    let mut freqs = sys.read_u32_list(&format!("{base}/scaling_available_frequencies"));
    freqs.sort_unstable();
    freqs.dedup();

    let governors = sys
        .read(&format!("{base}/scaling_available_governors"))
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();

    PolicyInfo {
        id,
        cpus,
        freqs,
        governors,
        governor: sys.read(&format!("{base}/scaling_governor")).unwrap_or_default(),
        min_khz: sys.read_u32(&format!("{base}/cpuinfo_min_freq")),
        max_khz: sys.read_u32(&format!("{base}/cpuinfo_max_freq")),
    }
}

pub fn detect(sys: &Sys) -> Topology {
    let mut policies: Vec<PolicyInfo> = sys
        .list_dir(CPUFREQ_DIR)
        .iter()
        .filter_map(|name| name.strip_prefix("policy")?.parse::<u32>().ok())
        .map(|id| read_policy(sys, id))
        .collect();
    policies.sort_by_key(|p| p.id);

    let release = sys.read("/proc/sys/kernel/osrelease").unwrap_or_default();
    Topology { kernel: parse_kernel_release(&release), release, policies }
}

/// Hasil pemetaan slot cluster config (`c0..c3`) ke policy nyata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub slots: [Option<u32>; CLUSTERS],
    pub notes: Vec<String>,
    /// `true` bila slot diisi otomatis dari topologi, bukan dari config.
    pub auto: bool,
}

/// Pakai `Policy` dari config bila semuanya ada di perangkat; bila kosong atau ada
/// yang tidak ada (config untuk SoC lain), isi slot berurutan dari policy terdeteksi.
/// Frekuensi dari config tetap dijepit ke daftar tersedia saat diterapkan.
pub fn resolve_policies(configured: &[Option<u32>; CLUSTERS], topo: &Topology) -> Resolved {
    let mut notes = Vec::new();
    if topo.policies.is_empty() {
        notes.push("tidak ada policy cpufreq terdeteksi; memakai Policy dari config apa adanya".into());
        return Resolved { slots: *configured, notes, auto: false };
    }

    let wanted: Vec<u32> = configured.iter().flatten().copied().collect();
    let missing: Vec<u32> = wanted.iter().copied().filter(|id| topo.policy(*id).is_none()).collect();

    if !wanted.is_empty() && missing.is_empty() {
        return Resolved { slots: *configured, notes, auto: false };
    }

    if wanted.is_empty() {
        notes.push("Policy di config kosong; slot diisi otomatis dari topologi".into());
    } else {
        let list: Vec<String> = missing.iter().map(|id| format!("policy{id}")).collect();
        notes.push(format!(
            "{} tidak ada di perangkat ini (config untuk SoC lain?); slot diisi otomatis dari topologi",
            list.join(", ")
        ));
    }

    let mut slots = [None; CLUSTERS];
    for (slot, policy) in slots.iter_mut().zip(&topo.policies) {
        *slot = Some(policy.id);
    }
    if topo.policies.len() > CLUSTERS {
        notes.push(format!(
            "{} policy terdeteksi, hanya {CLUSTERS} pertama yang dipakai",
            topo.policies.len()
        ));
    }
    Resolved { slots, notes, auto: true }
}

/// Node yang diperiksa keberadaannya. Urutan = urutan tampil.
const PROBES: &[(&str, &str)] = &[
    ("sched_energy_aware", "/proc/sys/kernel/sched_energy_aware"),
    ("sched_schedstats", "/proc/sys/kernel/sched_schedstats"),
    ("sched_util_clamp_min", "/proc/sys/kernel/sched_util_clamp_min"),
    ("sched_util_clamp_max", "/proc/sys/kernel/sched_util_clamp_max"),
    ("sched_pelt_multiplier", "/proc/sys/kernel/sched_pelt_multiplier"),
    ("sched_util_clamp_min_rt_default", "/proc/sys/kernel/sched_util_clamp_min_rt_default"),
    ("cpuctl_uclamp", "/dev/cpuctl/top-app/cpu.uclamp.max"),
    ("cpuset_top_app", "/dev/cpuset/top-app/cpus"),
    ("kgsl", "/sys/class/kgsl/kgsl-3d0/default_pwrlevel"),
    ("feas_qcom", "/sys/module/perfmgr/parameters/perfmgr_enable"),
    ("feas_mtk", "/sys/module/mtk_fpsgo/parameters/perfmgr_enable"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub entries: Vec<(&'static str, bool)>,
}

impl Capabilities {
    pub fn has(&self, name: &str) -> bool {
        self.entries.iter().any(|(n, present)| *n == name && *present)
    }

    pub fn missing(&self) -> Vec<&'static str> {
        self.entries.iter().filter(|(_, present)| !present).map(|(n, _)| *n).collect()
    }
}

pub fn probe(sys: &Sys) -> Capabilities {
    let entries = PROBES.iter().map(|(name, path)| (*name, sys.exists(path))).collect();
    Capabilities { entries }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_release_parsing() {
        assert_eq!(parse_kernel_release("6.6.163-gki+"), Some((6, 6)));
        assert_eq!(parse_kernel_release("6.6.118-android15-8-ge56cf6b09cca-ab15511674-4k"), Some((6, 6)));
        assert_eq!(parse_kernel_release("5.15\n"), Some((5, 15)));
        assert_eq!(parse_kernel_release("garbage"), None);
        assert_eq!(parse_kernel_release(""), None);
    }

    fn topo(ids: &[u32]) -> Topology {
        Topology {
            kernel: Some((6, 6)),
            release: String::new(),
            policies: ids
                .iter()
                .map(|&id| PolicyInfo {
                    id,
                    cpus: vec![],
                    freqs: vec![],
                    governors: vec![],
                    governor: String::new(),
                    min_khz: None,
                    max_khz: None,
                })
                .collect(),
        }
    }

    #[test]
    fn resolve_keeps_config_when_all_present() {
        let r = resolve_policies(&[Some(0), Some(4), None, None], &topo(&[0, 4]));
        assert_eq!(r.slots, [Some(0), Some(4), None, None]);
        assert!(!r.auto && r.notes.is_empty());
    }

    #[test]
    fn resolve_auto_when_config_targets_other_soc() {
        let r = resolve_policies(&[Some(0), Some(2), Some(5), Some(7)], &topo(&[0, 4]));
        assert_eq!(r.slots, [Some(0), Some(4), None, None]);
        assert!(r.auto);
        assert!(r.notes[0].contains("policy2"), "{:?}", r.notes);
    }

    #[test]
    fn resolve_auto_when_config_empty_and_caps_at_four() {
        let r = resolve_policies(&[None; 4], &topo(&[0, 1, 2, 3, 4]));
        assert_eq!(r.slots, [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(r.notes.len(), 2);
    }

    #[test]
    fn resolve_without_detected_policies_keeps_config() {
        let r = resolve_policies(&[Some(0), None, None, None], &topo(&[]));
        assert_eq!(r.slots, [Some(0), None, None, None]);
        assert!(!r.auto);
    }

    #[test]
    fn has_governor_unknown_list_does_not_block() {
        let mut p = topo(&[0]).policies.remove(0);
        assert!(p.has_governor("anything"));
        p.governors = vec!["walt".into()];
        assert!(p.has_governor("walt"));
        assert!(!p.has_governor("schedutil"));
    }
}
