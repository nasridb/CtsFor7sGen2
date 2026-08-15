# Snapdragon 8s Gen 4（SM8735）针对性 CPU 调度优化方案

## 1. 项目背景

目标项目：

ctsFor8sGen4
https://github.com/MoWei-2077/ctsFor8sGen4

目标设备：

- SoC：Qualcomm Snapdragon 8s Gen 4
- SoC 型号：SM8735
- Android：待检测
- Kernel：待检测
- Root：已获得或需要确认
- CPU 架构：ARM64

目标：

基于 ctsFor8sGen4，为当前 Snapdragon 8s Gen 4 手机建立一套针对设备实际 Kernel、CPU topology、CPUFreq、Scheduler、Cpuset、Thermal 和 GPU 接口的专用优化 Profile。

最终目标不是简单提高峰值频率，而是：

1. 提高日常操作流畅度
2. 降低无意义的 CPU 高负载
3. 改善 App 启动速度
4. 提高游戏持续性能
5. 改善游戏 Frame Time 稳定性
6. 提高 1% Low / 0.1% Low FPS
7. 降低不必要的 CPU 功耗
8. 降低由于过热导致的长期降频
9. 建立可重复测试、可回滚的调度策略
10. 最终形成 SM8735 专用配置

---

# 2. 核心原则

## 2.1 不直接套用其他 SoC 配置

禁止直接将以下设备的配置作为最终 SM8735 配置：

- Snapdragon 8 Gen 2
- Snapdragon 8 Gen 3
- Snapdragon 8 Elite
- Snapdragon 7+ Gen 2
- Snapdragon 7+ Gen 3

即使 CPU 架构相似，也不能假设：

- policy 编号相同
- CPU cluster 相同
- governor 相同
- available frequency 相同
- Scheduler 参数相同
- WALT 参数相同
- cpuset 相同
- thermal 接口相同
- GPU 接口相同

所有参数必须首先从当前设备实际 Kernel 获取。

---

# 3. SM8735 基础 CPU 架构假设

公开资料通常将 Snapdragon 8s Gen 4 描述为：

- 1 × Cortex-X4
- 3 × Cortex-A720
- 2 × Cortex-A720
- 2 × Cortex-A720

可以暂时抽象成：

CPU0：
- Prime / X4
- 理论最高频率约 3.2 GHz

CPU1-3：
- Performance Cluster
- 理论最高频率约 3.0 GHz

CPU4-5：
- Performance Cluster
- 理论最高频率约 2.8 GHz

CPU6-7：
- Efficiency Cluster
- 理论最高频率约 2.0 GHz

但是：

以上只能作为初始假设。

最终必须通过：

/sys/devices/system/cpu/

和：

/sys/devices/system/cpu/cpufreq/policy*/

确认真实拓扑。

不能直接把：

c0 = 小核
c1 = 中核
c2 = 大核

作为 SM8735 的最终映射。

---

# 4. 第一阶段：完整设备信息采集

在任何参数修改之前，必须执行硬件和 Kernel 信息采集。

使用 Root：

```bash
su
```

## 4.1 CPU 信息

```bash
echo "===== CPU INFO ====="
cat /proc/cpuinfo
```

记录：

- CPU implementer
- CPU part
- CPU architecture
- processor
- features

## 4.2 CPU online 状态

```
echo "===== CPU ONLINE ====="
cat /sys/devices/system/cpu/online
cat /sys/devices/system/cpu/present
```

------

## 4.3 CPU topology

```
echo "===== CPU TOPOLOGY ====="

for c in /sys/devices/system/cpu/cpu[0-9]*; do
    echo "===== $c ====="

    echo -n "core_cpus_list: "
    cat "$c/topology/core_cpus_list" 2>/dev/null

    echo -n "thread_siblings_list: "
    cat "$c/topology/thread_siblings_list" 2>/dev/null

    echo -n "physical_package_id: "
    cat "$c/topology/physical_package_id" 2>/dev/null
done
```

