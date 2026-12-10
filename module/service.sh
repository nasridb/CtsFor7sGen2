#!/system/bin/sh
# Menjalankan daemon ctsFor8sGen4 (Rust) setelah boot selesai dan storage siap.
# Variabel CTS_* hanya untuk pengujian; di perangkat memakai nilai bawaan.

MODDIR=${0%/*}
PROJECT_DIR=${CTS_PROJECT_DIR:-/sdcard/Android/ctsFor8sGen4}
CONFIG=$PROJECT_DIR/config.json
MODE=$PROJECT_DIR/mode.txt
BIN=${CTS_BIN:-/system/bin/ctsFor8sGen4}
RESTART_DELAY=${CTS_RESTART_DELAY:-5}
MAX_QUICK_FAILS=5

wait_until_login() {
    [ -n "$CTS_SKIP_WAIT" ] && return
    while [ "$(getprop sys.boot_completed)" != "1" ]; do
        sleep 2
    done
    test_file=/sdcard/Android/.ctsFor8sGen4_permission_test
    while ! ( : > "$test_file" ) 2>/dev/null; do
        sleep 1
    done
    rm -f "$test_file"
}

wait_until_login
mkdir -p "$PROJECT_DIR"

# Config bawaan modul menimpa config.json hanya pada boot pertama setelah flash/upgrade
# (tanda .update_pending dari customize.sh); sesudahnya perubahan pengguna dipertahankan.
if [ -f "$MODDIR/.update_pending" ]; then
    cp -f "$MODDIR/config.json" "$CONFIG" 2>/dev/null
    rm -f "$MODDIR/.update_pending"
elif [ ! -f "$CONFIG" ]; then
    cp "$MODDIR/config.json" "$CONFIG"
fi

if [ ! -f "$MODE" ]; then
    printf '%s\n' balance > "$MODE"
fi

chmod 755 "$BIN" 2>/dev/null

# Tunggu cpuset siap, tanpa polling rapat.
if [ -z "$CTS_SKIP_WAIT" ]; then
    for i in 1 2 3 4 5 6 7 8 9 10; do
        [ -d /dev/cpuset/top-app ] && break
        sleep 1
    done
fi

# Instance tunggal dijaga daemon (flock); `status` keluar 0 bila sudah berjalan.
if "$BIN" status >/dev/null 2>&1; then
    exit 0
fi

# Supervisor: jalankan ulang bila daemon mati karena crash (kode keluar bukan 0).
# Keluar normal (SIGTERM/`ctsFor8sGen4 stop`) menghentikan loop. Gagal cepat berulang
# (mis. config rusak) berhenti setelah MAX_QUICK_FAILS kali; alasannya ada di daemon.err.
(
    fails=0
    while true; do
        started=$(date +%s)
        "$BIN" run --dir "$PROJECT_DIR" >"$PROJECT_DIR/daemon.err" 2>&1
        code=$?
        [ "$code" -eq 0 ] && break
        if [ $(( $(date +%s) - started )) -lt 10 ]; then
            fails=$((fails + 1))
            [ "$fails" -ge "$MAX_QUICK_FAILS" ] && break
        else
            fails=0
        fi
        sleep "$RESTART_DELAY"
    done
) >/dev/null 2>&1 &
