//! Auto-mode (M9): menurunkan mode efektif saat layar mati (opsional setelah jeda), baterai rendah,
//! suhu tinggi, atau pada jendela jam tertentu; opsional menaikkan saat mengisi daya.
//!
//! - Aturan layar/baterai/suhu/jadwal hanya **menurunkan** mode dari pilihan pengguna. Satu-satunya
//!   yang menaikkan adalah `Charging` (naik ke minimal mode itu); ia dievaluasi lebih dulu, jadi aturan
//!   penurun tetap bisa menurunkan hasilnya (mis. suhu tinggi saat mengisi).
//! - Baterai dan suhu memakai histeresis supaya tidak bolak-balik di sekitar ambang.
//! - Sensor yang tidak terbaca = aturan itu tidak diputuskan (status terakhir dipertahankan).
//! - Sensor dibaca dari sysfs. Layar: `bl_power` (0 = nyala) bila ada, jika tidak `brightness > 0`.
//!   Di garnet (data pengguna): `panel0-backlight` mati = `bl_power=4`, `brightness=0`; nyala = `bl_power=0`.
//!   Perubahan layar dipantau lewat `poll(POLLPRI)` pada node itu (lihat `screen_watch_paths`).

use crate::config::{AutoMode, Mode, ScheduleRule};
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

/// Waktu untuk aturan berbasis durasi dan jam.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    /// Detik sejak boot (termasuk saat suspend). Dipakai untuk jeda layar mati.
    pub boot_s: u64,
    /// Menit sejak 00:00 waktu lokal; `None` bila tidak terbaca.
    pub minute_of_day: Option<u32>,
}

/// Selisih UTC (detik) dari `date +%z` milik Android. Binary musl statis tidak punya database zona waktu
/// Android (`localtime_r` jatuh ke UTC), sedangkan `date` sistem memakai zona yang dipilih pengguna.
/// Hasil di-cache 10 menit (DST/ganti zona); gagal dibaca = `None`.
fn utc_offset_s(boot_s: u64) -> Option<i64> {
    static CACHE: std::sync::Mutex<Option<(u64, Option<i64>)>> = std::sync::Mutex::new(None);
    let mut guard = CACHE.lock().ok()?;
    if let Some((at, off)) = *guard {
        if boot_s.saturating_sub(at) < 600 && (off.is_some() || boot_s.saturating_sub(at) < 60) {
            return off;
        }
    }
    let off = ["/system/bin/date", "date"].iter().find_map(|bin| {
        let out = std::process::Command::new(bin).arg("+%z").output().ok()?;
        if !out.status.success() {
            return None;
        }
        parse_utc_offset(&String::from_utf8_lossy(&out.stdout))
    });
    *guard = Some((boot_s, off));
    off
}

/// "+0800" / "-0330" -> detik.
pub(crate) fn parse_utc_offset(s: &str) -> Option<i64> {
    let s = s.trim();
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits = &s[1..];
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m): (i64, i64) = (digits[..2].parse().ok()?, digits[2..].parse().ok()?);
    (h <= 14 && m < 60).then_some(sign * (h * 3600 + m * 60))
}

/// Menit sejak 00:00 untuk waktu unix `unix_s` pada zona `offset_s`.
pub(crate) fn minute_of_day(unix_s: i64, offset_s: i64) -> u32 {
    ((unix_s + offset_s).rem_euclid(86_400) / 60) as u32
}

