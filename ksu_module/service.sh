#!/system/bin/sh

MODDIR=${0%/*}
PROJECT_DIR=/sdcard/Android/ctsFor8sGen4
CONFIG=$PROJECT_DIR/config.json
MODE=$PROJECT_DIR/mode.txt
BIN=/system/bin/ctsFor8sGen4

wait_until_login() {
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

# 仅在「刷入/升级后的首次开机」覆盖 config.json，此后正常重启保留用户在设备上的修改。
# customize.sh 安装时写入 .update_pending 标记，此处消费一次后删除。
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

# Wait for Android storage and cpuset to be ready, without polling tightly.
for i in 1 2 3 4 5 6 7 8 9 10; do
    [ -d /dev/cpuset/top-app ] && break
    sleep 1
done

if ! pidof ctsFor8sGen4 >/dev/null 2>&1; then
    chmod 755 "$BIN" 2>/dev/null
    nohup "$BIN" >/dev/null 2>&1 &
fi
