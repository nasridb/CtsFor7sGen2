#!/usr/bin/env python3
"""Uji paket modul: struktur zip, pertukaran path WebUI, perilaku WebUI (Chromium), dan skrip shell.

    python3 tools/test_module.py            # butuh `cargo build` (dibuat otomatis) dan sh
Uji WebUI dilewati bila node + playwright tidak ada.
"""
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TMP = Path(tempfile.mkdtemp(prefix="ctsd-module-test-"))
ZIP = TMP / "dist" / "ctsFor8sGen4-KernelSU-WebUI.zip"
UNPACK = TMP / "unpacked"


def setUpModule():
    subprocess.run(["cargo", "build", "--locked"], cwd=ROOT, check=True)
    binary = ROOT / "target" / "debug" / "ctsd"
    subprocess.run(
        [sys.executable, str(ROOT / "tools" / "build.py"), "--no-build", "--binary", str(binary),
         "--out", str(TMP / "dist"), "--version-code", "20261231"],
        check=True,
    )
    with zipfile.ZipFile(ZIP) as z:
        z.extractall(UNPACK)


def tearDownModule():
    shutil.rmtree(TMP, ignore_errors=True)


class PackageTests(unittest.TestCase):
    def test_zip_layout_and_permissions(self):
        with zipfile.ZipFile(ZIP) as z:
            names = set(z.namelist())
            for required in ("module.prop", "webroot/index.html", "webroot/index.js", "webroot/index.css",
                             "config.json", "service.sh", "customize.sh", "uninstall.sh", "action.sh",
                             "system/bin/ctsFor8sGen4", "vtools/powercfg.sh", "vtools/powercfg.json"):
                self.assertIn(required, names)
            self.assertFalse(any(n.startswith("module/") or n.startswith("dist/") for n in names), "tidak ada folder pembungkus")
            modes = {i.filename: (i.external_attr >> 16) & 0o777 for i in z.infolist()}
        self.assertEqual(modes["system/bin/ctsFor8sGen4"], 0o755)
        self.assertEqual(modes["service.sh"], 0o755)
        self.assertEqual(modes["config.json"], 0o644)
        self.assertEqual(modes["webroot/index.html"], 0o644)

    def test_module_prop_and_versions(self):
        prop = (UNPACK / "module.prop").read_text(encoding="utf-8")
        self.assertNotIn("\r", prop)
        kv = dict(line.split("=", 1) for line in prop.splitlines() if "=" in line)
        self.assertEqual(kv["id"], "ctsFor8sGen4")
        self.assertEqual(kv["versionCode"], "20261231")
        powercfg = json.loads((UNPACK / "vtools" / "powercfg.json").read_text(encoding="utf-8"))
        self.assertEqual(powercfg["versionCode"], 20261231)
        self.assertEqual(powercfg["version"], kv["version"])
        # sumber tidak berubah
        src = (ROOT / "module" / "module.prop").read_text(encoding="utf-8")
        self.assertIn("versionCode=20260101", src)

    def test_webui_paths_swapped_only_in_package(self):
        src = (ROOT / "module" / "webroot" / "index.js").read_text(encoding="utf-8")
        out = (UNPACK / "webroot" / "index.js").read_text(encoding="utf-8")
        m, c = "Android/ctsFor8sGen4/mode.txt", "Android/ctsFor8sGen4/config.json"
        self.assertLess(src.index(m), src.index(c))
        self.assertLess(out.index(c), out.index(m))
        self.assertEqual(len(src), len(out))

    def test_default_config_passes_check_and_has_new_sections(self):
        cfg = UNPACK / "config.json"
        r = subprocess.run([str(ROOT / "target/debug/ctsd"), "check", "--config", str(cfg), "--mode", "balance"],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        data = json.loads(cfg.read_text(encoding="utf-8"))
        self.assertTrue(data["AutoMode"]["enable"], "garnet: Auto-mode aktif supaya layar-off bekerja tanpa edit manual")
        self.assertTrue(data["AutoMode"]["ScreenOff"]["enable"])
        self.assertEqual(data["AutoMode"]["ScreenOff"]["mode"], "powersave")
        self.assertFalse(data["AutoMode"]["LowBattery"]["enable"])
        self.assertFalse(data["AutoMode"]["HighTemp"]["enable"])
        self.assertFalse(data["AppProfiles"]["enable"])
        # Fitur yang dihapus tidak boleh ada lagi di config bawaan
        for mode, sw in data["Switch"].items():
            self.assertNotIn("CoreOnline", sw, mode)
        for dead in ("sched_latency_ns", "sched_migration_cost_ns", "sched_min_granularity_ns",
                     "sched_wakeup_granularity_ns", "sched_nr_migrate"):
            self.assertNotIn(dead, data["Function"]["Scheduler"], dead)

    def test_default_config_is_garnet_profile_within_available_frequencies(self):
        cfg = json.loads((UNPACK / "config.json").read_text(encoding="utf-8"))
        self.assertEqual([cfg["Policy"][k] for k in ("c0", "c1", "c2", "c3")], [0, 4, -1, -1])
        little = [691200, 806400, 940800, 1113600, 1324800, 1497600, 1651200, 1804800, 1958400]
        big = [691200, 960000, 1190400, 1344000, 1497600, 1651200, 1900800, 2054400, 2112000, 2208000, 2304000, 2400000]
        for mode, sw in cfg["Switch"].items():
            for slot, avail in (("c0", little), ("c1", big)):
                for key in ("MinFreq", "MaxFreq"):
                    self.assertIn(int(sw[key][slot]), avail, f"{mode}.{key}.{slot}")
        bal = cfg["Switch"]["balance"]["MaxFreq"]
        self.assertLess(int(bal["c0"]), little[-1], "balance tidak boleh sama dengan frekuensi penuh")
        self.assertLess(int(bal["c1"]), big[-1])
        self.assertEqual(int(cfg["Switch"]["fast"]["MaxFreq"]["c1"]), big[-1])
        # tunable walt yang memuat frekuensi SM8735 tidak dibawa
        text = (UNPACK / "config.json").read_text(encoding="utf-8")
        self.assertNotIn("target_loads\"", text.replace('"Path11": ""', ""))
        self.assertNotIn("811360", text)

    def test_generated_config_is_in_sync_with_generator(self):
        before = (ROOT / "module" / "config.json").read_bytes()
        try:
            subprocess.run([sys.executable, str(ROOT / "tools" / "make_garnet_config.py")], check=True, capture_output=True)
            after = (ROOT / "module" / "config.json").read_bytes()
        finally:
            (ROOT / "module" / "config.json").write_bytes(before)
        self.assertEqual(before, after, "jalankan tools/make_garnet_config.py lalu commit module/config.json")

    def test_build_refuses_changed_webui_layout(self):
        bad = TMP / "bad.js"
        bad.write_text("nothing here", encoding="utf-8")
        sys.path.insert(0, str(ROOT / "tools"))
        import build
        with self.assertRaises(SystemExit):
            build.swap_webui_paths(bad)


@unittest.skipUnless(shutil.which("node"), "node tidak ada")
class WebUITests(unittest.TestCase):
    def test_panel_is_injected_only_in_package_and_works(self):
        src_html = (ROOT / "module" / "webroot" / "index.html").read_text(encoding="utf-8")
        out_html = (UNPACK / "webroot" / "index.html").read_text(encoding="utf-8")
        self.assertNotIn("ctsd-panel.js", src_html, "sumber index.html tidak boleh berubah")
        self.assertEqual(out_html.count('<script src="ctsd-panel.js"></script></body>'), 1)
        self.assertTrue((UNPACK / "webroot" / "ctsd-panel.js").is_file())
        r = subprocess.run(
            ["node", str(ROOT / "tools" / "panel_probe.js"), str(UNPACK / "webroot"), str(UNPACK / "config.json")],
            capture_output=True, text=True, timeout=120,
        )
        if r.returncode != 0 and "Cannot find module 'playwright'" in r.stderr:
            self.skipTest("playwright tidak ada")
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout.strip().splitlines()[-1])
        self.assertEqual(got["errors"], [])
        # Status: daemon, mode efektif beserta alasan, sumber layar
        self.assertIn("berjalan (pid 1234)", got["status"])
        self.assertIn("powersave (layar mati)", got["status"])
        self.assertNotIn("Inti CPU", got["status"], "switch inti sudah dihapus")
        # WebUI bawaan: kartu Core Online dan lima kolom knob CFS disembunyikan; util_clamp tetap tampil
        for hidden in ("core-settings", "scheduler-latency_ns", "scheduler-migration_cost_ns", "scheduler-min_granularity_ns",
                       "scheduler-wakeup_granularity_ns", "scheduler-nr_migrate"):
            self.assertFalse(got["legacy"][hidden], hidden)
        for shown in ("scheduler-util_clamp_min", "scheduler-util_clamp_max"):
            self.assertTrue(got["legacy"][shown], shown)
        self.assertIn("sched_pelt_multiplier", got["auto"])
        self.assertIn("sched_util_clamp_min_rt_default", got["auto"])
        self.assertIn("bl_power=4", got["status"])
        # Auto-mode: form memuat nilai config bawaan
        self.assertEqual(got["checkboxCount"], 7)
        self.assertEqual(got["visibleBlocks"], ["fast"], "hanya blok mode terpilih yang tampil")
        # Simpan: config valid menurut daemon, section lain utuh, isian terbawa
        saved = json.loads(got["saved"])
        so = saved["AutoMode"]["ScreenOff"]
        self.assertTrue(so["enable"])
        self.assertEqual(so["delay_s"], 120)
        self.assertEqual(saved["AutoMode"]["LowBattery"], {"enable": True, "threshold": 30, "mode": "balance"})
        self.assertEqual(saved["AutoMode"]["Charging"], {"enable": True, "mode": "performance"})
        self.assertEqual(saved["AutoMode"]["Schedule"], {"enable": True, "from": "22:30", "to": "05:45", "mode": "powersave"})
        self.assertEqual(saved["AppProfiles"], {"enable": True, "apps": {"com.contoh.game": "fast", "com.contoh.baca": "powersave"}})
        orig = json.loads((UNPACK / "config.json").read_text(encoding="utf-8"))
        for key in ("Policy", "meta"):
            self.assertEqual(saved[key], orig[key], key)
        self.assertIn("per mode", got["auto"].lower())
        # Per mode: hanya isian dari panel yang masuk; sisa Switch utuh
        ps = saved["Switch"]["powersave"]
        self.assertEqual(ps.pop("Scheduler"), {"sched_pelt_multiplier": "4", "sched_energy_aware": True})
        self.assertEqual(ps.pop("Cpuset"), {"background": "0-1"})
        self.assertEqual(ps.pop("Uclamp"), {"top_app_max": "600"})
        self.assertEqual(ps.pop("Walt"), {"sched_init_task_load": "30", "input_boost/input_boost_ms": "100"})
        self.assertEqual(ps.pop("IrqAffinity"), "0-3")
        fast = saved["Switch"]["fast"]
        self.assertEqual(fast.pop("Scheduler"), {"sched_util_clamp_min_rt_default": "512"})
        self.assertEqual(fast.pop("Devfreq"), {"ddr/min_freq": "500000000"})
        for m in ("balance", "performance"):
            for k in ("Scheduler", "Cpuset", "Uclamp", "Walt", "Devfreq", "IrqAffinity"):
                self.assertNotIn(k, saved["Switch"].get(m, {}), (m, k))
        self.assertEqual(saved["Switch"], orig["Switch"])
        # Global: scheduler + Walt/Devfreq/IRQ dari panel, sisanya utuh
        sched = dict(saved["Function"]["Scheduler"])
        self.assertEqual(sched.pop("sched_pelt_multiplier"), "2")
        self.assertEqual(sched.pop("sched_util_clamp_min_rt_default"), "0")
        self.assertEqual(sched, orig["Function"]["Scheduler"])
        fn = dict(saved["Function"])
        self.assertEqual(fn.pop("Walt"), {"sched_init_task_load": "15"})
        self.assertEqual(fn.pop("Devfreq"), {"ddr/max_freq": "800000000"})
        self.assertEqual(fn.pop("IrqAffinity"), "0-3")
        self.assertEqual({k: v for k, v in fn.items() if k != "Scheduler"},
                         {k: v for k, v in orig["Function"].items() if k != "Scheduler"})
        chk = TMP / "panel-saved.json"
        chk.write_text(got["saved"], encoding="utf-8")
        res = subprocess.run([str(ROOT / "target/debug/ctsd"), "check", "--config", str(chk), "--mode", "balance"],
                             capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        # perintah simpan memvalidasi dengan daemon sebelum mv
        save_cmd = [c for c in got["commands"] if "CTSD_EOF_7f3a" in c][0]
        self.assertLess(save_cmd.index("ctsFor8sGen4 check --config"), save_cmd.index("mv -f"))
        self.assertIn("Tersimpan", got["msgAfterSave"])
        # Log: panel terbuka lagi di sesi yang sama dan menampilkan baris layar
        self.assertEqual(got["reopened"], "open")
        self.assertIn("layar: nyala -> mati", got["log"])

    def test_packaged_webui_talks_to_the_rust_daemon_files(self):
        r = subprocess.run(
            ["node", str(ROOT / "tools" / "webui_probe.js"), str(UNPACK / "webroot"), str(UNPACK / "config.json")],
            capture_output=True, text=True, timeout=120,
        )
        if r.returncode != 0 and "Cannot find module 'playwright'" in r.stderr:
            self.skipTest("playwright tidak ada")
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout.strip().splitlines()[-1])
        cmds = got["commands"]
        self.assertEqual(got["errors"], [])
        self.assertEqual(cmds[0], "pidof ctsFor8sGen4", "status berjalan = proses bernama ctsFor8sGen4")
        base = "/storage/emulated/0/Android/ctsFor8sGen4"
        self.assertIn(f'cat "{base}/config.json" 2>/dev/null', cmds)
        self.assertIn(f'cat "{base}/mode.txt" 2>/dev/null', cmds)
        self.assertIn(f'printf "%s" "fast" > "{base}/mode.txt"', cmds)
        saves = [c for c in cmds if c.endswith(f'> "{base}/config.json"')]
        self.assertEqual(len(saves), 1, cmds)
        self.assertTrue(saves[0].startswith('printf "%s" "{'))
        body = saves[0][len('printf "%s" "'):saves[0].rindex('" > ')].replace('\\"', '"')
        saved = json.loads(body)
        self.assertIn("AutoMode", saved, "section baru tidak boleh hilang saat Save dari WebUI")
        self.assertIn("AppProfiles", saved)
        # config hasil simpan WebUI harus tetap lolos validasi daemon
        p = TMP / "saved_by_ui.json"
        p.write_text(json.dumps(saved), encoding="utf-8")
        chk = subprocess.run([str(ROOT / "target/debug/ctsd"), "check", "--config", str(p), "--mode", "balance"],
                             capture_output=True, text=True)
        self.assertEqual(chk.returncode, 0, chk.stdout)


