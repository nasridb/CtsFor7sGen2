//! Validasi semantik: hal-hal yang valid secara tipe tetapi salah secara makna.

use super::model::*;
use super::Issue;
use crate::sysfs::parse_cpu_list;

const MAX_BOOST_MS: u32 = 5000;
const UCLAMP_SCALE: u32 = 1024;

impl Config {
    /// Periksa seluruh config. Mode `active` dinilai ketat (Error); mode lain hanya Warn
    /// supaya config lama yang sebagian modenya belum lengkap tetap bisa jalan.
    pub fn check(&self, active: Mode) -> Vec<Issue> {
        let mut out = Vec::new();
        self.check_policy(&mut out);
        self.check_launch_boost(active, &mut out);
        self.check_cpuset(&mut out);
        self.check_scheduler(&mut out);
        self.check_uclamp(&mut out);
        self.check_global_nodes(&mut out);
        self.check_auto(&mut out);
        self.check_apps(&mut out);
        for mode in Mode::ALL {
            self.check_mode(mode, mode == active, &mut out);
        }
        out
    }

    fn check_policy(&self, out: &mut Vec<Issue>) {
        let mut seen: [Option<usize>; 32] = [None; 32];
        for (slot, policy) in self.active_clusters() {
            if let Some(prev) = seen[policy as usize] {
                out.push(Issue::warn(
                    format!("Policy.c{slot}"),
                    format!("policy{policy} sudah dipakai c{prev}; akan diterapkan dua kali"),
                ));
            }
            seen[policy as usize] = Some(slot);
        }
    }

    fn check_launch_boost(&self, active: Mode, out: &mut Vec<Issue>) {
        let lb = &self.function.launch_boost;
        if !lb.enable {
            return;
        }
        let path = "Function.LaunchBoost";
        if lb.duration_ms == 0 || lb.duration_ms > MAX_BOOST_MS {
            out.push(Issue::error(
                format!("{path}.boost_rate_limit_ms"),
                format!("harus 1..={MAX_BOOST_MS} ms, nilai sekarang {}", lb.duration_ms),
            ));
        }
        let profile = self.profile(active);
        for (slot, _) in self.active_clusters() {
            match lb.freq[slot] {
                None => out.push(Issue::error(
                    format!("{path}.BoostFreq.c{slot}"),
                    "wajib diisi untuk cluster aktif saat LaunchBoost menyala",
                )),
                Some(f) => {
                    if let Some(max) = profile.clusters[slot].max_freq {
                        if f < max {
                            out.push(Issue::warn(
                                format!("{path}.BoostFreq.c{slot}"),
                                format!("boost {f} kHz lebih rendah dari MaxFreq {max} kHz di mode {active}"),
                            ));
                        }
                    }
                }
            }
        }
    }

    fn check_cpuset(&self, out: &mut Vec<Issue>) {
        let cs = &self.function.cpuset;
        if !cs.enable {
            return;
        }
        let fields = [
            ("top_app", &cs.top_app),
            ("foreground", &cs.foreground),
            ("restricted", &cs.restricted),
            ("system_background", &cs.system_background),
            ("background", &cs.background),
        ];
        for (name, value) in fields {
            if let Err(e) = parse_cpu_list(value) {
                out.push(Issue::error(format!("Function.Cpuset.{name}"), e));
            }
        }
    }

    fn check_scheduler(&self, out: &mut Vec<Issue>) {
        let sc = &self.function.scheduler;
        if !sc.enable {
            return;
        }
        for (name, v) in [("sched_util_clamp_min", sc.util_clamp_min), ("sched_util_clamp_max", sc.util_clamp_max)] {
            if let Some(v) = v {
                if v > UCLAMP_SCALE {
                    out.push(Issue::error(
                        format!("Function.Scheduler.{name}"),
                        format!("maksimum {UCLAMP_SCALE}, nilai sekarang {v}"),
                    ));
                }
            }
        }
        if let Some(v) = sc.util_clamp_min_rt_default {
            if v > UCLAMP_SCALE {
                out.push(Issue::error(
                    "Function.Scheduler.sched_util_clamp_min_rt_default",
                    format!("maksimum {UCLAMP_SCALE}, nilai sekarang {v}"),
                ));
            }
        }
        if let Some(v) = sc.pelt_multiplier {
            if !matches!(v, 1 | 2 | 4) {
                out.push(Issue::warn(
                    "Function.Scheduler.sched_pelt_multiplier",
                    format!("kernel Android hanya menerima 1, 2 atau 4 (nilai sekarang {v}); kemungkinan ditolak"),
                ));
            }
        }
        if let (Some(lo), Some(hi)) = (sc.util_clamp_min, sc.util_clamp_max) {
            if lo > hi {
                out.push(Issue::error(
                    "Function.Scheduler.sched_util_clamp_min",
                    format!("min ({lo}) lebih besar dari max ({hi})"),
                ));
            }
        }
    }