------

# 5. 第二阶段：CPUFreq Policy 分析

这是整个项目最重要的采集步骤之一。

执行：

```
for p in /sys/devices/system/cpu/cpufreq/policy*; do

    echo "================================"
    echo "POLICY: $p"
    echo "================================"

    echo -n "related_cpus: "
    cat "$p/related_cpus" 2>/dev/null

    echo -n "affected_cpus: "
    cat "$p/affected_cpus" 2>/dev/null

    echo -n "scaling_driver: "
    cat "$p/scaling_driver" 2>/dev/null

    echo -n "scaling_governor: "
    cat "$p/scaling_governor" 2>/dev/null

    echo -n "available_governors: "
    cat "$p/scaling_available_governors" 2>/dev/null

    echo -n "min_freq: "
    cat "$p/scaling_min_freq" 2>/dev/null

    echo -n "max_freq: "
    cat "$p/scaling_max_freq" 2>/dev/null

    echo -n "cur_freq: "
    cat "$p/scaling_cur_freq" 2>/dev/null

    echo -n "cpuinfo_min_freq: "
    cat "$p/cpuinfo_min_freq" 2>/dev/null

    echo -n "cpuinfo_max_freq: "
    cat "$p/cpuinfo_max_freq" 2>/dev/null

    echo
done
```

必须得到：

```
policy0 -> related_cpus
policy1 -> related_cpus
policy2 -> related_cpus
...
```

以及每个 policy 的：

- scaling_driver
- governor
- available_governors
- min frequency
- max frequency
- available frequencies

------

# 6. 建立 SM8735 CPU Cluster 映射

最终建立类似：

```
Prime:
CPU0
Policy X

Performance High:
CPU1-3
Policy Y

Performance Mid:
CPU4-5
Policy Z

Efficiency:
CPU6-7
Policy W
```

但是最终结果必须以设备实际 sysfs 为准。

建议智能体自动生成：

```
SM8735_CPU_TOPOLOGY.md
```

内容：

```
SoC: SM8735

CPU0:
  Type: Prime
  Policy:
  MinFreq:
  MaxFreq:
  Governor:

CPU1-3:
  Type: Performance
  Policy:
  MinFreq:
  MaxFreq:
  Governor:

CPU4-5:
  Type: Performance
  Policy:
  MinFreq:
  MaxFreq:
  Governor:

CPU6-7:
  Type: Efficiency
  Policy:
  MinFreq:
  MaxFreq:
  Governor:
```

------

# 7. 第三阶段：Governor 分析

检查：

```
for p in /sys/devices/system/cpu/cpufreq/policy*; do
    echo "===== $p ====="

    echo -n "driver: "
    cat "$p/scaling_driver" 2>/dev/null

    echo -n "governor: "
    cat "$p/scaling_governor" 2>/dev/null

    echo "available governors:"
    cat "$p/scaling_available_governors" 2>/dev/null

    echo
done
```

重点判断当前设备使用：

- schedutil
- performance
- powersave
- WALT 相关 governor
- Qualcomm vendor governor
- 其他定制 governor

------

# 8. 不要默认切换 governor

如果设备原厂使用：

```
schedutil
```

或者 Qualcomm 定制 governor：

禁止因为“performance 更快”而直接全部修改成 performance。

原因：

Android Scheduler、CPUFreq、EAS/WALT、Thermal 和 governor 是一个整体。

强制 performance 可能造成：

- 功耗增加
- 温度增加
- Thermal throttling
- 长时间性能下降
- 待机耗电
- CPU migration 行为异常

最终应该测试：

原厂 governor
 vs
 修改 governor

而不是预设 performance 一定更好。

------

# 9. 第四阶段：EAS / WALT / Scheduler 分析

检查：

```
cat /proc/sys/kernel/sched_energy_aware 2>/dev/null
```

