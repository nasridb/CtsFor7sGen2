//! Konversi `serde_json::Value` (tata letak JSON lama CTS) -> [`Config`].
//!
//! Dibuat toleran: angka boleh berupa string atau number, bagian yang hilang jatuh
//! ke default, dan tunable governor boleh memakai format lama (`Path1/value1`) atau
//! format ringkas (`"nama": "nilai"`). Kesalahan tipe/rentang yang tidak bisa
//! direpresentasikan menjadi `ConfigError::Invalid` lengkap dengan path-nya.

use serde_json::Value;

use super::model::*;
use super::{ConfigError, Issue};
use crate::logger::Level;

/// Penunjuk ke satu node JSON (mungkin tidak ada) beserta path-nya untuk pesan error.
struct Node<'a> {
    value: Option<&'a Value>,
    path: String,
}

impl<'a> Node<'a> {
    fn root(v: &'a Value) -> Self {
        Node { value: Some(v), path: String::new() }
    }

    fn child(&self, key: &str) -> Node<'a> {
        let path = if self.path.is_empty() { key.to_owned() } else { format!("{}.{key}", self.path) };
        Node { value: self.value.and_then(|v| v.get(key)), path }
    }

    fn is_missing(&self) -> bool {
        matches!(self.value, None | Some(Value::Null))
    }

    fn invalid(&self, message: impl Into<String>) -> ConfigError {
        ConfigError::Invalid { path: self.path.clone(), message: message.into() }
    }

    /// String/number/bool -> string. Hilang atau null -> "".
    fn string(&self) -> Result<String, ConfigError> {
        match self.value {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.trim().to_owned()),
            Some(Value::Number(n)) => Ok(n.to_string()),
            Some(Value::Bool(b)) => Ok(if *b { "1" } else { "0" }.to_owned()),
            Some(_) => Err(self.invalid("diharapkan string atau angka")),
        }
    }

    fn boolean(&self) -> Result<bool, ConfigError> {
        match self.value {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::Number(n)) if n.as_i64() == Some(0) => Ok(false),
            Some(Value::Number(n)) if n.as_i64() == Some(1) => Ok(true),
            Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" => Ok(true),
                "false" | "0" | "" => Ok(false),
                _ => Err(self.invalid("diharapkan true/false")),
            },
            Some(_) => Err(self.invalid("diharapkan true/false")),
        }
    }

    fn int(&self, default: i64) -> Result<i64, ConfigError> {
        let s = self.string()?;
        if s.is_empty() {
            return Ok(default);
        }
        s.parse::<i64>().map_err(|_| self.invalid(format!("bukan bilangan bulat: '{s}'")))
    }

    fn opt_u64(&self) -> Result<Option<u64>, ConfigError> {
        let s = self.string()?;
        if s.is_empty() {
            return Ok(None);
        }
        s.parse::<u64>()
            .map(Some)
            .map_err(|_| self.invalid(format!("bukan bilangan bulat non-negatif: '{s}'")))
    }

    fn opt_u32(&self) -> Result<Option<u32>, ConfigError> {
        match self.opt_u64()? {
            None => Ok(None),
            Some(n) => u32::try_from(n)
                .map(Some)
                .map_err(|_| self.invalid(format!("nilai terlalu besar: {n}"))),
        }
    }

    /// Anak-anak objek, urutan berkas dipertahankan.
    fn entries(&self) -> Vec<(String, Node<'a>)> {
        match self.value {
            Some(Value::Object(map)) => map
                .iter()
                .map(|(k, v)| {
                    let path = if self.path.is_empty() { k.clone() } else { format!("{}.{k}", self.path) };
                    (k.clone(), Node { value: Some(v), path })
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn warn(path: &str, message: impl Into<String>) -> Issue {
    Issue::warn(path, message)
}

pub(super) fn convert(root: &Value, issues: &mut Vec<Issue>) -> Result<Config, ConfigError> {
    if !root.is_object() {
        return Err(ConfigError::Invalid {
            path: "$".into(),
            message: "objek JSON di level atas diharapkan".into(),
        });
    }
    let r = Node::root(root);

    let meta = convert_meta(&r.child("meta"), issues)?;
    let policy = convert_policy(&r.child("Policy"))?;
    let function = convert_function(&r.child("Function"), issues)?;

    let switch = r.child("Switch");
    let mut modes: [ModeProfile; 4] = Default::default();
    for mode in Mode::ALL {
        modes[mode.index()] = convert_mode(&switch.child(mode.as_str()), issues)?;
    }

    let auto = convert_auto(&r.child("AutoMode"))?;
    let apps = convert_apps(&r.child("AppProfiles"))?;
    Ok(Config { meta, policy, function, auto, apps, modes })
}

fn convert_meta(n: &Node, issues: &mut Vec<Issue>) -> Result<Meta, ConfigError> {
    let raw_level = n.child("loglevel").string()?;
    let loglevel = if raw_level.is_empty() {
        Level::Info
    } else {
        match raw_level.parse::<Level>() {
            Ok(l) => l,
            Err(()) => {
                issues.push(warn(
                    "meta.loglevel",
                    format!("level '{raw_level}' tidak dikenal, memakai INFO"),
                ));
                Level::Info
            }
        }
    };
    Ok(Meta {
        name: n.child("name").string()?,
        version: n.child("version").int(0)?,
        author: n.child("author").string()?,
        loglevel,
    })
}

fn convert_policy(n: &Node) -> Result<[Option<u32>; CLUSTERS], ConfigError> {
    let mut out = [None; CLUSTERS];
    for (i, slot) in out.iter_mut().enumerate() {
        let c = n.child(&format!("c{i}"));
        let v = c.int(-1)?;
        *slot = match v {
            // -1 (dan nilai negatif lain) serta 255 berarti "slot tidak dipakai".
            v if v < 0 || v == 255 => None,
            0..=31 => Some(v as u32),
            _ => {
                return Err(c.invalid(format!(
                    "policy cpufreq {v} di luar rentang 0..=31 (pakai -1 untuk menonaktifkan slot)"
                )))
            }
        };
    }
    Ok(out)
}

fn convert_function(n: &Node, issues: &mut Vec<Issue>) -> Result<Function, ConfigError> {
    let cs = n.child("Cpuset");
    let cpuset = Cpuset {
        enable: cs.child("enable").boolean()?,
        top_app: cs.child("top_app").string()?,
        foreground: cs.child("foreground").string()?,
        restricted: cs.child("restricted").string()?,
        system_background: cs.child("system_background").string()?,
        background: cs.child("background").string()?,
    };

    let lb = n.child("LaunchBoost");
    let mut freq = [None; CLUSTERS];
    for (i, slot) in freq.iter_mut().enumerate() {
        *slot = lb.child("BoostFreq").child(&format!("c{i}")).opt_u32()?;
    }
    let duration = lb.child("boost_rate_limit_ms").int(0)?;
    let launch_boost = LaunchBoost {
        enable: lb.child("enable").boolean()?,
        duration_ms: u32::try_from(duration.max(0)).unwrap_or(u32::MAX),
        freq,
    };

    let sc = n.child("Scheduler");
    let scheduler = SchedulerTweaks {
        enable: sc.child("enable").boolean()?,
        energy_aware: sc.child("sched_energy_aware").boolean()?,
        schedstats: sc.child("sched_schedstats").boolean()?,
        pelt_multiplier: sc.child("sched_pelt_multiplier").opt_u32()?,
        util_clamp_min_rt_default: sc.child("sched_util_clamp_min_rt_default").opt_u32()?,
        util_clamp_min: sc.child("sched_util_clamp_min").opt_u32()?,
        util_clamp_max: sc.child("sched_util_clamp_max").opt_u32()?,
    };

    // Section Uclamp opsional: konfigurasi lama tanpa section ini dianggap nonaktif.
    let uc = n.child("Uclamp");
    let range = |prefix: &str| -> Result<UclampRange, ConfigError> {
        Ok(UclampRange {
            min: uc.child(&format!("{prefix}_min")).opt_u32()?,
            max: uc.child(&format!("{prefix}_max")).opt_u32()?,
        })
    };
    let uclamp = Uclamp {
        enable: uc.child("enable").boolean()?,
        top_app: range("top_app")?,
        background: range("background")?,
        system_background: range("system_background")?,
    };

    Ok(Function {
        walt: convert_keyvals(&n.child("Walt"), issues)?,
        devfreq: convert_keyvals(&n.child("Devfreq"), issues)?,
        irq_affinity: opt_string(&n.child("IrqAffinity"))?,
        cpuset,
        launch_boost,
        official_mode: n.child("OfficialMode").child("enable").boolean()?,
        load_balancing: n.child("LoadBalancing").child("enable").boolean()?,
        disable_gpu_boost: n.child("DisableGpuBoost").child("enable").boolean()?,
        scheduler,
        uclamp,
    })
}

fn convert_mode(n: &Node, issues: &mut Vec<Issue>) -> Result<ModeProfile, ConfigError> {
    let mut profile = ModeProfile { present: !n.is_missing(), ..ModeProfile::default() };
    if n.is_missing() {
        return Ok(profile);
    }

    for (i, cluster) in profile.clusters.iter_mut().enumerate() {
        let key = format!("c{i}");
        cluster.min_freq = n.child("MinFreq").child(&key).opt_u32()?;
        cluster.max_freq = n.child("MaxFreq").child(&key).opt_u32()?;
        cluster.governor = n.child("governor").child(&key).string()?;
        cluster.tunables = convert_tunables(&n.child("SchedParam").child(&key), issues)?;
    }

    let sc = n.child("Scheduler");
    let ea = sc.child("sched_energy_aware");
    profile.scheduler = ModeScheduler {
        pelt_multiplier: sc.child("sched_pelt_multiplier").opt_u32()?,
        util_clamp_min_rt_default: sc.child("sched_util_clamp_min_rt_default").opt_u32()?,
        energy_aware: if ea.string()?.is_empty() { None } else { Some(ea.boolean()?) },
    };
    let cs = n.child("Cpuset");
    profile.cpuset = CpusetOverride {
        top_app: opt_string(&cs.child("top_app"))?,
        foreground: opt_string(&cs.child("foreground"))?,
        restricted: opt_string(&cs.child("restricted"))?,
        system_background: opt_string(&cs.child("system_background"))?,
        background: opt_string(&cs.child("background"))?,
    };
    let uc = n.child("Uclamp");
    let range = |prefix: &str| -> Result<UclampRange, ConfigError> {
        Ok(UclampRange {
            min: uc.child(&format!("{prefix}_min")).opt_u32()?,
            max: uc.child(&format!("{prefix}_max")).opt_u32()?,
        })
    };
    profile.uclamp = UclampGroups {
        top_app: range("top_app")?,
        background: range("background")?,
        system_background: range("system_background")?,
    };
    profile.walt = convert_keyvals(&n.child("Walt"), issues)?;
    profile.devfreq = convert_keyvals(&n.child("Devfreq"), issues)?;
    profile.irq_affinity = opt_string(&n.child("IrqAffinity"))?;

    // `CoreOnline` (switch online/offline inti) sudah dihapus karena tidak bekerja di garnet.
    // WebUI lama tetap menulisnya saat Save, jadi section ini diabaikan; beri tahu bila ada
    // inti yang diminta offline supaya tidak mengira masih berlaku.
    let online = n.child("CoreOnline");
    let off: Vec<String> = (0..8)
        .filter(|i| online.child(&format!("Core{i}")).int(1).is_ok_and(|v| v == 0))
        .map(|i| format!("Core{i}"))
        .collect();
    if !off.is_empty() {
        issues.push(warn(
            &online.path,
            format!("{} diminta offline, tetapi CoreOnline tidak lagi didukung dan diabaikan", off.join(", ")),
        ));
    }
    Ok(profile)
}

/// String kosong / tidak ada = `None`.
fn opt_string(n: &Node) -> Result<Option<String>, ConfigError> {
    let s = n.string()?;
    Ok(if s.is_empty() { None } else { Some(s) })
}

/// Objek `{"nama": "nilai"}` -> pasangan berurutan; nilai kosong dilewati dengan peringatan.
fn convert_keyvals(n: &Node, issues: &mut Vec<Issue>) -> Result<KeyVals, ConfigError> {
    let mut out = Vec::new();
    for (key, node) in n.entries() {
        let value = node.string()?;
        if key.is_empty() {
            continue;
        }
        if value.is_empty() {
            issues.push(warn(&node.path, format!("'{key}' tanpa nilai, dilewati")));
            continue;
        }
        out.push((key, value));
    }
    Ok(out)
}

/// `Path3` -> `Some(3)` untuk prefix `Path`.
fn indexed_key(key: &str, prefix: &str) -> Option<u32> {
    key.strip_prefix(prefix)?.parse().ok()
}

fn convert_tunables(n: &Node, issues: &mut Vec<Issue>) -> Result<Vec<Tunable>, ConfigError> {
    let entries = n.entries();
    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    let legacy = entries.iter().any(|(k, _)| indexed_key(k, "Path").is_some());

    if legacy {
        // Format lama: Path1/value1 ... Path12/value12, diurut menurut nomor.
        let mut pairs: Vec<(u32, String)> = Vec::new();
        for (key, node) in &entries {
            if let Some(idx) = indexed_key(key, "Path") {
                pairs.push((idx, node.string()?));
            }
        }
        pairs.sort_by_key(|(idx, _)| *idx);
        for (idx, name) in pairs {
            if name.is_empty() {
                continue;
            }
            let value_node = n.child(&format!("value{idx}"));
            let value = value_node.string()?;
            if value.is_empty() {
                issues.push(warn(&value_node.path, format!("tunable '{name}' tanpa nilai, dilewati")));
                continue;
            }
            out.push(Tunable { name, value });
        }
    } else {
        // Format ringkas: "nama": "nilai", urutan berkas dipertahankan.
        for (key, node) in &entries {
            if key.is_empty() {
                continue;
            }
            let value = node.string()?;
            if value.is_empty() {
                issues.push(warn(&node.path, format!("tunable '{key}' tanpa nilai, dilewati")));
                continue;
            }
            out.push(Tunable { name: key.clone(), value });
        }
    }
    Ok(out)
}

fn convert_auto_rule(n: &Node, default: AutoRule) -> Result<AutoRule, ConfigError> {
    if n.is_missing() {
        return Ok(default);
    }
    let mode_node = n.child("mode");
    let mode = if mode_node.is_missing() {
        default.mode
    } else {
        mode_node.string()?.parse::<Mode>().map_err(|m| mode_node.invalid(m))?
    };
    let threshold = n.child("threshold").int(i64::from(default.threshold))?;
    Ok(AutoRule {
        enable: n.child("enable").boolean()?,
        threshold: u32::try_from(threshold).map_err(|_| n.child("threshold").invalid("tidak boleh negatif"))?,
        mode,
    })
}

/// "HH:MM" -> menit sejak 00:00.
pub(crate) fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn convert_schedule(n: &Node, default: ScheduleRule) -> Result<ScheduleRule, ConfigError> {
    if n.is_missing() {
        return Ok(default);
    }
    let time = |key: &str, def: u32| -> Result<u32, ConfigError> {
        let c = n.child(key);
        let s = c.string()?;
        if s.is_empty() {
            return Ok(def);
        }
        parse_hhmm(&s).ok_or_else(|| c.invalid(format!("format harus HH:MM (00:00..23:59), dapat '{s}'")))
    };
    let mode_node = n.child("mode");
    let mode = if mode_node.is_missing() {
        default.mode
    } else {
        mode_node.string()?.parse::<Mode>().map_err(|m| mode_node.invalid(m))?
    };
    Ok(ScheduleRule {
        enable: n.child("enable").boolean()?,
        from_min: time("from", default.from_min)?,
        to_min: time("to", default.to_min)?,
        mode,
    })
}

fn convert_auto(n: &Node) -> Result<AutoMode, ConfigError> {
    let def = AutoMode::default();
    if n.is_missing() {
        return Ok(def);
    }
    let interval = n.child("poll_interval_s").int(i64::from(def.poll_interval_s))?;
    Ok(AutoMode {
        enable: n.child("enable").boolean()?,
        poll_interval_s: u32::try_from(interval)
            .map_err(|_| n.child("poll_interval_s").invalid("tidak boleh negatif"))?,
        screen_off: convert_auto_rule(&n.child("ScreenOff"), def.screen_off)?,
        screen_off_delay_s: {
            let d = n.child("ScreenOff").child("delay_s");
            u32::try_from(d.int(0)?).map_err(|_| d.invalid("tidak boleh negatif"))?
        },
        low_battery: convert_auto_rule(&n.child("LowBattery"), def.low_battery)?,
        high_temp: convert_auto_rule(&n.child("HighTemp"), def.high_temp)?,
        charging: convert_auto_rule(&n.child("Charging"), def.charging)?,
        schedule: convert_schedule(&n.child("Schedule"), def.schedule)?,
    })
}

fn convert_apps(n: &Node) -> Result<AppProfiles, ConfigError> {
    if n.is_missing() {
        return Ok(AppProfiles::default());
    }
    let mut apps = Vec::new();
    for (package, node) in n.child("apps").entries() {
        let mode = node.string()?.parse::<Mode>().map_err(|m| node.invalid(m))?;
        apps.push((package, mode));
    }
    Ok(AppProfiles { enable: n.child("enable").boolean()?, apps })
}