    /// Walt/devfreq/IRQ global.
    fn check_global_nodes(&self, out: &mut Vec<Issue>) {
        let f = &self.function;
        let err = |out: &mut Vec<Issue>, path: String, msg: String| out.push(Issue::error(path, msg));
        check_keyvals("Function.Walt", &f.walt, false, out, &err);
        check_keyvals("Function.Devfreq", &f.devfreq, true, out, &err);
        if let Some(c) = &f.irq_affinity {
            if let Err(e) = parse_cpu_list(c) {
                err(out, "Function.IrqAffinity".into(), e);
            }
        }
    }

    fn check_mode_nodes(&self, mode: Mode, push: &dyn Fn(&mut Vec<Issue>, String, String), out: &mut Vec<Issue>) {
        let p = self.profile(mode);
        let base = format!("Switch.{mode}");
        check_keyvals(&format!("{base}.Walt"), &p.walt, false, out, push);
        check_keyvals(&format!("{base}.Devfreq"), &p.devfreq, true, out, push);
        if let Some(c) = &p.irq_affinity {
            if let Err(e) = parse_cpu_list(c) {
                push(out, format!("{base}.IrqAffinity"), e);
            }
        }
        let cs = &p.cpuset;
        for (name, v) in [
            ("top_app", &cs.top_app),
            ("foreground", &cs.foreground),
            ("restricted", &cs.restricted),
            ("system_background", &cs.system_background),
            ("background", &cs.background),
        ] {
            if let Some(Err(e)) = v.as_deref().map(parse_cpu_list) {
                push(out, format!("{base}.Cpuset.{name}"), e);
            }
        }
        let (g, o) = (&self.function.uclamp, &p.uclamp);
        for (name, glob, ov) in [
            ("top_app", g.top_app, o.top_app),
            ("background", g.background, o.background),
            ("system_background", g.system_background, o.system_background),
        ] {
            for (suffix, v) in [("min", ov.min), ("max", ov.max)] {
                if v.is_some_and(|v| v > UCLAMP_SCALE) {
                    push(out, format!("{base}.Uclamp.{name}_{suffix}"), format!("skala 0..={UCLAMP_SCALE}"));
                }
            }
            // Nilai efektif (override atau global) tidak boleh min > max.
            if g.enable {
                if let (Some(lo), Some(hi)) = (ov.min.or(glob.min), ov.max.or(glob.max)) {
                    if lo > hi {
                        push(out, format!("{base}.Uclamp.{name}_min"), format!("min efektif ({lo}) lebih besar dari max efektif ({hi})"));
                    }
                }
            }
        }
    }

    fn check_uclamp(&self, out: &mut Vec<Issue>) {
        let uc = &self.function.uclamp;
        if !uc.enable {
            return;
        }
        let groups = [
            ("top_app", uc.top_app),
            ("background", uc.background),
            ("system_background", uc.system_background),
        ];
        for (name, range) in groups {
            for (suffix, v) in [("min", range.min), ("max", range.max)] {
                if let Some(v) = v {
                    if v > UCLAMP_SCALE {
                        out.push(Issue::error(
                            format!("Function.Uclamp.{name}_{suffix}"),
                            format!("skala 0..={UCLAMP_SCALE}, nilai sekarang {v}"),
                        ));
                    }
                }
            }
            if let (Some(lo), Some(hi)) = (range.min, range.max) {
                if lo > hi {
                    out.push(Issue::error(
                        format!("Function.Uclamp.{name}_min"),
                        format!("min ({lo}) lebih besar dari max ({hi})"),
                    ));
                }
            }
        }
    }

    fn check_apps(&self, out: &mut Vec<Issue>) {
        if !self.apps.enable {
            return;
        }
        if self.apps.apps.is_empty() {
            out.push(Issue::warn("AppProfiles.apps", "aktif tetapi daftar kosong"));
        }
        for (package, mode) in &self.apps.apps {
            let path = format!("AppProfiles.apps.{package}");
            let valid = !package.is_empty()
                && package.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
            if !valid {
                out.push(Issue::error(path.clone(), "nama paket hanya boleh huruf, angka, '.' dan '_'"));
            }
            if !self.profile(*mode).present {
                out.push(Issue::error(path, format!("Switch.{mode} tidak ada di config")));
            }
        }
    }

