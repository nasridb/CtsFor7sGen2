from datetime import datetime
from pathlib import Path
import json
import shutil
import subprocess
import zipfile


ROOT = Path(__file__).resolve().parent
NDK = Path("D:/Env/android-ndk")
CLANG = NDK / "toolchains/llvm/prebuilt/windows-x86_64/bin/clang++.exe"
SYSROOT = NDK / "toolchains/llvm/prebuilt/windows-x86_64/sysroot"
OUTPUT = ROOT / "ctsFor8sGen4"
MODULE_PROP = ROOT / "ksu_module/module.prop"
MODULE_DIR = ROOT / "ksu_module"
PACKAGE = ROOT / "ctsFor8sGen4-KernelSU-WebUI.zip"

CPP_FLAGS = [
    "--target=aarch64-linux-android27",
    "-std=c++23",
    "-static-libstdc++",
    "-s",
    "-O3",
    "-flto",
    "-fno-exceptions",
    "-ffast-math",
    "-funroll-loops",
    "-frtti",
    "-fexceptions",
    "-finline-functions",
    "-fomit-frame-pointer",
    "-Wall",
    "-Wextra",
    "-Wshadow",
    "-fPIE",
]


def build() -> None:
    command = [
        str(CLANG),
        f"--sysroot={SYSROOT}",
        *CPP_FLAGS,
        f"-I{ROOT / 'include'}",
        str(ROOT / "src/main.cpp"),
        "-o",
        str(OUTPUT),
    ]
    subprocess.run(command, cwd=ROOT, check=True)


def update_version_code() -> None:
    version_code = datetime.now().strftime("%Y%m%d")
    lines = MODULE_PROP.read_text(encoding="utf-8").splitlines()
    updated = [
        f"versionCode={version_code}" if line.startswith("versionCode=") else line
        for line in lines
    ]
    MODULE_PROP.write_text("\n".join(updated) + "\n", encoding="utf-8")

    powercfg_path = MODULE_DIR / "vtools/powercfg.json"
    powercfg = json.loads(powercfg_path.read_text(encoding="utf-8"))
    powercfg["versionCode"] = int(version_code)
    powercfg_path.write_text(
        json.dumps(powercfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def prepare_module() -> None:
    shutil.copy2(OUTPUT, MODULE_DIR / "ctsFor8sGen4")
    shutil.copy2(OUTPUT, MODULE_DIR / "system/bin/ctsFor8sGen4")
    shutil.copy2(ROOT / "Json/config.json", MODULE_DIR / "config.json")
    shutil.copytree(ROOT / "webroot", MODULE_DIR / "webroot", dirs_exist_ok=True)
    fix_webui_paths(MODULE_DIR / "webroot/index.js")


def fix_webui_paths(index_path: Path) -> None:
    mode_path = "Android/ctsFor8sGen4/mode.txt"
    config_path = "Android/ctsFor8sGen4/config.json"
    script = index_path.read_text(encoding="utf-8")

    if script.count(mode_path) != 1 or script.count(config_path) != 1:
        raise RuntimeError("WebUI path layout changed; refusing an unsafe replacement")

    marker = "Android/ctsFor8sGen4/__path_swap__"
    script = script.replace(mode_path, marker)
    script = script.replace(config_path, mode_path)
    script = script.replace(marker, config_path)
    index_path.write_text(script, encoding="utf-8")


def package_module() -> None:
    temporary = PACKAGE.with_suffix(".zip.tmp")
    with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for source in sorted(path for path in MODULE_DIR.rglob("*") if path.is_file()):
            relative = source.relative_to(MODULE_DIR).as_posix()
            info = zipfile.ZipInfo.from_file(source, relative)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = ((0o755 if source.suffix == ".sh" or relative.endswith("ctsFor8sGen4") else 0o644) & 0xFFFF) << 16
            archive.writestr(info, source.read_bytes(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    temporary.replace(PACKAGE)


if __name__ == "__main__":
    build()
    update_version_code()
    prepare_module()
    package_module()
    print(f"Package: {PACKAGE}")
