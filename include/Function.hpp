#pragma once

#include "Config.hpp"
#include "utils.hpp"
#include "Logger.hpp"

struct ApplyResult {
    int attempted = 0;
    int failed = 0;

    void merge(const ApplyResult& other) {
        attempted += other.attempted;
        failed += other.failed;
    }

    bool ok() const { return failed == 0; }
};

class Function {
private:
    static constexpr const char* qcomFeas = "/sys/module/perfmgr/parameters/perfmgr_enable";
    static constexpr const char* mtkFeas = "/sys/module/mtk_fpsgo/parameters/perfmgr_enable";
    static constexpr const char* cpusetPath = "/dev/cpuset";
    static constexpr const char* qcomGpuPath = "/sys/class/kgsl/kgsl-3d0";
    static constexpr const char* easSchedPath = "/proc/sys/kernel/sched_energy_aware";
    static constexpr const char* onlinePath = "/sys/devices/system/cpu/cpu%d/online";
    static constexpr const char* schedParamPath = "/sys/devices/system/cpu/cpufreq/policy%d/%s/%s";
    static constexpr const char* governorPath = "/sys/devices/system/cpu/cpufreq/policy%d/scaling_governor";
    static constexpr const char* minFreqPath = "/sys/devices/system/cpu/cpufreq/policy%d/scaling_min_freq";
    static constexpr const char* maxFreqPath = "/sys/devices/system/cpu/cpufreq/policy%d/scaling_max_freq";
    static constexpr const char* availFreqPath = "/sys/devices/system/cpu/cpufreq/policy%d/scaling_available_frequencies";

    Utils utils;
    Logger logger;

    void write(ApplyResult& result, const char* path, const char* value) {
        ++result.attempted;
        if (utils.FileWrite(path, value)) return;
        ++result.failed;
        logger.Warn("内核节点写入失败: %s 值: %s 错误: %d(%s)",
                    path, value, errno, strerror(errno));
    }

    void write(ApplyResult& result, const char* path, const string_t& value) {
        ++result.attempted;
        if (utils.FileWrite(path, value)) return;
        ++result.failed;
        logger.Warn("内核节点写入失败: %s 值: %s 错误: %d(%s)",
                    path, value.c_str(), errno, strerror(errno));
    }

    void writeInt(ApplyResult& result, const char* path, int value) {
        ++result.attempted;
        if (utils.WriteInt(path, value)) return;
        ++result.failed;
        logger.Warn("内核节点写入失败: %s 值: %d 错误: %d(%s)",
                    path, value, errno, strerror(errno));
    }

    // 将目标频率回退到 scaling_available_frequencies 中最近的有效值；无法读取时返回 -1。
    int clampFrequency(int policy, int target) {
        char path[256];
        FastSnprintf(path, sizeof(path), availFreqPath, policy);

        int freqs[64];
        const int count = utils.readFrequencies(path, freqs, 64);
        if (count <= 0) return -1;

        int best = freqs[0];
        int bestDiff = target > best ? target - best : best - target;
        for (int i = 1; i < count; ++i) {
            const int diff = target > freqs[i] ? target - freqs[i] : freqs[i] - target;
            if (diff < bestDiff) {
                bestDiff = diff;
                best = freqs[i];
            }
        }
        return best;
    }

    // 校验频率合法性后写入：不在可用列表内时回退到最近值并告警。
    void writeFrequency(ApplyResult& result, const char* path, const char* value, int policy) {
        const int target = Fastatoi(value);
        const int available = clampFrequency(policy, target);
        if (available < 0 || available == target) {
            write(result, path, value);
            return;
        }

        char tmp[16];
        FastSnprintf(tmp, sizeof(tmp), "%d", available);
        logger.Warn("频率值 %s 不在 policy%d 可用频率列表内 已回退到 %d", value, policy, available);
        write(result, path, tmp);
    }