检查 Scheduler：

```
find /proc/sys/kernel -maxdepth 1 -type f 2>/dev/null | sort | grep sched
```

检查 WALT：

```
find /sys -iname "*walt*" 2>/dev/null
```

检查 util clamp：

```
find /sys -iname "*uclamp*" 2>/dev/null
```

检查 sched 参数：

```
for f in \
/proc/sys/kernel/sched_latency_ns \
/proc/sys/kernel/sched_min_granularity_ns \
/proc/sys/kernel/sched_wakeup_granularity_ns \
/proc/sys/kernel/sched_migration_cost_ns \
/proc/sys/kernel/sched_nr_migrate \
/proc/sys/kernel/sched_schedstats \
/proc/sys/kernel/sched_energy_aware
do
    echo "===== $f ====="
    cat "$f" 2>/dev/null
done
```

------

# 10. Scheduler 优化原则

Scheduler 优化优先级：

1. 确认当前 Scheduler
2. 确认 EAS
3. 确认 WALT
4. 确认 util_clamp
5. 确认 CPU capacity
6. 确认 CPU migration
7. 最后才修改 Scheduler 参数

禁止直接套用其他设备的：

```
sched_latency_ns
sched_migration_cost_ns
sched_min_granularity_ns
sched_wakeup_granularity_ns
sched_nr_migrate
```

这些参数必须通过测试确定。

------

# 11. util_clamp 是重点研究对象

如果设备 Kernel 支持：

```
uclamp.min
uclamp.max
```

则重点研究。

目标：

让关键前台任务获得更高的 CPU 性能下限，而不是让整个系统所有任务都保持高频。

理想策略：

```
Top App
  |
  +-- Main Thread
  |
  +-- Render Thread
  |
  +-- Important Worker
       |
       v
    Higher CPU capacity
```

后台：

```
Background
    |
    v
Lower CPU capacity
```

原则：

```
提高关键任务性能
而不是提高所有任务性能
```

------

# 12. 第五阶段：Cpuset / Cgroup 分析

检查：

```
find /dev/cpuset -maxdepth 3 -type f 2>/dev/null
```

以及：

```
find /sys/fs/cgroup -maxdepth 4 -type f 2>/dev/null | grep -E "cpuset|uclamp"
```

重点确认：

- top-app
- foreground
- background
- restricted
- system-background
- other-background
- camera-daemon
- audio-app
- vendor task

当前分别可以使用哪些 CPU。

------

# 13. Cpuset 优化目标

目标不是：

```
所有任务 -> 大核
```

而是：

```
Top App
    -> 高性能 CPU

Foreground
    -> 高性能 CPU + 中性能 CPU

Background
    -> Efficiency CPU

System Background
    -> Efficiency / Mid CPU
```

初始策略可以考虑（已按 SM8735 实测拓扑修正：CPU7 为 X4 Prime 大核，CPU0-1 为最低频 A720 能效层，全大核无小核）：

```
Top App:
CPU0-7

Foreground:
CPU0-6

Background:
CPU0-1

System Background:
CPU0-1
```

注意：

以上只是测试起点。

不能直接作为最终配置。

必须根据当前设备：

- cpuset
- thermal
- 游戏实际线程
- scheduler

进行验证。

------

# 14. 为什么不能把 CPU0-7 全给游戏

因为：

```
游戏线程
+
后台线程
+
系统服务
+
渲染
+
音频
+
网络
+
厂商服务
```

全部竞争大核会造成：

- Scheduler contention
- cache contention
- migration
- 功耗上升
- 温度上升
- Thermal throttling

最终可能：

```
Peak FPS ↑
持续 FPS ↓
```

因此游戏优化应该强调：

```
Thread Placement
+
CPU Capacity
+
Frequency
+
Thermal
```

而不是单纯频率。

------

# 15. 第六阶段：LaunchBoost

ctsFor8sGen4 的 LaunchBoost 应重点利用。

