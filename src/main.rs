//! ctsd - CLI. Perintah yang tersedia: `run`, `status`, `set-mode`, `reload`, `stop`, `check`, `probe`, `apply`, `restore`, `version`.
//! Loop daemon menyusul di sesi berikutnya (lihat PROGRESS.md).

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use ctsd::apply::Writer;
use ctsd::config::{self, ConfigError, Loaded, Mode, Severity, StatePaths};
use ctsd::logger::Logger;
use ctsd::daemon::{self, Daemon};
use ctsd::os::InstanceLock;
use ctsd::status;
use ctsd::snapshot::{Snapshot, BOOT_ID_PATH};
use ctsd::sysfs::{Outcome, Sys};
use ctsd::{engine, topology};

const USAGE: &str = "\
ctsd - CTS CPU scheduler daemon (rewrite Rust)

Pemakaian:
  ctsd run [opsi]       Jalankan daemon: terapkan config, pantau config.json/mode.txt dan top-app,
                        auto-mode. SIGTERM/SIGINT = berhenti dan kembalikan nilai asli,
                        SIGHUP = muat ulang. Hanya satu instance (flock).
  ctsd status [--json]  Status daemon (mode, mode efektif, aplikasi depan, boost). Exit 0 bila berjalan, 1 bila tidak.
  ctsd set-mode MODE    Tulis mode.txt (powersave|balance|performance|fast); daemon yang berjalan memuat ulang otomatis.
  ctsd reload           Kirim SIGHUP: muat ulang config dan mode.
  ctsd stop             Kirim SIGTERM: berhenti dan kembalikan nilai asli.
  ctsd check [opsi]     Validasi config.json untuk satu mode.
                        Kode keluar: 0 OK, 1 ada Error, 2 berkas tidak terbaca / JSON rusak.
  ctsd probe [--root DIR]
                        Tampilkan topologi CPU dan node kernel yang ada/hilang.
  ctsd walt [--root DIR]
                        Daftar tunable /proc/sys/walt beserta nilainya (untuk mengisi Function.Walt / Switch.<mode>.Walt).
  ctsd devfreq [--root DIR]
                        Daftar perangkat devfreq (GPU, bus DDR/LLCC) beserta batas frekuensinya.
  ctsd apply [opsi] [--live]
                        Hitung dan tampilkan semua tulisan (tweak statis + mode).
                        Default DRY-RUN (tidak menulis apa pun); --live menulis ke kernel
                        dan menyimpan snapshot nilai asli.
  ctsd restore [opsi] [--live]
                        Kembalikan nilai asli dari snapshot. Default DRY-RUN.
  ctsd version | help

Opsi check/apply:
  --dir DIR       direktori state (config.json, mode.txt)
  --config FILE   config.json eksplisit
  --mode MODE     powersave | balance | performance | fast
                  (default: isi DIR/mode.txt, bila tidak ada: balance)
  --root DIR      awalan root sysfs (untuk uji); default /
  --snapshot FILE berkas snapshot (default: DIR/snapshot.json)

Opsi khusus run:
  --lock FILE     berkas lock (default /data/local/tmp/ctsd.lock)
  --no-restore    jangan kembalikan nilai asli saat berhenti
  --foreground    log ke stderr, bukan DIR/log.txt
  --dry-run       hitung semua tulisan tetapi jangan menyentuh kernel
";

#[derive(Default)]
struct Opts {
    dir: Option<PathBuf>,
    config: Option<PathBuf>,
    mode: Option<Mode>,
    root: Option<PathBuf>,
    snapshot: Option<PathBuf>,
    lock: Option<PathBuf>,
    no_restore: bool,
    foreground: bool,
    dry_run: bool,
    json: bool,
    live: bool,
}