    void writeFrequencies(ApplyResult& result, const Config::ConfigSnapshot& config,
                          const string_t maxFreq[4], bool officialReset) {
        for (int i = 0; i < 4; ++i) {
            const int policy = config.policy.cpuPolicy[i];
            if (policy < 0) continue;

            char path[256];
            FastSnprintf(path, sizeof(path), minFreqPath, policy);
            if (officialReset) {
                write(result, path, "0");
            } else {
                writeFrequency(result, path, config.performance.minFreq[i].c_str(), policy);
            }

            FastSnprintf(path, sizeof(path), maxFreqPath, policy);
            if (officialReset) {
                write(result, path, "2147483647");
            } else {
                writeFrequency(result, path, maxFreq[i].c_str(), policy);
            }

            FastSnprintf(path, sizeof(path), governorPath, policy);
            write(result, path, officialReset ? (checkQcom() ? "walt" : "sugov_ext")
                                              : config.performance.governor[i].c_str());
        }
    }

    void applyCpuset(ApplyResult& result, const Config::ConfigSnapshot& config) {
        const auto& cpuset = config.function.cpuset;
        if (!cpuset.enable) return;
        write(result, "/dev/cpuset/top-app/cpus", cpuset.topApp);
        write(result, "/dev/cpuset/foreground/cpus", cpuset.foreground);
        write(result, "/dev/cpuset/background/cpus", cpuset.background);
        write(result, "/dev/cpuset/system-background/cpus", cpuset.systemBackground);
        write(result, "/dev/cpuset/restricted/cpus", cpuset.restricted);
    }

    void applyGpu(ApplyResult& result, const Config::ConfigSnapshot& config) {
        if (!checkQcom() || !config.function.disableGpuBoost) return;
        const int levels = utils.readInt("/sys/class/kgsl/kgsl-3d0/num_pwrlevels");
        if (levels <= 0) {
            logger.Warn("无法读取高通GPU功耗等级");
            ++result.failed;
            return;
        }

        const int minPowerLevel = levels - 1;
        writeInt(result, "/sys/class/kgsl/kgsl-3d0/default_pwrlevel", minPowerLevel);
        writeInt(result, "/sys/class/kgsl/kgsl-3d0/min_pwrlevel", minPowerLevel);
        write(result, "/sys/class/kgsl/kgsl-3d0/max_pwrlevel", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/thermal_pwrlevel", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/throttling", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/force_bus_on", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/force_clk_on", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/force_no_nap", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/force_rail_on", "0");
        write(result, "/sys/class/kgsl/kgsl-3d0/bus_split", "1");
    }

    void writeCpusetBalancing(ApplyResult& result, const char* directory) {
        char path[PATH_MAX];
        FastSnprintf(path, sizeof(path), "%s/%s", directory, "sched_load_balance");
        if (!access(path, F_OK)) write(result, path, "1");
        FastSnprintf(path, sizeof(path), "%s/%s", directory, "sched_relax_domain_level");
        if (!access(path, F_OK)) write(result, path, "0");
        FastSnprintf(path, sizeof(path), "%s/%s", directory, "memory_migrate");
        if (!access(path, F_OK)) write(result, path, "0");
    }

    void applyLoadBalancing(ApplyResult& result, const Config::ConfigSnapshot& config) {
        if (!config.function.loadBalancing) return;
        DIR* directory = opendir(cpusetPath);
        if (!directory) {
            logger.Warn("设备不支持cpuset负载均衡");
            ++result.failed;
            return;
        }

        writeCpusetBalancing(result, cpusetPath);
        while (dirent* entry = readdir(directory)) {
            if (entry->d_name[0] == '.') continue;
            char child[PATH_MAX];
            FastSnprintf(child, sizeof(child), "%s/%s", cpusetPath, entry->d_name);
            if (!access(child, F_OK)) writeCpusetBalancing(result, child);
        }
        closedir(directory);
    }