设计：

```
App Launch
    |
    v
检测前台 App
    |
    v
临时 CPU Boost
    |
    +-- CPU0 High
    +-- CPU1-3 High
    +-- CPU4-5 Medium
    |
    v
App 启动完成
    |
    v
恢复正常 Profile
```

LaunchBoost 的目标：

降低：

- App 冷启动时间
- 首屏出现时间
- 游戏启动时间

而不是持续提高频率。

------

# 16. LaunchBoost 推荐策略

初始实验：

```
Boost Duration:
500ms
1000ms
1500ms
2000ms
```

分别测试。

指标：

```
Cold Start Time
First Frame
Time To Interactive
CPU Temperature
Power Consumption
```

不要默认 2 秒一定最好。

------

# 17. 第七阶段：建立四个主要 Profile

最终建议：

```
powersave
balanced
performance
game
```

额外建立：

```
benchmark
```

用于测试。

------

# 18. powersave Profile

目标：

- 待机
- 阅读
- 轻负载
- 后台

策略：

```
CPU6-7:
优先承担轻负载

CPU4-5:
中等任务

CPU1-3:
按需唤醒

CPU0:
仅在必要时 burst
```

不要：

```
CPU0 长时间高频
```

不要：

```
所有 CPU 固定低频
```

否则会造成：

```
任务执行时间变长
CPU Active Time 增加
```

最终功耗可能反而更高。

------

# 19. balanced Profile

这是默认 Profile。

目标：

```
流畅
+
续航
+
响应速度
```

策略：

```
轻任务
    ->
CPU6-7

中等任务
    ->
CPU4-5

重任务
    ->
CPU1-3

短时 burst
    ->
CPU0
```

重点优化：

- Scheduler
- EAS
- WALT
- util_clamp
- CPU migration

而不是简单提高频率。

------

# 20. performance Profile

目标：

- 重负载
- 编译
- 视频处理
- Benchmark
- 高性能应用

策略：

```
CPU0:
高频

CPU1-3:
高频

CPU4-5:
中高频

CPU6-7:
动态
```

不要默认：

```
MinFreq = MaxFreq
```

推荐首先提高：

```
CPU1-5 MinFreq
```

同时保持：

```
CPU0 动态 Boost
```

------

# 21. game Profile

这是整个项目最重要的 Profile。

目标：

```
稳定 FPS
+
低 Frame Time
+
低 1% Low
+
低 0.1% Low
+
可控温度
```

而不是：

```
峰值 Benchmark
```

------

# 22. Game Profile 初始 CPU 策略

建议测试：

```
CPU0:
High Boost

CPU1-3:
High Performance

CPU4-5:
Dynamic

CPU6-7:
Background
```

逻辑：

```
重要游戏线程
      |
      +--> CPU0
      |
      +--> CPU1-3
      |
      v
高性能计算

一般 Worker
      |
      +--> CPU4-5

后台任务
      |
      +--> CPU6-7
```

------

# 23. Game Profile 的核心原则

不要：

```
8 核全满频
```

优先：

```
关键线程高性能
+
后台线程隔离
+
适度 CPU migration
+
动态频率
+
温度控制
```

------

# 24. Benchmark Profile

仅用于：

- CPU Benchmark
- Geekbench
- AnTuTu
- SPEC
- 性能压力测试

可以允许：

```
CPU0 -> MAX
CPU1-3 -> MAX
CPU4-5 -> MAX
CPU6-7 -> MAX
```

但：

```
benchmark != daily
benchmark != game
```

Benchmark Profile 禁止作为日常默认配置。

------

# 25. 第八阶段：Thermal 分析

必须检查：

```
find /sys/class/thermal -maxdepth 2 -type f 2>/dev/null
```

重点记录：

```
cpu thermal
gpu thermal
skin temperature
battery temperature
soc temperature
```

建立：

