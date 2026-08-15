#!/system/bin/sh

case "$1" in
    powersave|balance|performance|fast)
        printf '%s\n' "$1" > /sdcard/Android/ctsFor8sGen4/mode.txt
        ;;
esac
