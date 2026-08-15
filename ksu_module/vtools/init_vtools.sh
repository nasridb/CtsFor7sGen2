#!/system/bin/sh

BASEDIR="$(dirname "$(readlink -f "$0")")"
cp -af "$BASEDIR/powercfg.sh" /data/powercfg.sh
cp -af "$BASEDIR/powercfg.json" /data/powercfg.json
chmod 0755 /data/powercfg.sh
chmod 0644 /data/powercfg.json
