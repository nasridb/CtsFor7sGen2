#!/usr/bin/env python3
"""Turunkan config garnet (Snapdragon 7s Gen 2) dari profil SM8735 asli.

    python3 tools/make_garnet_config.py            # tulis module/config.json dari profiles/sm8735.json

PENTING: ini hasil TURUNAN, bukan hasil ukur. Cara turunnya:
  - Policy: c0 = policy0 (CPU 0-3), c1 = policy4 (CPU 4-7), c2/c3 tidak dipakai (-1).
  - Frekuensi tiap mode = rasio terhadap frekuensi maksimum mode `fast` di SM8735 untuk cluster
    padanannya (c0 = little, c1 = cluster besar), diterapkan pada daftar frekuensi garnet
    (dari output ADB) dan dibulatkan ke frekuensi terdekat. Mode `fast` = frekuensi penuh.
  - Tunable walt yang memuat angka frekuensi milik SM8735 (`target_loads`, `*_freq` bernilai
    bukan 0) dibuang supaya kernel memakai bawaannya; sisanya (rate limit, hispeed_load, ...) dipertahankan.
  - cpuset `restricted` = 0-3 (hanya cluster little); sisanya tidak diubah.
  - `CoreOnline` dan lima knob CFS (`sched_latency_ns` dkk) dibuang: tidak bekerja di garnet.
Hasil ukur sebenarnya dikerjakan di M12.
"""
import json
import sys
from collections import OrderedDict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "profiles" / "sm8735.json"
DST = ROOT / "module" / "config.json"

# Dari output ADB garnet (scaling_available_frequencies, kHz).
GARNET = {
    "c0": [691200, 806400, 940800, 1113600, 1324800, 1497600, 1651200, 1804800, 1958400],  # policy0
    "c1": [691200, 960000, 1190400, 1344000, 1497600, 1651200, 1900800, 2054400, 2112000, 2208000, 2304000, 2400000],  # policy4
}
# Peta cluster SM8735 yang menjadi padanan: c0 little -> policy0, c1 -> policy4.
SLOTS = ("c0", "c1")
MODES = ("powersave", "balance", "performance", "fast")


def nearest(avail, target):
    best = None
    for f in avail:  # seri: yang lebih dulu menang (sama dengan nearest_freq di Rust)
        d = abs(f - target)
        if best is None or d < best[0]:
            best = (d, f)
    return best[1]


def derive_freq(src_value, src_fast_max, avail):
    """`0` tetap `0` (= terendah di daemon)."""
    v = int(src_value)
    if v == 0:
        return "0"
    return str(nearest(avail, round(v / src_fast_max * avail[-1])))


def filter_tunables(block, dropped):
    """Buang pasangan tunable yang memuat frekuensi SM8735. Mendukung format Path/value dan ringkas."""
    if any(k.startswith("Path") for k in block):
        out = OrderedDict()
        for k, v in block.items():
            if not k.startswith("Path"):
                continue
            idx = k[len("Path"):]
            name, value = v, block.get(f"value{idx}", "")
            if name and drop_tunable(name, value):
                dropped.append(name)
                name, value = "", ""
            out[k], out[f"value{idx}"] = name, value
        return out
    return OrderedDict((k, v) for k, v in block.items() if not (drop_tunable(k, v) and not dropped.append(k)))


def drop_tunable(name, value):
    return name == "target_loads" or (name.endswith("_freq") and str(value) not in ("0", ""))


# Dihapus dari config bawaan: tidak bekerja di garnet (kernel 6.6 / EEVDF, tanpa debugfs sched).
# CoreOnline: hotplug inti tidak berlaku. Knob CFS: node /proc/sys/kernel/sched_* ini tidak ada.
DEAD_SCHEDULER_KEYS = (
    "sched_latency_ns",
    "sched_migration_cost_ns",
    "sched_min_granularity_ns",
    "sched_wakeup_granularity_ns",
    "sched_nr_migrate",
)


def main():
    cfg = json.loads(SRC.read_text(encoding="utf-8"), object_pairs_hook=OrderedDict)
    fast_max = {s: int(cfg["Switch"]["fast"]["MaxFreq"][s]) for s in SLOTS}

    cfg["meta"]["name"] = "CTS调度 garnet (turunan SM8735)"
    cfg["Policy"] = OrderedDict([("c0", 0), ("c1", 4), ("c2", -1), ("c3", -1)])

    dropped = []
    for mode in MODES:
        sw = cfg["Switch"][mode]
        for key in ("MinFreq", "MaxFreq"):
            for s in SLOTS:
                sw[key][s] = derive_freq(sw[key][s], fast_max[s], GARNET[s])
        for s in ("c2", "c3"):  # slot tak terpakai: samakan dengan c1 agar tetap valid
            sw["MinFreq"][s], sw["MaxFreq"][s] = sw["MinFreq"]["c1"], sw["MaxFreq"]["c1"]
        for s in SLOTS:
            if s in sw.get("SchedParam", {}):
                sw["SchedParam"][s] = filter_tunables(sw["SchedParam"][s], dropped)
        for s in ("c2", "c3"):
            sw.get("SchedParam", {}).pop(s, None)

    lb = cfg["Function"]["LaunchBoost"]
    for s in SLOTS:
        lb["BoostFreq"][s] = derive_freq(lb["BoostFreq"][s], fast_max[s], GARNET[s])
    for s in ("c2", "c3"):
        lb["BoostFreq"][s] = lb["BoostFreq"]["c1"]

    cfg["Function"]["Cpuset"]["restricted"] = "0-3"

    for mode in MODES:
        cfg["Switch"][mode].pop("CoreOnline", None)
    for key in DEAD_SCHEDULER_KEYS:
        cfg["Function"]["Scheduler"].pop(key, None)

    # Bawaan garnet: hanya aturan layar-off yang aktif (mode powersave). Baterai rendah dan suhu
    # tinggi tersedia di panel WebUI tetapi mati sampai pengguna menyalakannya.
    auto = cfg["AutoMode"]
    auto["enable"] = True
    auto["ScreenOff"]["enable"] = True
    auto["LowBattery"]["enable"] = False
    auto["HighTemp"]["enable"] = False

    DST.write_text(json.dumps(cfg, ensure_ascii=False, indent=4) + "\n", encoding="utf-8")
    print(f"ditulis {DST.relative_to(ROOT)}; tunable dibuang: {sorted(set(dropped))}")
    for mode in MODES:
        sw = cfg["Switch"][mode]
        print(f"  {mode:11} c0 {sw['MinFreq']['c0']:>7}-{sw['MaxFreq']['c0']:>7}   c1 {sw['MinFreq']['c1']:>7}-{sw['MaxFreq']['c1']:>7}")
    print(f"  boost       c0 {lb['BoostFreq']['c0']:>15}   c1 {lb['BoostFreq']['c1']:>15}")


if __name__ == "__main__":
    sys.exit(main())
