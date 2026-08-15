$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$clang = "D:\Env\android-ndk\toolchains\llvm\prebuilt\windows-x86_64\bin\clang++.exe"
$sysroot = "D:\Env\android-ndk\toolchains\llvm\prebuilt\windows-x86_64\sysroot"
$output = Join-Path $root ".tmp\config_snapshot_test"
$remote = "/data/local/tmp/ctsFor8sGen4-tests"

& $clang `
    --target=aarch64-linux-android27 `
    "--sysroot=$sysroot" `
    -std=c++23 -static-libstdc++ -fPIE -pie -O2 `
    "-I$(Join-Path $root 'include')" `
    (Join-Path $PSScriptRoot "config_snapshot_test.cpp") `
    -o $output
if ($LASTEXITCODE -ne 0) { throw "测试程序编译失败" }

adb shell "mkdir -p $remote"
adb push $output "$remote/config_snapshot_test"
adb push (Join-Path $root "Json\config.json") "$remote/config.json"
adb push (Join-Path $PSScriptRoot "fixtures\balance.txt") "$remote/balance.txt"
adb push (Join-Path $PSScriptRoot "fixtures\invalid-mode.txt") "$remote/invalid-mode.txt"
adb push (Join-Path $PSScriptRoot "fixtures\malformed.json") "$remote/malformed.json"
adb push (Join-Path $PSScriptRoot "fixtures\missing-field.json") "$remote/missing-field.json"
adb shell "chmod 755 $remote/config_snapshot_test && $remote/config_snapshot_test $remote/config.json $remote/balance.txt $remote/malformed.json $remote/missing-field.json $remote/invalid-mode.txt"
if ($LASTEXITCODE -ne 0) { throw "配置快照测试失败" }