fn parse_opts(args: Vec<String>) -> Result<Opts, String> {
    let mut opts = Opts::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} butuh nilai"));
        match arg.as_str() {
            "--dir" => opts.dir = Some(PathBuf::from(value("--dir")?)),
            "--config" => opts.config = Some(PathBuf::from(value("--config")?)),
            "--root" => opts.root = Some(PathBuf::from(value("--root")?)),
            "--snapshot" => opts.snapshot = Some(PathBuf::from(value("--snapshot")?)),
            "--mode" => opts.mode = Some(value("--mode")?.parse::<Mode>()?),
            "--live" => opts.live = true,
            "--lock" => opts.lock = Some(PathBuf::from(value("--lock")?)),
            "--no-restore" => opts.no_restore = true,
            "--foreground" => opts.foreground = true,
            "--dry-run" => opts.dry_run = true,
            "--json" => opts.json = true,
            other => return Err(format!("argumen tidak dikenal: {other}")),
        }
    }
    Ok(opts)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let rest: Vec<String> = args.collect();
    match command.as_deref() {
        Some("run") => with_opts(rest, cmd_run),
        Some("status") => with_opts(rest, cmd_status),
        Some("reload") => with_opts(rest, |o| cmd_signal(o, libc::SIGHUP, "reload")),
        Some("stop") => with_opts(rest, |o| cmd_signal(o, libc::SIGTERM, "stop")),
        Some("set-mode") => cmd_set_mode(&rest),
        Some("check") => with_opts(rest, cmd_check),
        Some("apply") => with_opts(rest, cmd_apply),
        Some("probe") => with_opts(rest, cmd_probe),
        Some("walt") => with_opts(rest, |o| cmd_list(o, "/proc/sys/walt tidak ada", ctsd::modeset::list_walt)),
        Some("devfreq") => with_opts(rest, |o| cmd_list(o, "/sys/class/devfreq tidak ada", ctsd::modeset::list_devfreq)),
        Some("restore") => with_opts(rest, cmd_restore),
        Some("version") | Some("--version") | Some("-V") => {
            println!("ctsd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help") | Some("--help") | Some("-h") | None => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("perintah tidak dikenal: {other}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn with_opts(args: Vec<String>, run: fn(Opts) -> ExitCode) -> ExitCode {
    match parse_opts(args) {
        Ok(opts) => run(opts),
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Muat config sesuai opsi. `Err` berisi kode keluar yang sudah dicetak pesannya.
fn load_for(opts: &Opts) -> Result<Loaded, ExitCode> {
    let paths = opts.dir.clone().map(StatePaths::new).unwrap_or_else(StatePaths::android_default);
    let config_path = opts.config.clone().unwrap_or_else(|| paths.config());
    let mode = match opts.mode {
        Some(m) => m,
        None => match config::read_mode(&paths.mode()) {
            Ok(m) => m,
            Err(ConfigError::Io { .. }) => Mode::Balance,
            Err(e) => {
                eprintln!("{e}");
                return Err(ExitCode::from(2));
            }
        },
    };

    match config::load(&config_path, mode, 1, Duration::ZERO) {
        Ok(loaded) => Ok(loaded),
        Err(ConfigError::Check(issues)) => {
            for issue in &issues {
                println!("{issue}");
            }
            let errors = issues.iter().filter(|i| i.severity == Severity::Error).count();
            println!("GAGAL: {errors} error pada mode {mode}");
            Err(ExitCode::from(1))
        }
        Err(e) => {
            eprintln!("{e}");
            Err(ExitCode::from(2))
        }
    }
}

fn cmd_check(opts: Opts) -> ExitCode {
    let loaded = match load_for(&opts) {
        Ok(l) => l,
        Err(code) => return code,
    };
    for issue in &loaded.warnings {
        println!("{issue}");
    }
    println!(
        "OK: {} v{} (mode {}, {} cluster aktif, {} peringatan)",
        loaded.config.meta.name,
        loaded.config.meta.version,
        loaded.mode,
        loaded.config.active_clusters().count(),
        loaded.warnings.len()
    );
    ExitCode::SUCCESS
}

fn make_sys(opts: &Opts) -> Sys {
    match &opts.root {
        Some(root) => Sys::with_root(root.clone()),
        None => Sys::new(),
    }
}

fn cmd_probe(opts: Opts) -> ExitCode {
    let sys = make_sys(&opts);
    let topo = topology::detect(&sys);
    println!("kernel: {} ({:?})", if topo.release.is_empty() { "?" } else { &topo.release }, topo.kernel);
    if topo.policies.is_empty() {
        println!("(tidak ada policy cpufreq terbaca)");
    }
    for line in topo.describe() {
        println!("{line}");
    }
    println!();
    let caps = topology::probe(&sys);
    for (name, present) in &caps.entries {
        println!("[{}] {name}", if *present { "ada" } else { "---" });
    }
    ExitCode::SUCCESS
}

fn cmd_list(opts: Opts, empty: &str, list: fn(&Sys) -> Vec<String>) -> ExitCode {
    let lines = list(&make_sys(&opts));
    if lines.is_empty() {
        println!("({empty} atau kosong)");
        return ExitCode::from(1);
    }
    for line in lines {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

fn snapshot_path(opts: &Opts) -> PathBuf {
    opts.snapshot.clone().unwrap_or_else(|| {
        opts.dir.clone().map(StatePaths::new).unwrap_or_else(StatePaths::android_default).snapshot()
    })
}

fn print_trace(trace: &[ctsd::apply::TraceEntry], live: bool) {
    for entry in trace {
        println!("{:<10} {} <- {}", outcome_label(entry.outcome, live), entry.path, entry.value);
    }
}

fn outcome_label(outcome: Outcome, live: bool) -> &'static str {
    match outcome {
        Outcome::Written => {
            if live {
                "tulis"
            } else {
                "akan tulis"
            }
        }
        Outcome::Unchanged => "sama",
        Outcome::Missing => "tidak ada",
        Outcome::Failed(_) => "GAGAL",
    }
}

fn cmd_apply(opts: Opts) -> ExitCode {
    let loaded = match load_for(&opts) {
        Ok(l) => l,
        Err(code) => return code,
    };
    let cfg = &loaded.config;
    let sys = make_sys(&opts).dry_run(!opts.live);
    let log = Logger::stderr_only();
    // Tabel hasil sudah menampilkan node hilang/sama; log cukup peringatan.
    log.set_level(cfg.meta.loglevel.max(ctsd::logger::Level::Warn));

    let topo = topology::detect(&sys);
    let resolved = topology::resolve_policies(&cfg.policy, &topo);
    for note in &resolved.notes {
        println!("CATATAN {note}");
    }
    let reset = loaded.mode == Mode::Fast && cfg.function.official_mode;
    println!(
        "{} mode {}{}",
        if opts.live { "MENERAPKAN" } else { "DRY-RUN" },
        loaded.mode,
        if reset { " (official reset)" } else { "" }
    );

    let snap_file = snapshot_path(&opts);
    let mut writer = Writer::new(&sys, &log).with_trace();
    if opts.live {
        let boot_id = sys.read(BOOT_ID_PATH).unwrap_or_default();
        writer = writer.with_snapshot(Snapshot::load_or_new(&snap_file, &boot_id, &log));
    }
    engine::apply_static(&mut writer, cfg);
    engine::apply_mode(&mut writer, &topo, cfg, loaded.mode, &resolved.slots);
    let snapshot = writer.take_snapshot();
    let (report, trace) = writer.into_parts();

    print_trace(&trace, opts.live);
    println!(
        "{} node: {} ditulis, {} sama, {} tidak ada, {} gagal",
        report.attempted, report.written, report.unchanged, report.missing, report.failed
    );
    if let Some(mut snap) = snapshot {
        if snap.is_dirty() {
            match snap.save(&snap_file) {
                Ok(()) => println!("snapshot: {} node asli tersimpan di {}", snap.len(), snap_file.display()),
                Err(e) => eprintln!("PERINGATAN snapshot tidak tersimpan ({}): {e}", snap_file.display()),
            }
        }
    }
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_restore(opts: Opts) -> ExitCode {
    let sys = make_sys(&opts).dry_run(!opts.live);
    let log = Logger::stderr_only();
    log.set_level(ctsd::logger::Level::Warn);
    let snap_file = snapshot_path(&opts);

    // Snapshot milik boot lain dibuang (nilai kernel sudah reset saat reboot).
    let boot_id = sys.read(BOOT_ID_PATH).unwrap_or_default();
    let snap = Snapshot::load_or_new(&snap_file, &boot_id, &log);
    if snap.is_empty() {
        println!("tidak ada snapshot untuk boot ini ({}), tidak ada yang dikembalikan", snap_file.display());
        return ExitCode::SUCCESS;
    }

    println!("{} {} node dari {}", if opts.live { "MERESTORE" } else { "DRY-RUN restore" }, snap.len(), snap_file.display());
    let (report, trace) = snap.restore_traced(&sys, &log);
    for (path, value, outcome) in &trace {
        println!("{:<10} {path} <- {value}", outcome_label(*outcome, opts.live));
    }
    println!(
        "{} node: {} dikembalikan, {} sama, {} tidak ada, {} gagal",
        report.attempted, report.written, report.unchanged, report.missing, report.failed
    );
    if opts.live && report.ok() {
        if let Err(e) = Snapshot::discard(&snap_file) {
            eprintln!("PERINGATAN snapshot tidak terhapus: {e}");
        }
    }
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_run(opts: Opts) -> ExitCode {
    if opts.config.is_some() || opts.mode.is_some() {
        eprintln!("run membaca config.json dan mode.txt dari --dir; --config/--mode tidak didukung");
        return ExitCode::from(2);
    }
    let paths = opts.dir.clone().map(StatePaths::new).unwrap_or_else(StatePaths::android_default);
    let mut o = daemon::Options::new(paths);
    o.root = opts.root.clone();
    if let Some(s) = &opts.snapshot {
        o.snapshot_file = s.clone();
    }
    if let Some(l) = &opts.lock {
        o.lock_file = l.clone();
    }
    o.dry_run = opts.dry_run;
    o.restore_on_exit = !opts.no_restore;
    o.foreground = opts.foreground;

    let _lock = match InstanceLock::acquire(&o.lock_file) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let mut d = match Daemon::new(o) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    match d.run() {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("daemon berhenti karena error: {e}");
            ExitCode::from(1)
        }
    }
}

fn state_paths(opts: &Opts) -> StatePaths {
    opts.dir.clone().map(StatePaths::new).unwrap_or_else(StatePaths::android_default)
}

fn lock_path(opts: &Opts) -> PathBuf {
    opts.lock.clone().unwrap_or_else(|| PathBuf::from(daemon::DEFAULT_LOCK_FILE))
}

fn cmd_status(opts: Opts) -> ExitCode {
    let running = InstanceLock::probe(&lock_path(&opts));
    let st = status::read(&state_paths(&opts).status());
    if opts.json {
        let body = serde_json::json!({ "running": running.is_some(), "pid": running, "status": st });
        println!("{}", serde_json::to_string_pretty(&body).unwrap_or_default());
    } else {
        match (&st, running) {
            (Some(s), pid) => println!("{}", status::describe(s, pid)),
            (None, Some(pid)) => println!("berjalan (pid {pid}), status belum tersedia"),
            (None, None) => println!("tidak berjalan"),
        }
    }
    if running.is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn cmd_signal(opts: Opts, signal: i32, what: &str) -> ExitCode {
    match InstanceLock::probe(&lock_path(&opts)) {
        Some(pid) if pid > 0 => {
            // SAFETY: kill hanya mengirim sinyal ke pid yang memegang lock.
            if unsafe { libc::kill(pid as i32, signal) } == 0 {
                println!("{what}: sinyal terkirim ke pid {pid}");
                ExitCode::SUCCESS
            } else {
                eprintln!("{what}: gagal mengirim sinyal ke pid {pid}: {}", std::io::Error::last_os_error());
                ExitCode::from(1)
            }
        }
        Some(_) => {
            eprintln!("{what}: daemon berjalan tetapi pid tidak terbaca dari lock");
            ExitCode::from(1)
        }
        None => {
            eprintln!("{what}: daemon tidak berjalan");
            ExitCode::from(1)
        }
    }
}

fn cmd_set_mode(args: &[String]) -> ExitCode {
    let Some((mode_arg, rest)) = args.split_first() else {
        eprintln!("pemakaian: ctsd set-mode MODE [--dir DIR] [--lock FILE]");
        return ExitCode::from(2);
    };
    let mode: Mode = match mode_arg.parse() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match parse_opts(rest.to_vec()) {
        Ok(opts) => set_mode(&opts, mode),
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn set_mode(opts: &Opts, mode: Mode) -> ExitCode {
    {
        let paths = state_paths(opts);
        // Tolak mode yang tidak lengkap di config sebelum menyentuh mode.txt.
        if let Err(e) = config::load(&paths.config(), mode, 1, std::time::Duration::ZERO) {
            eprintln!("mode {mode} ditolak: {e}");
            return ExitCode::from(1);
        }
        let tmp = paths.dir.join("mode.txt.tmp");
        let written = std::fs::write(&tmp, mode.as_str()).and_then(|()| std::fs::rename(&tmp, paths.mode()));
        if let Err(e) = written {
            eprintln!("gagal menulis {}: {e}", paths.mode().display());
            return ExitCode::from(1);
        }
        if InstanceLock::probe(&lock_path(opts)).is_some() {
            println!("mode {mode} ditulis; daemon memuat ulang otomatis");
        } else {
            println!("mode {mode} ditulis; daemon tidak berjalan, berlaku saat start");
        }
        ExitCode::SUCCESS
    }
}
