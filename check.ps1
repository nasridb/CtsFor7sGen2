# ================================================
# CTS调度诊断脚本（Windows PowerShell 执行版）
# 请在手机上运行此脚本，输出所有日志后复制给我
# ================================================

Write-Host "=== CTS调度完整诊断脚本 ===" -ForegroundColor Cyan
Write-Host "请在手机上使用以下命令复制所有输出：" -ForegroundColor Yellow
Write-Host "" -ForegroundColor White

# 1. 模块安装检查
Write-Host "1. 模块安装检查:" -ForegroundColor Green
adb shell ls -la /data/adb/modules/ctsFor8sGen4/webroot/
adb shell ls -la /data/adb/modules/ctsFor8sGen4/

# 2. 模块.prop 检查
Write-Host "`n2. 模块.prop 文件检查:" -ForegroundColor Green
adb shell cat /data/adb/modules/ctsFor8sGen4/module.prop

# 3. 内核日志检查（包含调度相关）
Write-Host "`n3. 内核日志检查（Ctrl+C 停止）:" -ForegroundColor Green
adb shell logcat | grep -E 'ctsFor8sGen4|调度|process|service' -i

# 4. 调度主进程检查
Write-Host "`n4. 调度主进程检查:" -ForegroundColor Green
adb shell "pidof ctsFor8sGen4 && ps -A | grep ctsFor8sGen4 || echo '未找到 CTS调度进程'"

# 5. WebUI 状态检查
Write-Host "`n5. WebUI 状态检查:" -ForegroundColor Green
adb shell "ps -A | grep com.kernelsu.webui || echo '未找到 WebUI 宿主进程'"
adb shell "ps -A | grep com.kernelsu.manager || echo '未找到 KernelSU Manager 进程'"
adb shell "ps -A | grep com.termux || echo '未找到 Termux 进程'"

# 6. WebUI 页面来源检查
Write-Host "`n6. WebUI 页面来源检查:" -ForegroundColor Green
adb shell "ls -la /data/adb/modules/ctsFor8sGen4/webroot/"

# 7. 配置文件检查
Write-Host "`n7. 配置和模式文件检查:" -ForegroundColor Green
adb shell "ls -la /sdcard/Android/ctsFor8sGen4/"
adb shell "cat /sdcard/Android/ctsFor8sGen4/mode.txt 2>/dev/null || echo 'mode.txt 不存在'"
adb shell "cat /sdcard/Android/ctsFor8sGen4/config.json 2>/dev/null | head -100 || echo 'config.json 不存在'"

# 8. 运行时状态检查
Write-Host "`n8. 运行时状态检查:" -ForegroundColor Green
adb shell "dumpsys activity | grep -E 'ctsFor8sGen4' || echo '未找到 Activity 相关信息'"
adb shell "ps -A | grep -E 'ctsFor8sGen4|kernel'"

Write-Host "`n=== 脚本执行完成，请复制以上所有输出 ===`n" -ForegroundColor Magenta