    fn check_auto(&self, out: &mut Vec<Issue>) {
        let a = &self.auto;
        if !a.enable {
            return;
        }
        if a.poll_interval_s < 5 {
            out.push(Issue::warn("AutoMode.poll_interval_s", format!("{} terlalu kecil, dipakai 5 detik", a.poll_interval_s)));
        }
        let rules = [
            ("ScreenOff", &a.screen_off),
            ("LowBattery", &a.low_battery),
            ("HighTemp", &a.high_temp),
            ("Charging", &a.charging),
        ];
        for (name, rule) in rules {
            if !rule.enable {
                continue;
            }
            if !self.profile(rule.mode).present {
                out.push(Issue::error(
                    format!("AutoMode.{name}.mode"),
                    format!("Switch.{} tidak ada di config", rule.mode),
                ));
            }
        }
        if a.schedule.enable {
            if a.schedule.from_min == a.schedule.to_min {
                out.push(Issue::error("AutoMode.Schedule.to", "sama dengan 'from'; jendela kosong"));
            }
            if !self.profile(a.schedule.mode).present {
                out.push(Issue::error("AutoMode.Schedule.mode", format!("Switch.{} tidak ada di config", a.schedule.mode)));
            }
        }
        if a.screen_off_delay_s > 86_400 {
            out.push(Issue::error("AutoMode.ScreenOff.delay_s", "maksimum 86400 detik"));
        }
        if a.low_battery.enable && !(1..=99).contains(&a.low_battery.threshold) {
            out.push(Issue::error("AutoMode.LowBattery.threshold", "harus 1..=99 (persen)"));
        }
        if a.high_temp.enable && !(30..=80).contains(&a.high_temp.threshold) {
            out.push(Issue::error("AutoMode.HighTemp.threshold", "harus 30..=80 (derajat Celsius)"));
        }
    }

    fn check_mode(&self, mode: Mode, is_active: bool, out: &mut Vec<Issue>) {
        let profile = self.profile(mode);
        let base = format!("Switch.{mode}");
        let push = |out: &mut Vec<Issue>, path: String, msg: String| {
            out.push(if is_active { Issue::error(path, msg) } else { Issue::warn(path, msg) });
        };

        if !profile.present {
            if is_active {
                out.push(Issue::error(base, "section mode ini tidak ada di config"));
            }
            return;
        }

        self.check_mode_nodes(mode, &push, out);

        if self.function.scheduler.enable {
            let ms = &profile.scheduler;
            if let Some(v) = ms.util_clamp_min_rt_default.filter(|v| *v > UCLAMP_SCALE) {
                push(
                    out,
                    format!("{base}.Scheduler.sched_util_clamp_min_rt_default"),
                    format!("maksimum {UCLAMP_SCALE}, nilai sekarang {v}"),
                );
            }
            if let Some(v) = ms.pelt_multiplier.filter(|v| !matches!(v, 1 | 2 | 4)) {
                out.push(Issue::warn(
                    format!("{base}.Scheduler.sched_pelt_multiplier"),
                    format!("kernel Android hanya menerima 1, 2 atau 4 (nilai sekarang {v}); kemungkinan ditolak"),
                ));
            }
        }

        for (slot, _) in self.active_clusters() {
            let c = &profile.clusters[slot];
            if c.min_freq.is_none() {
                push(out, format!("{base}.MinFreq.c{slot}"), "wajib diisi untuk cluster aktif".into());
            }
            if c.max_freq.is_none() {
                push(out, format!("{base}.MaxFreq.c{slot}"), "wajib diisi untuk cluster aktif".into());
            }
            if c.governor.is_empty() {
                push(out, format!("{base}.governor.c{slot}"), "wajib diisi untuk cluster aktif".into());
            }
            if let (Some(lo), Some(hi)) = (c.min_freq, c.max_freq) {
                if lo > hi {
                    push(
                        out,
                        format!("{base}.MinFreq.c{slot}"),
                        format!("MinFreq {lo} kHz lebih besar dari MaxFreq {hi} kHz"),
                    );
                }
            }
        }
    }
}

/// Nama node relatif aman (tanpa `..`, tanpa `/` di depan) dan nilai satu baris. Devfreq: `perangkat/daun`
/// dengan daun `min_freq`/`max_freq`/`governor`, frekuensi harus angka.
fn check_keyvals(
    base: &str,
    items: &KeyVals,
    devfreq: bool,
    out: &mut Vec<Issue>,
    report: &dyn Fn(&mut Vec<Issue>, String, String),
) {
    for (key, value) in items {
        let path = format!("{base}.{key}");
        let ok_chars = key.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./,:@+".contains(&b));
        if key.is_empty() || key.starts_with('/') || key.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") || !ok_chars {
            report(out, path, "nama node tidak valid (relatif, tanpa '..', karakter A-Z a-z 0-9 _ - . / , : @ +)".into());
            continue;
        }
        if value.contains('\n') || value.len() > 128 {
            report(out, path, "nilai harus satu baris, maksimum 128 karakter".into());
            continue;
        }
        if devfreq {
            let parts: Vec<&str> = key.split('/').collect();
            let leaf = parts.last().copied().unwrap_or("");
            if parts.len() != 2 || !matches!(leaf, "min_freq" | "max_freq" | "governor") {
                report(out, path, "bentuk harus <perangkat>/<min_freq|max_freq|governor>".into());
            } else if leaf != "governor" && !value.bytes().all(|b| b.is_ascii_digit()) {
                report(out, path, format!("{leaf} harus angka (Hz), nilai sekarang '{value}'"));
            }
        }
    }
}
