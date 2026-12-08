//! Auto-mode (M9): menurunkan mode efektif saat layar mati, baterai rendah, atau suhu tinggi.
//!
//! - Aturan hanya **menurunkan** mode dari pilihan pengguna; tidak pernah menaikkan.
//! - Baterai dan suhu memakai histeresis supaya tidak bolak-balik di sekitar ambang.
//! - Sensor yang tidak terbaca = aturan itu tidak diputuskan (status terakhir dipertahankan).
//! - Sensor dibaca dari sysfs. Layar: `bl_power` (0 = nyala) bila ada, jika tidak `brightness > 0`.
//!   Di garnet (data pengguna): `panel0-backlight` mati = `bl_power=4`, `brightness=0`; nyala = `bl_power=0`.
//!   Perubahan layar dipantau lewat `poll(POLLPRI)` pada node itu (lihat `screen_watch_paths`).

use crate::config::{AutoMode, Mode};
use crate::sysfs::Sys;

pub const BATTERY_DIR: &str = "/sys/class/power_supply/battery";
pub const BACKLIGHT_DIR: &str = "/sys/class/backlight";

/// Selisih persen di atas ambang agar status "baterai rendah" dilepas.
pub const BATTERY_HYSTERESIS: u32 = 5;
/// Selisih derajat di bawah ambang agar status "panas" dilepas.
pub const TEMP_HYSTERESIS: f32 = 3.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sensors {
    pub screen_on: Option<bool>,
    pub battery_pct: Option<u32>,
    /// `true` bila ada sumber daya eksternal (Charging/Full/Not charging).
    pub charging: Option<bool>,
    pub temp_c: Option<f32>,
}

pub fn read_sensors(sys: &Sys) -> Sensors {
    let mut screen: Option<bool> = None;
    for name in sys.list_dir(BACKLIGHT_DIR) {
        let dir = format!("{BACKLIGHT_DIR}/{name}");
        let on = match sys.read_u32(&format!("{dir}/bl_power")) {
            Some(p) => Some(p == 0),
            None => sys.read_u32(&format!("{dir}/brightness")).map(|b| b > 0),
        };
        if let Some(on) = on {
            screen = Some(screen.unwrap_or(false) || on);
        }
    }
    let charging = sys.read(&format!("{BATTERY_DIR}/status")).and_then(|s| match s.as_str() {
        "Discharging" => Some(false),
        "Charging" | "Full" | "Not charging" => Some(true),
        _ => None,
    });
    let temp_c = sys
        .read(&format!("{BATTERY_DIR}/temp"))
        .and_then(|s| s.parse::<i32>().ok())
        .map(|t| t as f32 / 10.0);
    Sensors {
        screen_on: screen,
        battery_pct: sys.read_u32(&format!("{BATTERY_DIR}/capacity")),
        charging,
        temp_c,
    }
}

/// Node yang berubah saat layar nyala/mati (`bl_power` dan `brightness` tiap backlight yang ada).
pub fn screen_watch_paths(sys: &Sys) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for name in sys.list_dir(BACKLIGHT_DIR) {
        for leaf in ["bl_power", "brightness"] {
            let rel = format!("{BACKLIGHT_DIR}/{name}/{leaf}");
            if sys.exists(&rel) {
                out.push(sys.path(&rel));
            }
        }
    }
    out
}

