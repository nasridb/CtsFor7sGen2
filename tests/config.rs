use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use ctsd::config::{self, Config, ConfigError, Issue, Mode, ModeScheduler, Severity};
use ctsd::logger::Level;

const FIXTURE: &str = include_str!("fixtures/legacy_config.json");

fn temp_file(name: &str, content: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ctsd-cfg-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    fs::write(&path, content).unwrap();
    path
}

fn errors(text: &str, mode: Mode) -> Vec<String> {
    let (cfg, mut issues) = Config::parse(text).expect("parse");
    issues.extend(cfg.check(mode));
    issues
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| format!("{}: {}", i.path, i.message))
        .collect()
}

#[test]
fn legacy_config_parses_and_passes_for_every_mode() {
    let (cfg, _) = Config::parse(FIXTURE).expect("fixture harus terparse");
    assert_eq!(cfg.meta.loglevel, Level::Info);
    assert_eq!(cfg.policy, [Some(0), Some(2), Some(5), Some(7)]);
    assert!(cfg.function.launch_boost.enable);
    assert_eq!(cfg.function.launch_boost.duration_ms, 48);
    assert_eq!(cfg.function.launch_boost.freq[1], Some(2515200));
    // Knob CFS lama di config lama diabaikan; knob baru default tidak diatur.
    assert_eq!(cfg.function.scheduler.pelt_multiplier, None);
    assert_eq!(cfg.function.scheduler.util_clamp_min_rt_default, None);
    assert_eq!(cfg.function.uclamp.background.max, Some(460));

    for mode in Mode::ALL {
        assert!(errors(FIXTURE, mode).is_empty(), "mode {mode}: {:?}", errors(FIXTURE, mode));
        assert!(cfg.profile(mode).present);
    }
}

#[test]
fn legacy_tunables_keep_order_and_skip_empty_slots() {
    let (cfg, _) = Config::parse(FIXTURE).unwrap();
    let c0 = &cfg.profile(Mode::Powersave).clusters[0];
    let names: Vec<&str> = c0.tunables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["boost", "down_rate_limit_us", "hispeed_load", "pl", "rtg_boost_freq", "target_loads", "up_rate_limit_us"]
    );
    let target_loads = c0.tunables.iter().find(|t| t.name == "target_loads").unwrap();
    assert_eq!(target_loads.value, "-6 811360:-13");
    assert_eq!(c0.governor, "walt");
    assert_eq!(c0.min_freq, Some(364800));
    assert_eq!(c0.max_freq, Some(1516800));
}

#[test]
fn compact_tunable_format_and_numeric_values() {
    let text = r#"{
        "Policy": {"c0": 0, "c1": -1, "c2": 255, "c3": -1},
        "Function": {"LaunchBoost": {"enable": false, "boost_rate_limit_ms": 48}},
        "Switch": {"balance": {
            "MinFreq": {"c0": 364800}, "MaxFreq": {"c0": "1670400"}, "governor": {"c0": "walt"},
            "SchedParam": {"c0": {"up_rate_limit_us": 2000, "hispeed_load": "90", "empty": ""}}
        }}
    }"#;
    let (cfg, issues) = Config::parse(text).unwrap();
    let c0 = &cfg.profile(Mode::Balance).clusters[0];
    assert_eq!(c0.min_freq, Some(364800));
    assert_eq!(c0.max_freq, Some(1670400));
    let tunables: Vec<(&str, &str)> = c0.tunables.iter().map(|t| (t.name.as_str(), t.value.as_str())).collect();
    assert_eq!(tunables, [("up_rate_limit_us", "2000"), ("hispeed_load", "90")]);
    assert!(issues.iter().any(|i| i.path.ends_with("empty")), "tunable kosong harus diberi Warn");
    assert_eq!(cfg.policy, [Some(0), None, None, None]);
    assert!(errors(text, Mode::Balance).is_empty());
}