STUB_BIN = """#!/bin/sh
# Stub biner: catat argumen; perilaku diatur lewat berkas di $CTS_STUB_DIR.
d="$CTS_STUB_DIR"
echo "$*" >> "$d/calls"
if [ "$1" = "status" ]; then
    [ -f "$d/running" ] && exit 0
    exit 1
fi
if [ "$1" = "run" ]; then
    n=$(wc -l < "$d/runs" 2>/dev/null || echo 0)
    echo run >> "$d/runs"
    code=$(sed -n "$((n + 1))p" "$d/exit_codes" 2>/dev/null)
    exit "${code:-0}"
fi
exit 0
"""


class ShellScriptTests(unittest.TestCase):
    def setUp(self):
        self.d = Path(tempfile.mkdtemp(dir=TMP))
        self.proj = self.d / "proj"
        self.mod = self.d / "mod"
        shutil.copytree(UNPACK, self.mod)
        self.stub = self.d / "stub"
        self.stub.mkdir()
        self.bin = self.d / "ctsFor8sGen4"
        self.bin.write_text(STUB_BIN)
        self.bin.chmod(0o755)
        self.env = {**os.environ, "CTS_PROJECT_DIR": str(self.proj), "CTS_BIN": str(self.bin),
                    "CTS_STUB_DIR": str(self.stub), "CTS_SKIP_WAIT": "1", "CTS_RESTART_DELAY": "0",
                    "CTS_DATA_DIR": str(self.d / "data")}
        (self.d / "data").mkdir()

    def run_service(self):
        return subprocess.run(["sh", str(self.mod / "service.sh")], env=self.env, capture_output=True, text=True, timeout=30)

    def calls(self):
        f = self.stub / "calls"
        return f.read_text().splitlines() if f.exists() else []

    def runs(self):
        f = self.stub / "runs"
        return len(f.read_text().splitlines()) if f.exists() else 0

    def wait_runs(self, n, timeout=10):
        end = time.time() + timeout
        while time.time() < end:
            if self.runs() >= n:
                return
            time.sleep(0.05)
        self.fail(f"daemon hanya dijalankan {self.runs()}x, diharapkan {n}x; calls={self.calls()}")

    def test_first_boot_creates_state_and_starts_daemon(self):
        self.assertEqual(self.run_service().returncode, 0)
        self.wait_runs(1)
        self.assertEqual((self.proj / "mode.txt").read_text().strip(), "balance")
        self.assertEqual((self.proj / "config.json").read_bytes(), (self.mod / "config.json").read_bytes())
        self.assertIn(f"run --dir {self.proj}", self.calls())

    def test_update_pending_overwrites_config_once_then_user_edits_persist(self):
        self.proj.mkdir()
        (self.proj / "config.json").write_text("{\"user\": true}")
        (self.mod / ".update_pending").write_text("")
        self.run_service()
        self.assertFalse((self.mod / ".update_pending").exists())
        self.assertEqual((self.proj / "config.json").read_bytes(), (self.mod / "config.json").read_bytes())

        (self.proj / "config.json").write_text("{\"user\": 2}")
        (self.proj / "mode.txt").write_text("fast\n")
        self.run_service()
        self.assertEqual((self.proj / "config.json").read_text(), "{\"user\": 2}")
        self.assertEqual((self.proj / "mode.txt").read_text(), "fast\n")

    def test_does_not_start_second_instance(self):
        (self.stub / "running").write_text("")
        self.assertEqual(self.run_service().returncode, 0)
        time.sleep(0.3)
        self.assertEqual(self.runs(), 0)

    def test_supervisor_restarts_after_crash_but_not_after_clean_exit(self):
        (self.stub / "exit_codes").write_text("134\n134\n0\n")
        self.run_service()
        self.wait_runs(3)
        time.sleep(0.3)
        self.assertEqual(self.runs(), 3, "keluar bersih (0) menghentikan supervisor")

    def test_supervisor_gives_up_on_repeated_quick_failures(self):
        (self.stub / "exit_codes").write_text("1\n" * 20)
        self.run_service()
        self.wait_runs(5)
        time.sleep(0.5)
        self.assertEqual(self.runs(), 5, "berhenti setelah 5 kegagalan cepat berturut-turut")

    def test_customize_rejects_non_arm64_and_sets_marker(self):
        script = f"""
ui_print() {{ echo "$@"; }}
abort() {{ echo "ABORT: $@"; exit 9; }}
set_perm() {{ :; }}
set_perm_recursive() {{ :; }}
. "{self.mod}/customize.sh"
"""
        bad = subprocess.run(["sh", "-c", script], env={**self.env, "ARCH": "x64", "MODPATH": str(self.mod)},
                             capture_output=True, text=True)
        self.assertEqual(bad.returncode, 9)
        self.assertIn("arm64", bad.stdout)
        self.assertFalse((self.mod / ".update_pending").exists())

        ok = subprocess.run(["sh", "-c", script], env={**self.env, "ARCH": "arm64", "MODPATH": str(self.mod)},
                            capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
        self.assertTrue((self.mod / ".update_pending").exists())
        self.assertTrue((self.d / "data" / "powercfg.sh").exists())
        self.assertTrue(os.access(self.d / "data" / "powercfg.sh", os.X_OK))

    def test_uninstall_stops_daemon_and_cleans_vtools(self):
        for n in ("powercfg.sh", "powercfg.json"):
            (self.d / "data" / n).write_text("x")
        r = subprocess.run(["sh", str(self.mod / "uninstall.sh")], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertIn("stop", self.calls())
        self.assertFalse((self.d / "data" / "powercfg.sh").exists())

    def test_action_shows_status_and_log_tail(self):
        self.proj.mkdir()
        (self.proj / "log.txt").write_text("\n".join(f"line{i}" for i in range(30)) + "\n")
        r = subprocess.run(["sh", str(self.mod / "action.sh")], env=self.env, capture_output=True, text=True)
        self.assertIn("Daemon tidak berjalan", r.stdout)
        self.assertIn("line29", r.stdout)
        self.assertNotIn("line5\n", r.stdout)

    def test_powercfg_writes_only_valid_modes(self):
        src = (self.mod / "vtools" / "powercfg.sh").read_text()
        self.assertIn("powersave|balance|performance|fast", src)
        self.assertIn("/sdcard/Android/ctsFor8sGen4/mode.txt", src)


if __name__ == "__main__":
    unittest.main(verbosity=2)