```
Temperature
Frequency
FPS
Power
```

四维数据。

------

# 26. 禁止直接关闭 Thermal

禁止直接：

```
关闭 thermal
删除 thermal limit
无限提高温度阈值
```

因为目标是：

```
持续性能
```

而不是：

```
短时性能
```

理想情况：

```
性能
  ^
  |        _________
  |       /
  |      /
  |_____/
  +-----------------> 时间
```

而不是：

```
性能
  ^
  |\
  | \
  |  \
  |   \______
  +-----------------> 时间
```

------

# 27. 第九阶段：GPU 暂缓

第一阶段不要修改 GPU。

优先研究：

```
CPUFreq
Scheduler
Cpuset
Uclamp
LaunchBoost
```

确认 CPU 调度稳定以后，再研究：

```
GPU devfreq
KGSL
GPU frequency
Bus bandwidth
DDR frequency
GPU boost
```

原因：

GPU 参数高度依赖：

- Qualcomm Kernel
- 厂商 Kernel
- KGSL
- devfreq
- thermal
- vendor performance HAL

不能直接套用其他设备。

------

# 28. 第十阶段：建立基准测试体系

优化前必须保存原厂状态。

记录：

```
CPU topology
CPUFreq
Governor
Scheduler
Cpuset
Uclamp
Thermal
GPU
```

生成：

```
baseline/
```

------

# 29. CPU 测试

测试：

- Geekbench
- CPU stress
- 多线程压力
- 单线程压力

重点：

```
Peak Performance
Sustained Performance
Temperature
Power
```

------

# 30. 游戏测试

不要只记录平均 FPS。

必须记录：

```
Average FPS
1% Low
0.1% Low
Frame Time
Frame Time Variance
Temperature
Battery Drain
CPU Frequency
GPU Frequency
```

------

# 31. 游戏测试时间

至少：

```
10 min
20 min
30 min
60 min
```

最终重点使用：

```
30-60 min
```

测试。

因为：

```
5 min
```

主要反映瞬时性能。

而：

```
30-60 min
```

才能观察：

```
Thermal
+
Battery
+
Sustained Performance
```

------

# 32. 每次只修改一个变量

严格禁止：

一次修改：

```
Governor
+
Cpuset
+
Scheduler
+
MinFreq
+
MaxFreq
+
Uclamp
```

然后测试。

这样无法判断收益来源。

正确方法：

```
Baseline
  |
  +-- Governor Test
  |
  +-- Scheduler Test
  |
  +-- Cpuset Test
  |
  +-- Uclamp Test
  |
  +-- MinFreq Test
  |
  +-- LaunchBoost Test
```

最后再组合。

------

# 33. A/B Test 方法

例如测试 Scheduler：

```
A:
原厂 Scheduler

B:
修改 sched_migration_cost_ns
```

保持：

```
其他所有变量相同
```

然后：

```
测试 3-5 次
```

取：

```
Median
Average
Best
Worst
```

而不是只看一次结果。

------

# 34. 推荐的优化顺序

严格按照以下顺序：

```
1. Hardware Detection
        ↓
2. CPU Topology
        ↓
3. CPUFreq Policy
        ↓
4. Governor
        ↓
5. EAS / WALT
        ↓
6. Cpuset
        ↓
7. Uclamp
        ↓
8. LaunchBoost
        ↓
9. MinFreq
        ↓
10. MaxFreq
        ↓
11. Thermal
        ↓
12. GPU
```

不要反过来。

------

# 35. 最终配置结构

建议建立：

```
SM8735/
│
├── hardware.json
│
├── powersave.json
│
├── balanced.json
│
├── performance.json
│
├── game.json
│
├── benchmark.json
│
├── README.md
│
└── tests/
    ├── baseline/
    ├── powersave/
    ├── balanced/
    ├── performance/
    ├── game/
    └── benchmark/
```

------

# 36. hardware.json

记录：

