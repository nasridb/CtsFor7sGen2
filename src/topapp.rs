//! Deteksi aplikasi di depan tanpa `dumpsys`: proses di cgroup cpuset `top-app`
//! (`cgroup.procs`) dipetakan ke nama paket lewat `/proc/<pid>/cmdline`.
//!
//! Nama proses Android berbentuk `paket` atau `paket:layanan`; hanya bagian sebelum `:` dipakai.
//! `top-app` juga bisa memuat proses sistem (launcher, SystemUI), jadi hasilnya daftar paket
//! dan pemanggil memilih yang cocok dengan profil.

use crate::sysfs::Sys;

pub const TOP_APP_PROCS: &str = "/dev/cpuset/top-app/cgroup.procs";

/// `"com.foo.bar:svc\0--arg"` -> `"com.foo.bar"`.
pub fn package_from_cmdline(raw: &str) -> Option<String> {
    let first = raw.split('\0').next()?.trim();
    let name = first.split(':').next()?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some(name.to_owned())
}

/// Paket unik (urutan pid) dari proses top-app. Kosong bila cgroup tidak terbaca.
pub fn foreground_packages(sys: &Sys) -> Vec<String> {
    let Some(list) = sys.read(TOP_APP_PROCS) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for pid in list.split_whitespace().filter_map(|t| t.parse::<u32>().ok()) {
        if let Some(pkg) = sys.read(&format!("/proc/{pid}/cmdline")).as_deref().and_then(package_from_cmdline) {
            if !out.contains(&pkg) {
                out.push(pkg);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmdline_parsing() {
        assert_eq!(package_from_cmdline("com.foo.bar\0"), Some("com.foo.bar".into()));
        assert_eq!(package_from_cmdline("com.foo.bar:remote\0"), Some("com.foo.bar".into()));
        assert_eq!(package_from_cmdline("/system/bin/surfaceflinger\0"), None);
        assert_eq!(package_from_cmdline(""), None);
        assert_eq!(package_from_cmdline("\0\0"), None);
    }

    #[test]
    fn reads_packages_in_pid_order_and_dedups() {
        let root = std::env::temp_dir().join(format!("ctsd-topapp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |rel: &str, v: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, v).unwrap();
        };
        put("dev/cpuset/top-app/cgroup.procs", "100\n200\n201\n300\n999\n");
        put("proc/100/cmdline", "com.android.systemui\0");
        put("proc/200/cmdline", "com.game.x\0");
        put("proc/201/cmdline", "com.game.x:push\0");
        put("proc/300/cmdline", "/vendor/bin/hal\0");
        let got = foreground_packages(&Sys::with_root(&root));
        assert_eq!(got, vec!["com.android.systemui", "com.game.x"]);
        assert!(foreground_packages(&Sys::with_root(root.join("none"))).is_empty());
    }
}
