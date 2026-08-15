#!/system/bin/sh

ui_print "- 正在安装 CTS调度（SM8735）"
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/ctsFor8sGen4" 0 0 0755
set_perm "$MODPATH/system/bin/ctsFor8sGen4" 0 0 0755
set_perm "$MODPATH/config.json" 0 0 0644
set_perm_recursive "$MODPATH/vtools" 0 0 0755 0644
set_perm "$MODPATH/vtools/init_vtools.sh" 0 0 0755
set_perm "$MODPATH/vtools/powercfg.sh" 0 0 0755
sh "$MODPATH/vtools/init_vtools.sh"

# 标记本次安装/升级：下次开机由 service.sh 覆盖用户 config.json 后删除此标记
touch "$MODPATH/.update_pending"