/// `with_clock`: ambil jam lokal juga (hanya perlu bila aturan jadwal aktif; memanggil `date` bila cache kedaluwarsa).
pub fn clock_now(with_clock: bool) -> Clock {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` valid dan hidup selama pemanggilan.
    let boot_s = if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } == 0 { ts.tv_sec.max(0) as u64 } else { 0 };
    let minute = with_clock
        .then(|| {
            let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
            Some(minute_of_day(unix, utc_offset_s(boot_s)?)).filter(|_| unix > 0)
        })
        .flatten();
    Clock { boot_s, minute_of_day: minute }
}

fn in_window(rule: &ScheduleRule, minute: u32) -> bool {
    if rule.from_min <= rule.to_min {
        (rule.from_min..rule.to_min).contains(&minute)
    } else {
        minute >= rule.from_min || minute < rule.to_min
    }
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
    /// `Clock::boot_s` saat layar terakhir terlihat mati (None = layar nyala/tidak diketahui).
    pub screen_off_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub mode: Mode,
    /// Aturan yang sedang aktif (untuk log).
    pub reasons: Vec<&'static str>,
}

fn highest(a: Mode, b: Mode) -> Mode {
    if b.index() > a.index() {
        b
    } else {
        a
    }
}

fn lowest(a: Mode, b: Mode) -> Mode {
    if b.index() < a.index() {
        b
    } else {
        a
    }
}

pub fn decide(state: &mut AutoState, cfg: &AutoMode, sensors: &Sensors, clock: &Clock, base: Mode) -> Decision {
    if !cfg.enable {
        *state = AutoState::default();
        return Decision { mode: base, reasons: Vec::new() };
    }
    let mut mode = base;
    let mut reasons = Vec::new();

    if cfg.charging.enable && sensors.charging == Some(true) {
        mode = highest(mode, cfg.charging.mode);
        reasons.push("mengisi daya");
    }

    match sensors.screen_on {
        Some(false) => {
            state.screen_off_since.get_or_insert(clock.boot_s);
        }
        Some(true) => state.screen_off_since = None,
        None => {}
    }
    if cfg.screen_off.enable {
        if let Some(since) = state.screen_off_since {
            if clock.boot_s.saturating_sub(since) >= u64::from(cfg.screen_off_delay_s) {
                mode = lowest(mode, cfg.screen_off.mode);
                reasons.push("layar mati");
            }
        }
    }

    if cfg.schedule.enable && clock.minute_of_day.is_some_and(|m| in_window(&cfg.schedule, m)) {
        mode = lowest(mode, cfg.schedule.mode);
        reasons.push("jadwal");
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
            ..AutoMode::default()
        }
    }

    fn s(screen: Option<bool>, pct: Option<u32>, charging: Option<bool>, temp: Option<f32>) -> Sensors {
        Sensors { screen_on: screen, battery_pct: pct, charging, temp_c: temp }
    }

    #[test]
    fn disabled_returns_base() {
        let mut st = AutoState { low_battery: true, hot: true, screen_off_since: Some(5) };
        let off = AutoMode::default();
        let d = decide(&mut st, &off, &s(Some(false), Some(1), Some(false), Some(60.0)), &Clock::default(), Mode::Fast);
        assert_eq!(d.mode, Mode::Fast);
        assert_eq!(st, AutoState::default());
    }

    #[test]
    fn screen_off_lowers_but_never_raises() {
        let mut st = AutoState::default();
        let d = decide(&mut st, &cfg(), &s(Some(false), None, None, None), &Clock::default(), Mode::Performance);
        assert_eq!((d.mode, d.reasons), (Mode::Powersave, vec!["layar mati"]));
        let d = decide(&mut st, &cfg(), &s(Some(true), None, None, None), &Clock::default(), Mode::Performance);
        assert_eq!(d.mode, Mode::Performance);

        // Pengguna sudah di powersave, aturan balance tidak menaikkan.
        let mut c = cfg();
        c.screen_off.mode = Mode::Balance;
        let d = decide(&mut st, &c, &s(Some(false), None, None, None), &Clock::default(), Mode::Powersave);
        assert_eq!(d.mode, Mode::Powersave);
    }

    #[test]
    fn low_battery_has_hysteresis_and_charging_clears_it() {
        let mut st = AutoState::default();
        let c = cfg();
        let at = |st: &mut AutoState, pct, charging| decide(st, &c, &s(Some(true), Some(pct), Some(charging), None), &Clock::default(), Mode::Balance).mode;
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
        let d = decide(&mut st, &cfg(), &s(Some(true), Some(5), Some(true), None), &Clock::default(), Mode::Fast);
        assert_eq!(d.mode, Mode::Fast);
    }

    #[test]
    fn high_temp_hysteresis_and_combination_picks_lowest() {
        let mut st = AutoState::default();
        let c = cfg();
        let at = |st: &mut AutoState, t, screen| decide(st, &c, &s(Some(screen), Some(80), Some(false), Some(t)), &Clock::default(), Mode::Fast);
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
        let mut st = AutoState { low_battery: true, hot: false, ..AutoState::default() };
        let d = decide(&mut st, &cfg(), &s(None, None, None, None), &Clock::default(), Mode::Balance);
        assert_eq!(d.mode, Mode::Powersave);
    }

    fn at(boot_s: u64, minute: Option<u32>) -> Clock {
        Clock { boot_s, minute_of_day: minute }
    }

    #[test]
    fn screen_off_waits_for_delay_and_resets_when_screen_returns() {
        let mut st = AutoState::default();
        let mut c = cfg();
        c.screen_off_delay_s = 120;
        let off = s(Some(false), None, None, None);
        let d = decide(&mut st, &c, &off, &at(1000, None), Mode::Balance);
        assert_eq!((d.mode, d.reasons.len()), (Mode::Balance, 0), "belum lewat jeda");
        assert_eq!(decide(&mut st, &c, &off, &at(1119, None), Mode::Balance).mode, Mode::Balance);
        assert_eq!(decide(&mut st, &c, &off, &at(1120, None), Mode::Balance).mode, Mode::Powersave);
        // Layar nyala lalu mati lagi: hitungan jeda mulai dari awal.
        decide(&mut st, &c, &s(Some(true), None, None, None), &at(1130, None), Mode::Balance);
        assert_eq!(decide(&mut st, &c, &off, &at(1200, None), Mode::Balance).mode, Mode::Balance);
        assert_eq!(decide(&mut st, &c, &off, &at(1320, None), Mode::Balance).mode, Mode::Powersave);
        // Sensor layar tidak terbaca: hitungan tidak direset.
        assert_eq!(decide(&mut st, &c, &s(None, None, None, None), &at(1400, None), Mode::Balance).mode, Mode::Powersave);
    }

    #[test]
    fn charging_raises_but_lowering_rules_still_win() {
        let mut st = AutoState::default();
        let mut c = cfg();
        c.charging = AutoRule { enable: true, threshold: 0, mode: Mode::Performance };
        let plug = |screen, temp| s(Some(screen), Some(50), Some(true), Some(temp));
        let d = decide(&mut st, &c, &plug(true, 30.0), &Clock::default(), Mode::Balance);
        assert_eq!((d.mode, d.reasons), (Mode::Performance, vec!["mengisi daya"]));
        // Pilihan pengguna sudah lebih tinggi: tidak diturunkan oleh aturan charging.
        assert_eq!(decide(&mut st, &c, &plug(true, 30.0), &Clock::default(), Mode::Fast).mode, Mode::Fast);
        // Layar mati dan suhu tinggi tetap menurunkan.
        assert_eq!(decide(&mut st, &c, &plug(false, 30.0), &Clock::default(), Mode::Balance).mode, Mode::Powersave);
        assert_eq!(decide(&mut st, &c, &plug(true, 45.0), &Clock::default(), Mode::Balance).mode, Mode::Balance);
        // Tidak mengisi / tidak diketahui: tidak ada efek.
        assert_eq!(decide(&mut st, &c, &s(Some(true), Some(50), Some(false), None), &Clock::default(), Mode::Balance).mode, Mode::Balance);
        assert_eq!(decide(&mut st, &c, &s(Some(true), None, None, None), &Clock::default(), Mode::Balance).mode, Mode::Balance);
    }

    #[test]
    fn schedule_window_wraps_midnight_and_needs_a_readable_clock() {
        let mut st = AutoState::default();
        let mut c = cfg();
        c.screen_off.enable = false;
        c.schedule = ScheduleRule { enable: true, from_min: 23 * 60, to_min: 6 * 60, mode: Mode::Powersave };
        let on = s(Some(true), None, None, None);
        let mode = |st: &mut AutoState, m| decide(st, &c, &on, &at(0, m), Mode::Balance).mode;
        assert_eq!(mode(&mut st, Some(22 * 60 + 59)), Mode::Balance);
        assert_eq!(mode(&mut st, Some(23 * 60)), Mode::Powersave);
        assert_eq!(mode(&mut st, Some(0)), Mode::Powersave);
        assert_eq!(mode(&mut st, Some(5 * 60 + 59)), Mode::Powersave);
        assert_eq!(mode(&mut st, Some(6 * 60)), Mode::Balance);
        assert_eq!(mode(&mut st, None), Mode::Balance, "jam tidak terbaca = aturan tidak berlaku");
        // Jendela siang biasa (from < to).
        c.schedule.from_min = 13 * 60;
        c.schedule.to_min = 15 * 60;
        let d = decide(&mut st, &c, &on, &at(0, Some(14 * 60)), Mode::Balance);
        assert_eq!((d.mode, d.reasons), (Mode::Powersave, vec!["jadwal"]));
        assert_eq!(decide(&mut st, &c, &on, &at(0, Some(15 * 60)), Mode::Balance).mode, Mode::Balance);
    }

    #[test]
    fn clock_now_is_sane() {
        let c = clock_now(true);
        assert!(c.boot_s > 0);
        assert!(c.minute_of_day.is_some_and(|m| m < 24 * 60));
        assert_eq!(clock_now(false).minute_of_day, None, "jam tidak dibaca bila tidak diminta");
    }

    #[test]
    fn utc_offset_parsing_and_local_minute() {
        assert_eq!(parse_utc_offset("+0800\n"), Some(28_800));
        assert_eq!(parse_utc_offset("-0330"), Some(-12_600));
        assert_eq!(parse_utc_offset("+0545"), Some(20_700));
        for bad in ["", "0800", "+800", "+08:00", "+9900", "+0875", "abc"] {
            assert_eq!(parse_utc_offset(bad), None, "{bad}");
        }
        // 2026-12-10 09:56:00 UTC = 17:56 di GMT+8 (WITA)
        let unix = 1_796_896_560;
        assert_eq!(minute_of_day(unix, 0), 9 * 60 + 56);
        assert_eq!(minute_of_day(unix, 8 * 3600), 17 * 60 + 56);
        // melewati tengah malam ke arah mana pun
        assert_eq!(minute_of_day(unix, 15 * 3600), 56);
        assert_eq!(minute_of_day(unix, -10 * 3600), 23 * 60 + 56);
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