pub fn describe_screen(on: Option<bool>) -> &'static str {
    match on {
        Some(true) => "nyala",
        Some(false) => "mati",
        None => "tidak terbaca",
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AutoState {
    pub low_battery: bool,
    pub hot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub mode: Mode,
    /// Aturan yang sedang aktif (untuk log).
    pub reasons: Vec<&'static str>,
}

fn lowest(a: Mode, b: Mode) -> Mode {
    if b.index() < a.index() {
        b
    } else {
        a
    }
}

pub fn decide(state: &mut AutoState, cfg: &AutoMode, sensors: &Sensors, base: Mode) -> Decision {
    if !cfg.enable {
        *state = AutoState::default();
        return Decision { mode: base, reasons: Vec::new() };
    }
    let mut mode = base;
    let mut reasons = Vec::new();

    if cfg.screen_off.enable && sensors.screen_on == Some(false) {
        mode = lowest(mode, cfg.screen_off.mode);
        reasons.push("layar mati");
    }

    let rule = cfg.low_battery;
    if !rule.enable || sensors.charging == Some(true) {
        state.low_battery = false;
    } else if let Some(pct) = sensors.battery_pct {
        if state.low_battery {
            if pct >= rule.threshold + BATTERY_HYSTERESIS {
                state.low_battery = false;
            }
        } else if pct <= rule.threshold {
            state.low_battery = true;
        }
    }
    if state.low_battery {
        mode = lowest(mode, rule.mode);
        reasons.push("baterai rendah");
    }

    let rule = cfg.high_temp;
    if !rule.enable {
        state.hot = false;
    } else if let Some(t) = sensors.temp_c {
        let thr = rule.threshold as f32;
        if state.hot {
            if t <= thr - TEMP_HYSTERESIS {
                state.hot = false;
            }
        } else if t >= thr {
            state.hot = true;
        }
    }
    if state.hot {
        mode = lowest(mode, rule.mode);
        reasons.push("suhu tinggi");
    }

    Decision { mode, reasons }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AutoRule;

    fn cfg() -> AutoMode {
        let rule = |threshold, mode| AutoRule { enable: true, threshold, mode };
        AutoMode {
            enable: true,
            poll_interval_s: 30,
            screen_off: rule(0, Mode::Powersave),
            low_battery: rule(20, Mode::Powersave),
            high_temp: rule(42, Mode::Balance),
        }
    }

    fn s(screen: Option<bool>, pct: Option<u32>, charging: Option<bool>, temp: Option<f32>) -> Sensors {
        Sensors { screen_on: screen, battery_pct: pct, charging, temp_c: temp }
    }

    #[test]
    fn disabled_returns_base() {
        let mut st = AutoState { low_battery: true, hot: true };
        let off = AutoMode::default();
        let d = decide(&mut st, &off, &s(Some(false), Some(1), Some(false), Some(60.0)), Mode::Fast);
        assert_eq!(d.mode, Mode::Fast);
        assert_eq!(st, AutoState::default());
    }

    #[test]
    fn screen_off_lowers_but_never_raises() {
        let mut st = AutoState::default();
        let d = decide(&mut st, &cfg(), &s(Some(false), None, None, None), Mode::Performance);
        assert_eq!((d.mode, d.reasons), (Mode::Powersave, vec!["layar mati"]));
        let d = decide(&mut st, &cfg(), &s(Some(true), None, None, None), Mode::Performance);
        assert_eq!(d.mode, Mode::Performance);

        // Pengguna sudah di powersave, aturan balance tidak menaikkan.
        let mut c = cfg();
        c.screen_off.mode = Mode::Balance;
        let d = decide(&mut st, &c, &s(Some(false), None, None, None), Mode::Powersave);
        assert_eq!(d.mode, Mode::Powersave);
    }

    #[test]
    fn low_battery_has_hysteresis_and_charging_clears_it() {
        let mut st = AutoState::default();
        let c = cfg();
        let at = |st: &mut AutoState, pct, charging| decide(st, &c, &s(Some(true), Some(pct), Some(charging), None), Mode::Balance).mode;
        assert_eq!(at(&mut st, 25, false), Mode::Balance);
        assert_eq!(at(&mut st, 20, false), Mode::Powersave);
        assert_eq!(at(&mut st, 24, false), Mode::Powersave, "masih di dalam histeresis");
        assert_eq!(at(&mut st, 25, false), Mode::Balance);
        assert_eq!(at(&mut st, 10, false), Mode::Powersave);
        assert_eq!(at(&mut st, 10, true), Mode::Balance, "mengisi daya melepas");
        assert_eq!(at(&mut st, 10, true), Mode::Balance, "tidak aktif lagi saat mengisi");
    }

    #[test]
    fn low_battery_not_entered_while_charging() {
        let mut st = AutoState::default();
        let d = decide(&mut st, &cfg(), &s(Some(true), Some(5), Some(true), None), Mode::Fast);
        assert_eq!(d.mode, Mode::Fast);
    }

    #[test]
    fn high_temp_hysteresis_and_combination_picks_lowest() {
        let mut st = AutoState::default();
        let c = cfg();
        let at = |st: &mut AutoState, t, screen| decide(st, &c, &s(Some(screen), Some(80), Some(false), Some(t)), Mode::Fast);
        assert_eq!(at(&mut st, 41.9, true).mode, Mode::Fast);
        assert_eq!(at(&mut st, 42.0, true).mode, Mode::Balance);
        assert_eq!(at(&mut st, 40.0, true).mode, Mode::Balance, "histeresis");
        assert_eq!(at(&mut st, 39.0, true).mode, Mode::Fast);
        let d = at(&mut st, 45.0, false);
        assert_eq!(d.mode, Mode::Powersave, "gabungan memilih yang terendah");
        assert_eq!(d.reasons, vec!["layar mati", "suhu tinggi"]);
    }

    #[test]
    fn unknown_sensor_keeps_previous_state() {
        let mut st = AutoState { low_battery: true, hot: false };
        let d = decide(&mut st, &cfg(), &s(None, None, None, None), Mode::Balance);
        assert_eq!(d.mode, Mode::Powersave);
    }

    #[test]
    fn reads_sensors_from_fake_sysfs() {
        let root = std::env::temp_dir().join(format!("ctsd-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, v: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, v).unwrap();
        };
        put("sys/class/power_supply/battery/capacity", "57\n");
        put("sys/class/power_supply/battery/status", "Discharging\n");
        put("sys/class/power_supply/battery/temp", "312\n");
        put("sys/class/backlight/panel0-backlight/brightness", "0\n");
        let sys = Sys::with_root(&root);
        let got = read_sensors(&sys);
        assert_eq!(got, s(Some(false), Some(57), Some(false), Some(31.2)));
        put("sys/class/backlight/panel0-backlight/brightness", "1200\n");
        put("sys/class/power_supply/battery/status", "Not charging\n");
        let got = read_sensors(&sys);
        assert_eq!((got.screen_on, got.charging), (Some(true), Some(true)));
        // bl_power menang atas brightness (garnet: mati = bl_power 4, brightness 0).
        put("sys/class/backlight/panel0-backlight/bl_power", "4\n");
        assert_eq!(read_sensors(&sys).screen_on, Some(false));
        put("sys/class/backlight/panel0-backlight/bl_power", "0\n");
        put("sys/class/backlight/panel0-backlight/brightness", "0\n");
        assert_eq!(read_sensors(&sys).screen_on, Some(true));
        assert_eq!(screen_watch_paths(&sys).len(), 2);
        assert_eq!(read_sensors(&Sys::with_root(root.join("nothing"))), Sensors::default());
    }
}