    void applyScheduler(ApplyResult& result, const Config::ConfigSnapshot& config) {
        const auto& scheduler = config.function.scheduler;
        if (!scheduler.enable) return;
        write(result, "/proc/sys/kernel/sched_schedstats", scheduler.schedstats ? "1" : "0");
        write(result, "/proc/sys/kernel/sched_latency_ns", scheduler.latencyNs);
        write(result, "/proc/sys/kernel/sched_migration_cost_ns", scheduler.migrationCostNs);
        write(result, "/proc/sys/kernel/sched_min_granularity_ns", scheduler.minGranularityNs);
        write(result, "/proc/sys/kernel/sched_wakeup_granularity_ns", scheduler.wakeupGranularityNs);
        write(result, "/proc/sys/kernel/sched_nr_migrate", scheduler.nrMigrate);
        write(result, "/proc/sys/kernel/sched_util_clamp_min", scheduler.utilClampMin);
        write(result, "/proc/sys/kernel/sched_util_clamp_max", scheduler.utilClampMax);
        if (!access(easSchedPath, F_OK)) {
            write(result, easSchedPath, scheduler.energyAware ? "1" : "0");
        }
    }

    void applyUclamp(ApplyResult& result, const Config::ConfigSnapshot& config) {
        const auto& uclamp = config.function.uclamp;
        if (!uclamp.enable) return;

        write(result, "/dev/cpuctl/top-app/cpu.uclamp.min", uclamp.topAppMin);
        write(result, "/dev/cpuctl/top-app/cpu.uclamp.max", uclamp.topAppMax);
        write(result, "/dev/cpuctl/background/cpu.uclamp.min", uclamp.backgroundMin);
        write(result, "/dev/cpuctl/background/cpu.uclamp.max", uclamp.backgroundMax);
        write(result, "/dev/cpuctl/system-background/cpu.uclamp.min", uclamp.systemBackgroundMin);
        write(result, "/dev/cpuctl/system-background/cpu.uclamp.max", uclamp.systemBackgroundMax);
    }

    void applyOnline(ApplyResult& result, const Config::ConfigSnapshot& config) {
        for (int i = 0; i < 8; ++i) {
            char path[256];
            FastSnprintf(path, sizeof(path), onlinePath, i);
            writeInt(result, path, config.performance.online[i]);
        }
    }

    void applySchedParams(ApplyResult& result, const Config::ConfigSnapshot& config) {
        for (int i = 0; i < 4; ++i) {
            const int policy = config.policy.cpuPolicy[i];
            if (policy < 0) continue;
            for (int j = 1; j <= 12; ++j) {
                if (config.schedParam[i].name[j].empty()) continue;
                char path[256];
                FastSnprintf(path, sizeof(path), schedParamPath, policy,
                             config.performance.governor[i].c_str(),
                             config.schedParam[i].name[j].c_str());
                write(result, path, config.schedParam[i].value[j]);
            }
        }
    }

    void setFeas(ApplyResult& result, bool enable) {
        if (!access(qcomFeas, F_OK)) {
            write(result, qcomFeas, enable ? "1" : "0");
        } else if (!access(mtkFeas, F_OK)) {
            write(result, mtkFeas, enable ? "1" : "0");
        }
    }

    bool checkQcom() const {
        return !access(qcomGpuPath, F_OK);
    }

    void logResult(const char* operation, const ApplyResult& result) {
        if (result.ok()) {
            logger.Info("%s完成 写入节点: %d", operation, result.attempted);
        } else {
            logger.Warn("%s完成 写入节点: %d 失败: %d", operation,
                        result.attempted, result.failed);
        }
    }

public:
    ApplyResult applyStatic(const Config::ConfigSnapshot& config) {
        ApplyResult result;
        applyCpuset(result, config);
        applyGpu(result, config);
        applyLoadBalancing(result, config);
        applyScheduler(result, config);
        applyUclamp(result, config);
        logResult("附加策略应用", result);
        return result;
    }

    ApplyResult applyMode(const Config::ConfigSnapshot& config) {
        ApplyResult result;
        const bool officialReset = config.mode == "fast" && config.function.officialMode;
        writeFrequencies(result, config, config.performance.maxFreq, officialReset);
        setFeas(result, officialReset);
        applyOnline(result, config);
        applySchedParams(result, config);
        logger.Info("情景模式: %s 已启用", config.mode.c_str());
        logResult("模式策略应用", result);
        return result;
    }

    ApplyResult applyBoost(const Config::ConfigSnapshot& config) {
        ApplyResult result;
        writeFrequencies(result, config, config.function.launchBoost.boostFreq, false);
        logResult("LaunchBoost", result);
        return result;
    }
};
