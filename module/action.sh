#!/system/bin/sh
# Tombol Action di KernelSU: tampilkan status daemon dan ekor log.
BIN=${CTS_BIN:-/system/bin/ctsFor8sGen4}
PROJECT_DIR=${CTS_PROJECT_DIR:-/sdcard/Android/ctsFor8sGen4}
"$BIN" status --dir "$PROJECT_DIR" || echo "Daemon tidak berjalan. Cek $PROJECT_DIR/daemon.err"
echo "---"
tail -n 15 "$PROJECT_DIR/log.txt" 2>/dev/null
