#!/system/bin/sh
# Dijalankan oleh installer KernelSU (menyediakan ARCH, MODPATH, ui_print, set_perm, abort).

if [ "$ARCH" != "arm64" ]; then
    abort "! Hanya arm64 yang didukung (ARCH=$ARCH)"
fi

ui_print "- Memasang CTS (Rust)"
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/uninstall.sh" 0 0 0755
set_perm "$MODPATH/action.sh" 0 0 0755
set_perm "$MODPATH/system/bin/ctsFor8sGen4" 0 0 0755
set_perm "$MODPATH/config.json" 0 0 0644
set_perm_recursive "$MODPATH/vtools" 0 0 0755 0644
set_perm "$MODPATH/vtools/init_vtools.sh" 0 0 0755
set_perm "$MODPATH/vtools/powercfg.sh" 0 0 0755
sh "$MODPATH/vtools/init_vtools.sh"

# Tandai instalasi/upgrade: boot berikutnya service.sh menimpa config.json pengguna
# dengan bawaan modul, lalu menghapus tanda ini.
touch "$MODPATH/.update_pending"
