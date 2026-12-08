#!/usr/bin/env python3
"""Bangun modul KernelSU (zip) dari repo ini. Hanya butuh Python 3.8+ dan cargo.

    python3 tools/build.py                      # auto: Termux -> native, NDK -> android, selain itu musl
    python3 tools/build.py --target aarch64-unknown-linux-musl
    python3 tools/build.py --binary target/release/ctsd --no-build   # kemas biner yang sudah ada

Hasil: dist/ctsFor8sGen4-KernelSU-WebUI.zip (module.prop dan webroot/index.html di root zip).
Sumber di module/ tidak diubah; semua modifikasi dilakukan di dist/stage/.
"""
from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import zipfile
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MODULE = ROOT / "module"
BIN_NAME = "ctsFor8sGen4"  # WebUI memeriksa `pidof ctsFor8sGen4`, jadi nama biner harus ini.
PACKAGE_NAME = "ctsFor8sGen4-KernelSU-WebUI.zip"
ANDROID_TRIPLE = "aarch64-linux-android"
MUSL_TRIPLE = "aarch64-unknown-linux-musl"
MIN_API = "27"

MODE_PATH = "Android/ctsFor8sGen4/mode.txt"
CONFIG_PATH = "Android/ctsFor8sGen4/config.json"
EXECUTABLE_SUFFIXES = (".sh",)


def is_termux() -> bool:
    return "com.termux" in os.environ.get("PREFIX", "") or Path("/system/bin/app_process").exists()


def ndk_linker(ndk: Path) -> Path:
    host = {"Windows": "windows-x86_64", "Darwin": "darwin-x86_64"}.get(platform.system(), "linux-x86_64")
    bin_dir = ndk / "toolchains" / "llvm" / "prebuilt" / host / "bin"
    suffix = ".cmd" if platform.system() == "Windows" else ""
    return bin_dir / f"{ANDROID_TRIPLE}{MIN_API}-clang{suffix}"


def plan_build(target: str | None) -> tuple[str | None, dict]:
    """Pilih target dan env. `None` = target bawaan host (Termux)."""
    env: dict = {}
    if target:
        return target, env
    if is_termux():
        return None, env
    ndk = os.environ.get("ANDROID_NDK_HOME") or os.environ.get("ANDROID_NDK")
    if ndk:
        linker = ndk_linker(Path(ndk))
        env["CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"] = str(linker)
        return ANDROID_TRIPLE, env
    return MUSL_TRIPLE, env


def build_binary(target: str | None, env_extra: dict) -> Path:
    cmd = ["cargo", "build", "--release", "--locked"]
    if target:
        cmd += ["--target", target]
    print("$", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=ROOT, check=True, env={**os.environ, **env_extra})
    out = ROOT / "target" / (target or "") / "release" / "ctsd"
    if not out.is_file():
        raise SystemExit(f"biner tidak ditemukan: {out}")
    return out


def set_prop(text: str, key: str, value: str) -> str:
    lines = text.splitlines()
    found = False
    for i, line in enumerate(lines):
        if line.startswith(f"{key}="):
            lines[i] = f"{key}={value}"
            found = True
    if not found:
        raise SystemExit(f"module.prop tanpa kunci {key}")
    return "\n".join(lines) + "\n"


def get_prop(text: str, key: str) -> str:
    for line in text.splitlines():
        if line.startswith(f"{key}="):
            return line.split("=", 1)[1]
    raise SystemExit(f"module.prop tanpa kunci {key}")


def swap_webui_paths(index_js: Path) -> None:
    """Sumber webroot menukar path mode.txt dan config.json; build memperbaikinya (sama seperti build_pack.py)."""
    script = index_js.read_text(encoding="utf-8")
    if script.count(MODE_PATH) != 1 or script.count(CONFIG_PATH) != 1:
        raise SystemExit("tata letak path WebUI berubah; pertukaran otomatis ditolak demi keamanan")
    marker = "Android/ctsFor8sGen4/__path_swap__"
    script = script.replace(MODE_PATH, marker).replace(CONFIG_PATH, MODE_PATH).replace(marker, CONFIG_PATH)
    index_js.write_text(script, encoding="utf-8")


PANEL_TAG = '<script src="ctsd-panel.js"></script>'


def inject_panel(index_html: Path) -> None:
    """Sisipkan panel tambahan (Auto-mode, status, log) ke index.html di folder stage; sumber tidak diubah."""
    html = index_html.read_text(encoding="utf-8")
    if html.count("</body>") != 1:
        raise SystemExit("index.html tanpa tepat satu </body>; penyisipan panel ditolak demi keamanan")
    index_html.write_text(html.replace("</body>", PANEL_TAG + "</body>"), encoding="utf-8")


