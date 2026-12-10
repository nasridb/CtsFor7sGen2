#!/system/bin/sh
# Saat modul dihapus: hentikan daemon (mengembalikan nilai kernel dari snapshot) dan bersihkan vtools.
BIN=${CTS_BIN:-/system/bin/ctsFor8sGen4}
DATA="${CTS_DATA_DIR:-/data}"
"$BIN" stop >/dev/null 2>&1
rm -f "$DATA/powercfg.sh" "$DATA/powercfg.json"