#[test]
fn missing_sections_default_instead_of_failing() {
    let text = r#"{"Policy": {"c0": 0}}"#;
    let (cfg, _) = Config::parse(text).unwrap();
    assert!(!cfg.function.uclamp.enable);
    assert!(!cfg.function.cpuset.enable);
    assert!(!cfg.profile(Mode::Fast).present);
    // mode aktif yang section-nya tidak ada tetap Error
    assert!(errors(text, Mode::Balance).iter().any(|e| e.starts_with("Switch.balance")));
}

#[test]
fn out_of_range_policy_is_hard_error_with_path() {
    let err = Config::parse(r#"{"Policy": {"c0": 99}}"#).unwrap_err();
    match err {
        ConfigError::Invalid { path, .. } => assert_eq!(path, "Policy.c0"),
        other => panic!("diharapkan Invalid, dapat {other:?}"),
    }
}

#[test]
fn legacy_core_online_is_ignored_with_a_warning_only_when_it_asks_for_offline() {
    // WebUI lama selalu menulis CoreOnline saat Save. Semua 1 = diam; ada 0 = peringatan, bukan error.
    let all_on = r#"{"Switch": {"balance": {"CoreOnline": {"Core0": 1, "Core7": 1}}}}"#;
    let (_, issues) = Config::parse(all_on).expect("harus terparse");
    assert!(!issues.iter().any(|i| i.path.contains("CoreOnline")), "{issues:?}");

    let off = r#"{"Switch": {"balance": {"CoreOnline": {"Core3": 0, "Core7": 0}}}}"#;
    let (_, issues) = Config::parse(off).expect("nilai 0 tidak boleh menolak config");
    let w: Vec<_> = issues.iter().filter(|i| i.path.contains("CoreOnline")).collect();
    assert_eq!(w.len(), 1, "{issues:?}");
    assert!(!w[0].is_error());
    assert!(w[0].message.contains("Core3") && w[0].message.contains("Core7"), "{}", w[0].message);

    // Nilai aneh tidak lagi memblokir config: bagian ini sudah tidak berfungsi.
    let weird = r#"{"Switch": {"balance": {"CoreOnline": {"Core3": 2}}}}"#;
    assert!(Config::parse(weird).is_ok());
}

#[test]
fn scheduler_new_knobs_are_validated() {
    let ok = r#"{"Function": {"Scheduler": {"enable": true, "sched_pelt_multiplier": "2", "sched_util_clamp_min_rt_default": "512"}}}"#;
    let (cfg, _) = Config::parse(ok).unwrap();
    assert_eq!(cfg.function.scheduler.pelt_multiplier, Some(2));
    assert_eq!(cfg.function.scheduler.util_clamp_min_rt_default, Some(512));
    assert!(errors(ok, Mode::Balance).iter().all(|e| !e.contains("sched_")), "{:?}", errors(ok, Mode::Balance));

    let too_big = r#"{"Function": {"Scheduler": {"enable": true, "sched_util_clamp_min_rt_default": "2000"}}}"#;
    assert!(errors(too_big, Mode::Balance).iter().any(|e| e.contains("sched_util_clamp_min_rt_default")));

    // pelt_multiplier di luar 1/2/4: peringatan saja (kernel yang memutuskan), bukan error.
    let odd = r#"{"Function": {"Scheduler": {"enable": true, "sched_pelt_multiplier": "3"}}}"#;
    let (_, issues) = Config::parse(odd).unwrap();
    assert!(issues.iter().all(|i| !i.path.contains("pelt")), "peringatan datang dari check(), bukan parse");
    let cfg = Config::parse(odd).unwrap().0;
    let found: Vec<_> = cfg.check(Mode::Balance).into_iter().filter(|i| i.path.contains("pelt")).collect();
    assert_eq!(found.len(), 1);
    assert!(!found[0].is_error());
}

#[test]
fn unknown_loglevel_falls_back_with_warning() {
    let (cfg, issues) = Config::parse(r#"{"meta": {"loglevel": "VERBOSE"}}"#).unwrap();
    assert_eq!(cfg.meta.loglevel, Level::Info);
    assert!(issues.iter().any(|i| i.path == "meta.loglevel" && i.severity == Severity::Warn));
}

#[test]
fn semantic_checks_catch_real_mistakes() {
    let text = r#"{
        "Policy": {"c0": 0, "c1": 0},
        "Function": {
            "Cpuset": {"enable": true, "top_app": "0-7", "foreground": "0-x", "restricted": "0-4",
                       "system_background": "0-1", "background": "0-1"},
            "LaunchBoost": {"enable": true, "boost_rate_limit_ms": 9000, "BoostFreq": {"c0": "1000000"}},
            "Scheduler": {"enable": true, "sched_util_clamp_min": 2000},
            "Uclamp": {"enable": true, "background_min": 600, "background_max": 460}
        },
        "Switch": {"balance": {
            "MinFreq": {"c0": 2000000, "c1": 300000}, "MaxFreq": {"c0": 1000000},
            "governor": {"c0": "walt"}
        }}
    }"#;
    let errs = errors(text, Mode::Balance);
    let has = |needle: &str| errs.iter().any(|e| e.contains(needle));
    assert!(has("Function.Cpuset.foreground"), "{errs:?}");
    assert!(has("boost_rate_limit_ms"), "{errs:?}");
    assert!(has("BoostFreq.c1"), "{errs:?}");
    assert!(has("sched_util_clamp_min"), "{errs:?}");
    assert!(has("Function.Uclamp.background_min"), "{errs:?}");
    assert!(has("Switch.balance.MinFreq.c0"), "min > max: {errs:?}");
    assert!(has("Switch.balance.MaxFreq.c1"), "{errs:?}");
    assert!(has("Switch.balance.governor.c1"), "{errs:?}");
}

#[test]
fn inactive_mode_problems_are_only_warnings() {
    // Kosongkan governor c0 di mode pertama pada fixture (powersave).
    let text = FIXTURE.replacen("\"c0\": \"walt\"", "\"c0\": \"\"", 1);
    assert_ne!(text, FIXTURE, "penggantian harus mengubah fixture");
    let (cfg, issues) = Config::parse(&text).unwrap();
    assert!(cfg.profile(Mode::Powersave).clusters[0].governor.is_empty());

    // Saat balance aktif: powersave yang cacat hanya Warn.
    let mut all = issues.clone();
    all.extend(cfg.check(Mode::Balance));
    assert!(all.iter().all(|i| i.severity != Severity::Error), "{all:?}");
    assert!(
        all.iter().any(|i| i.severity == Severity::Warn && i.path == "Switch.powersave.governor.c0"),
        "{all:?}"
    );

    // Saat powersave aktif: masalah yang sama menjadi Error.
    let strict = cfg.check(Mode::Powersave);
    assert!(strict.iter().any(|i| i.is_error() && i.path == "Switch.powersave.governor.c0"), "{strict:?}");
}

#[test]
fn duplicate_policy_is_a_warning() {
    let (cfg, _) = Config::parse(r#"{"Policy": {"c0": 4, "c1": 4}}"#).unwrap();
    let issues = cfg.check(Mode::Balance);
    assert!(issues.iter().any(|i| i.severity == Severity::Warn && i.path == "Policy.c1"));
}

#[test]
fn load_reports_missing_file_as_io() {
    let missing = std::env::temp_dir().join("ctsd-does-not-exist.json");
    let err = config::load(&missing, Mode::Balance, 3, Duration::from_millis(1)).unwrap_err();
    assert!(matches!(err, ConfigError::Io { .. }));
}

#[test]
fn load_retries_then_fails_on_broken_json() {
    let path = temp_file("broken", "{ \"meta\": ");
    let err = config::load(&path, Mode::Balance, 3, Duration::from_millis(1)).unwrap_err();
    assert!(matches!(err, ConfigError::Json(_)));
}

#[test]
fn load_succeeds_on_fixture_and_read_mode_works() {
    let path = temp_file("ok", FIXTURE);
    let loaded = config::load(&path, Mode::Fast, 1, Duration::ZERO).unwrap();
    assert_eq!(loaded.mode, Mode::Fast);

    let mode_file = path.with_file_name("mode.txt");
    fs::write(&mode_file, "Performance\nignored\n").unwrap();
    assert_eq!(config::read_mode(&mode_file).unwrap(), Mode::Performance);
    fs::write(&mode_file, "turbo\n").unwrap();
    assert!(matches!(config::read_mode(&mode_file), Err(ConfigError::Invalid { .. })));
}

#[test]
fn load_rejects_config_with_errors() {
    let path = temp_file("bad", r#"{"Policy": {"c0": 0}, "Switch": {"balance": {}}}"#);
    match config::load(&path, Mode::Balance, 1, Duration::ZERO).unwrap_err() {
        ConfigError::Check(issues) => assert!(issues.iter().any(|i| i.is_error())),
        other => panic!("diharapkan Check, dapat {other:?}"),
    }
}

#[test]
fn per_mode_scheduler_override_is_parsed_and_validated() {
    let text = r#"{"Function": {"Scheduler": {"enable": true}},
        "Switch": {"powersave": {"Scheduler": {"sched_pelt_multiplier": "4", "sched_util_clamp_min_rt_default": 2000}},
                   "balance": {}}}"#;
    let (cfg, _) = Config::parse(text).unwrap();
    let ps = cfg.profile(Mode::Powersave).scheduler;
    assert_eq!((ps.pelt_multiplier, ps.util_clamp_min_rt_default), (Some(4), Some(2000)));
    assert_eq!(cfg.profile(Mode::Balance).scheduler, ModeScheduler::default());

    // rt_default di luar 0..=1024: Error pada mode aktif, Warn pada mode lain.
    let in_path = |mode: Mode| -> Vec<Issue> {
        cfg.check(mode).into_iter().filter(|i| i.path == "Switch.powersave.Scheduler.sched_util_clamp_min_rt_default").collect()
    };
    assert!(in_path(Mode::Powersave).iter().all(Issue::is_error) && in_path(Mode::Powersave).len() == 1);
    assert!(in_path(Mode::Balance).iter().all(|i| !i.is_error()) && in_path(Mode::Balance).len() == 1);

    // pelt di luar 1/2/4: selalu Warn.
    let odd = r#"{"Function": {"Scheduler": {"enable": true}}, "Switch": {"fast": {"Scheduler": {"sched_pelt_multiplier": "3"}}}}"#;
    let cfg = Config::parse(odd).unwrap().0;
    let found: Vec<_> = cfg.check(Mode::Fast).into_iter().filter(|i| i.path == "Switch.fast.Scheduler.sched_pelt_multiplier").collect();
    assert_eq!(found.len(), 1);
    assert!(!found[0].is_error());

    // Scheduler.enable=false: tidak ada temuan per-mode.
    let off = text.replace(r#""enable": true"#, r#""enable": false"#);
    let cfg = Config::parse(&off).unwrap().0;
    assert!(cfg.check(Mode::Powersave).iter().all(|i| !i.path.contains("Scheduler")));
}

fn issue_paths(text: &str, mode: Mode) -> Vec<(String, bool)> {
    let (cfg, mut issues) = Config::parse(text).expect("parse");
    issues.extend(cfg.check(mode));
    issues.into_iter().map(|i| (i.path.clone(), i.is_error())).collect()
}

#[test]
fn per_mode_nodes_are_parsed_and_validated() {
    let text = r#"{"Function": {"Cpuset": {"enable": true, "top_app": "0-7"},
                                "Uclamp": {"enable": true, "top_app_max": "400"},
                                "Walt": {"sched_init_task_load": "15", "input_boost/input_boost_ms": "40"},
                                "Devfreq": {"ddr/max_freq": "800000000"}, "IrqAffinity": "0-3"},
        "Switch": {"powersave": {"Cpuset": {"top_app": "0-x"}, "Uclamp": {"top_app_min": "500"},
                                 "Walt": {"../evil": "1", "ok/leaf": "2"},
                                 "Devfreq": {"ddr/weird": "1", "ddr/min_freq": "abc"}, "IrqAffinity": "9-1"},
                   "balance": {"Walt": {"x": "1\n2"}}}}"#;
    let (cfg, _) = Config::parse(text).unwrap();
    assert_eq!(cfg.function.walt.len(), 2);
    assert_eq!(cfg.function.irq_affinity.as_deref(), Some("0-3"));
    assert_eq!(cfg.profile(Mode::Powersave).walt[1], ("ok/leaf".to_owned(), "2".to_owned()));

    let ps = issue_paths(text, Mode::Powersave);
    let has = |p: &str, err: bool| ps.iter().any(|(path, e)| path == p && *e == err);
    assert!(has("Switch.powersave.Cpuset.top_app", true), "{ps:?}");
    assert!(has("Switch.powersave.Walt.../evil", true), "{ps:?}");
    assert!(!ps.iter().any(|(p, _)| p == "Switch.powersave.Walt.ok/leaf"), "{ps:?}");
    assert!(has("Switch.powersave.Devfreq.ddr/weird", true), "{ps:?}");
    assert!(has("Switch.powersave.Devfreq.ddr/min_freq", true), "{ps:?}");
    assert!(has("Switch.powersave.IrqAffinity", true), "{ps:?}");
    // min efektif 500 (override) > max efektif 400 (global)
    assert!(has("Switch.powersave.Uclamp.top_app_min", true), "{ps:?}");
    // Mode lain hanya Warn.
    let other = issue_paths(text, Mode::Balance);
    assert!(other.iter().filter(|(p, _)| p.starts_with("Switch.powersave.")).all(|(_, e)| !e), "{other:?}");
    assert!(other.iter().any(|(p, e)| p == "Switch.balance.Walt.x" && *e), "nilai multi-baris di mode aktif = Error: {other:?}");
}

#[test]
fn global_walt_and_devfreq_errors_are_fatal() {
    let text = r#"{"Function": {"Walt": {"/abs": "1"}, "Devfreq": {"a/b/min_freq": "1"}, "IrqAffinity": "zz"}}"#;
    let p = issue_paths(text, Mode::Balance);
    for path in ["Function.Walt./abs", "Function.Devfreq.a/b/min_freq", "Function.IrqAffinity"] {
        assert!(p.iter().any(|(x, e)| x == path && *e), "{path}: {p:?}");
    }
}

#[test]
fn new_auto_rules_parse_and_validate() {
    let text = r#"{"AutoMode": {"enable": true,
        "ScreenOff": {"enable": true, "mode": "powersave", "delay_s": 300},
        "Charging": {"enable": true, "mode": "performance"},
        "Schedule": {"enable": true, "from": "22:30", "to": "05:45", "mode": "powersave"}},
        "Switch": {"powersave": {}, "balance": {}, "performance": {}, "fast": {}}}"#;
    let (cfg, _) = Config::parse(text).unwrap();
    assert_eq!(cfg.auto.screen_off_delay_s, 300);
    assert_eq!((cfg.auto.charging.enable, cfg.auto.charging.mode), (true, Mode::Performance));
    assert_eq!((cfg.auto.schedule.from_min, cfg.auto.schedule.to_min), (22 * 60 + 30, 5 * 60 + 45));
    assert!(!issue_paths(text, Mode::Balance).iter().any(|(p, e)| p.starts_with("AutoMode") && *e));

    // Default tanpa section: semua nonaktif, perilaku lama.
    let (cfg, _) = Config::parse(r#"{"AutoMode": {"enable": true}}"#).unwrap();
    assert!(!cfg.auto.charging.enable && !cfg.auto.schedule.enable && cfg.auto.screen_off_delay_s == 0);

    // Format jam salah = kesalahan parse; from == to = Error validasi; mode tanpa section = Error.
    assert!(Config::parse(r#"{"AutoMode": {"Schedule": {"enable": true, "from": "25:00"}}}"#).is_err());
    let same = r#"{"AutoMode": {"enable": true, "Schedule": {"enable": true, "from": "01:00", "to": "01:00"}}}"#;
    assert!(issue_paths(same, Mode::Balance).iter().any(|(p, e)| p == "AutoMode.Schedule.to" && *e));
    let nomode = r#"{"AutoMode": {"enable": true, "Charging": {"enable": true, "mode": "fast"}}, "Switch": {"balance": {}}}"#;
    assert!(issue_paths(nomode, Mode::Balance).iter().any(|(p, e)| p == "AutoMode.Charging.mode" && *e));
}