def validate_stage(stage: Path) -> None:
    prop = (stage / "module.prop").read_bytes()
    if b"\r" in prop:
        raise SystemExit("module.prop harus LF, bukan CRLF")
    text = prop.decode("utf-8")
    if not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9._-]+", get_prop(text, "id")):
        raise SystemExit("id modul tidak valid")
    if not get_prop(text, "versionCode").isdigit():
        raise SystemExit("versionCode harus bilangan bulat")
    for rel in ("webroot/index.html", "webroot/ctsd-panel.js", "config.json", "service.sh", "customize.sh", f"system/bin/{BIN_NAME}"):
        if not (stage / rel).is_file():
            raise SystemExit(f"berkas wajib tidak ada: {rel}")
    for sh in stage.rglob("*.sh"):
        if b"\r" in sh.read_bytes():
            raise SystemExit(f"{sh.relative_to(stage)} memakai CRLF")


def check_config_with_binary(binary: Path, config: Path) -> None:
    """Jalankan `check` bila biner bisa dieksekusi di mesin ini (build native/uji); lewati bila tidak."""
    try:
        result = subprocess.run(
            [str(binary), "check", "--config", str(config), "--mode", "balance"],
            capture_output=True, text=True, timeout=30,
        )
    except (OSError, subprocess.TimeoutExpired):
        print("lewati `check` config: biner tidak bisa dijalankan di mesin ini")
        return
    if result.returncode != 0:
        raise SystemExit(f"config bawaan gagal validasi:\n{result.stdout}{result.stderr}")
    print(result.stdout.strip().splitlines()[-1])


def package(stage: Path, out: Path) -> None:
    tmp = out.with_suffix(".zip.tmp")
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for src in sorted(p for p in stage.rglob("*") if p.is_file()):
            rel = src.relative_to(stage).as_posix()
            info = zipfile.ZipInfo(rel, date_time=(2026, 1, 1, 0, 0, 0))
            executable = rel.endswith(EXECUTABLE_SUFFIXES) or rel == f"system/bin/{BIN_NAME}"
            info.external_attr = (0o755 if executable else 0o644) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, src.read_bytes(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    tmp.replace(out)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--target", help="triple Rust, mis. aarch64-unknown-linux-musl")
    ap.add_argument("--binary", type=Path, help="pakai biner ini (dengan --no-build) atau timpa hasil build")
    ap.add_argument("--no-build", action="store_true", help="jangan panggil cargo; --binary wajib")
    ap.add_argument("--out", type=Path, default=ROOT / "dist", help="direktori keluaran (default dist/)")
    ap.add_argument("--version-code", help="timpa versionCode (default tanggal hari ini, YYYYMMDD)")
    args = ap.parse_args()

    if args.no_build:
        if not args.binary:
            raise SystemExit("--no-build butuh --binary")
        binary = args.binary.resolve()
    else:
        target, env = plan_build(args.target)
        print(f"target: {target or 'bawaan host (Termux)'}")
        binary = build_binary(target, env)
    if not binary.is_file():
        raise SystemExit(f"biner tidak ada: {binary}")

    stage = args.out / "stage"
    if stage.exists():
        shutil.rmtree(stage)
    shutil.copytree(MODULE, stage)
    (stage / "system" / "bin").mkdir(parents=True, exist_ok=True)
    shutil.copy2(binary, stage / "system" / "bin" / BIN_NAME)

    version_code = args.version_code or datetime.now().strftime("%Y%m%d")
    prop_path = stage / "module.prop"
    prop = set_prop(prop_path.read_text(encoding="utf-8"), "versionCode", version_code)
    prop_path.write_text(prop, encoding="utf-8", newline="\n")

    powercfg_path = stage / "vtools" / "powercfg.json"
    powercfg = json.loads(powercfg_path.read_text(encoding="utf-8"))
    powercfg["version"] = get_prop(prop, "version")
    powercfg["versionCode"] = int(version_code)
    powercfg_path.write_text(json.dumps(powercfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    swap_webui_paths(stage / "webroot" / "index.js")
    inject_panel(stage / "webroot" / "index.html")
    validate_stage(stage)
    check_config_with_binary(binary, stage / "config.json")

    out = args.out / PACKAGE_NAME
    package(stage, out)
    print(f"Paket: {out} ({out.stat().st_size // 1024} KiB)")


if __name__ == "__main__":
    sys.exit(main())
