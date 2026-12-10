#!/system/bin/sh

BASEDIR="$(dirname "$(readlink -f "$0")")"
DATA="${CTS_DATA_DIR:-/data}"
cp -af "$BASEDIR/powercfg.sh" "$DATA/powercfg.sh"
cp -af "$BASEDIR/powercfg.json" "$DATA/powercfg.json"
chmod 0755 "$DATA/powercfg.sh"
chmod 0644 "$DATA/powercfg.json"