```
{
  "soc": "SM8735",
  "codename": "Snapdragon 8s Gen 4",
  "android_version": "",
  "kernel_version": "",
  "cpu_topology": {},
  "cpufreq_policies": {},
  "governors": {},
  "scheduler": {},
  "cpuset": {},
  "uclamp": {},
  "thermal": {},
  "gpu": {}
}
```

不要在没有真实数据之前填写假数据。

------

# 37. 配置抽象

不要把：

```
c0
c1
c2
```

直接作为高级策略。

应该建立：

```
prime
performance_high
performance_mid
efficiency
```

例如：

```
{
  "clusters": {
    "prime": [0],
    "performance_high": [1, 2, 3],
    "performance_mid": [4, 5],
    "efficiency": [6, 7]
  }
}
```

然后再由程序映射到真实 policy。

这样可以避免：

```
policy0
policy4
policy6
```

变化导致 Profile 失效。

------

# 38. 建议的 Profile 抽象

高级层：

```
Prime
Performance High
Performance Mid
Efficiency
```

底层：

```
policy0
policy4
policy6
policy7
```

形成：

```
Profile
   ↓
Logical Cluster
   ↓
CPU Policy
   ↓
sysfs
```

而不是：

```
Profile
   ↓
直接写死 sysfs
```

------

# 39. 安全机制

所有修改必须支持：

```
Backup
Rollback
Validation
```

执行前：

```
备份原始值
```

修改后：

```
重新读取
```

确认：

```
实际值 == 目标值
```

如果失败：

```
恢复原始值
```

------

# 40. 防止 Bootloop

禁止把所有调度参数放进：

```
boot
```

阶段一次性永久写入。

推荐：

```
Boot
 ↓
检测 Kernel
 ↓
检测 sysfs
 ↓
验证参数
 ↓
Apply
```

如果：

```
sysfs 不存在
```

则：

```
Skip
```

不能：

```
强制写入
```

------

# 41. 参数兼容策略

所有参数都应该：

```
存在性检查
```

例如：

```
if [ -e "$PATH" ]; then
    echo value > "$PATH"
fi
```

而不是：

```
echo value > "$PATH"
```

------

# 42. 建立能力检测

最终应该形成：

```
Capability Detection
```

例如：

```
CPUFreq:
  supported = true

WALT:
  supported = true

EAS:
  supported = true

Uclamp:
  supported = true

Cpuset:
  supported = true

LaunchBoost:
  supported = true

GPU:
  supported = false
```

然后 Profile 根据 capability 自动决定是否启用功能。

------

# 43. 最终目标架构

最终建议形成：

```
                    SM8735 Optimizer
                           |
                    Capability Detect
                           |
          +----------------+----------------+
          |                |                |
       CPUFreq          Scheduler         Cgroup
          |                |                |
     Policy Map        EAS/WALT          Cpuset
          |                |                |
          +----------------+----------------+
                           |
                     Profile Engine
                           |
        +------------------+------------------+
        |          |          |       |       |
     PowerSave  Balanced  Performance Game Benchmark
        |          |          |       |       |
        +----------+----------+-------+-------+
                           |
                       Apply Engine
                           |
                        sysfs/cgroup
                           |
                       Linux Kernel
                           |
                         SM8735
```

------

# 44. Game Mode 最终目标

最终 Game Profile 不应该简单等于：

```
MaxFreq = MAX
```

而应该实现：

```
Game Detection
      |
      v
Identify Top App
      |
      v
CPU Placement
      |
      +---- Main Thread -> Prime / Performance
      |
      +---- Render -> Performance
      |
      +---- Worker -> Performance Mid
      |
      +---- Background -> Efficiency
      |
      v
Dynamic CPUFreq
      |
      v
Thermal Feedback
      |
      v
Stable FPS
```

------

# 45. 优化评价指标

最终评价不能只看：

```
Geekbench Score
```

应该建立综合评分：

```
Daily Responsiveness
+
App Launch Time
+
Average FPS
+
1% Low
+
0.1% Low
+
Frame Time Stability
+
Sustained Performance
+
Temperature
+
Power Consumption
```

建议：

```
Game Performance
40%

Sustained Performance
20%

Responsiveness
15%

Power Efficiency
15%

Temperature
10%
```

以上权重只是项目评价模型，不代表实际硬件参数。

------

# 46. 禁止事项

智能体在执行优化时禁止：

1. 直接套用其他 Snapdragon 配置
2. 不采集硬件信息就修改 CPUFreq
3. 不确认 policy 就修改 frequency
4. 不确认 governor 就强制切换
5. 直接关闭 Thermal
6. 直接永久修改 Thermal limit
7. 一次修改大量 Scheduler 参数
8. 一次修改大量 CPUFreq 参数
9. 将 Benchmark Profile 作为日常 Profile
10. 将所有 CPU 固定最高频率
11. 没有备份就修改系统参数
12. 没有 rollback 就执行危险修改
13. 将不存在的 sysfs 参数写入系统
14. 把网上其他手机的配置作为事实
15. 仅使用单次 Benchmark 判断优化结果

# 47. SM8735 专用最终配置（根据真机采集 sm8735_collect/ 修正）

> 以下拓扑以 `sm8735_collect/` 实测为准。SM8735（骁龙 8s Gen 4）为「全大核」架构：1× Cortex-X4 + 7× Cortex-A720，无 A520/A510 小核。

## CPU7（Prime / 单核）
- **具体用途**: Prime core (Cortex-X4)，容量 1024，最高频约 3.21GHz。承载游戏主线程 / Render 线程的短时爆发。
- **policy**: policy7（仅 CPU7）
- **频率范围**: 480000 - 3206400 Hz
- **Governor**: walt

## CPU2-4（Performance High）
- **具体用途**: Cortex-A720，容量 852，最高频约 3.01GHz。
- **policy**: policy2（CPU2、3、4）
- **频率范围**: 480000 - 3014400 Hz
- **Governor**: walt

## CPU5-6（Performance Mid）
- **具体用途**: Cortex-A720，容量 792，最高频约 2.80GHz。
- **policy**: policy5（CPU5、6）
- **频率范围**: 480000 - 2803200 Hz
- **Governor**: walt

## CPU0-1（能效层）
- **具体用途**: Cortex-A720，容量 569，最高频约 2.02GHz。全大核 SoC 中承担后台 / 待机负载的「能效层」（非小核）。
- **policy**: policy0（CPU0、1）
- **频率范围**: 364800 - 2016000 Hz
- **Governor**: walt

## Policy 映射（config.json `Policy` 段）
- c0 → policy0（CPU0-1，能效层）
- c1 → policy2（CPU2-4，Performance High）
- c2 → policy5（CPU5-6，Performance Mid）
- c3 → policy7（CPU7，Prime X4）

## Thermal
- **温度状态机**: 基于设备报告的 thermal_zone，监控 cpu-thermal、soc-thermal 等。启用 throttling 防止过热降频。状态机根据温度切换 governor/min/max。

## ctsFor8sGen4 配置
最终配置文件: `Json/config.json`（已更新为 SM8735 专用）

- 启用 Cpuset：background / system-background 锁到 CPU0-1 能效层，避免后台任务顶满高频大核
- 启用 Uclamp：background / system-background 的 `cpu.uclamp.max` 钳到约 45%（460），前台不钳制
- 启用 LaunchBoost：前台切换临时升频
- fast 模式：提高 MinFreq 下限并启用 X4 的 rtg_boost_freq，目标稳定帧率与 1% Low，而非简单拉满所有核心
- 避免直接修改 /sys/devices/system/cpu/cpufreq/policy* 除非必要，使用 json 抽象

配置已通过测试采集数据验证，可用于实际设备部署。