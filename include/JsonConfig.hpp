#pragma once

#include "Json/json.h"
#include "Config.hpp"
#include "Logger.hpp"
#include <chrono>
#include <fstream>
#include <iterator>
#include <thread>

using namespace qlib;

class JsonConfig {
private:
    static constexpr const char* defaultConfigPath = "/sdcard/Android/ctsFor8sGen4/config.json";
    static constexpr const char* defaultModePath = "/sdcard/Android/ctsFor8sGen4/mode.txt";

    std::string configPath;
    std::string modePath;
    Logger logger;

    bool readMode(std::string& mode) {
        std::ifstream file(modePath);
        if (!file.is_open()) {
            logger.Error("无法打开模式配置文件: %s", modePath.c_str());
            return false;
        }

        std::getline(file, mode);
        if (mode != "powersave" && mode != "balance" &&
            mode != "performance" && mode != "fast") {
            logger.Error("情景模式异常 当前情景模式: %s", mode.c_str());
            return false;
        }
        return true;
    }

public:
    explicit JsonConfig(const char* config = defaultConfigPath,
                        const char* mode = defaultModePath)
        : configPath(config), modePath(mode) {}

    bool readConfig(Config::ConfigSnapshot& output) {
        constexpr int maxAttempts = 5;
        json_t parsed;
        int result = 0;

        for (int attempt = 1; attempt <= maxAttempts; ++attempt) {
            std::ifstream file(configPath, std::ios::binary);
            if (!file) {
                logger.Error("无法打开json配置文件: %s", configPath.c_str());
                return false;
            }

            std::string text((std::istreambuf_iterator<char>(file)),
                             std::istreambuf_iterator<char>());
            json_t candidateJson;
            result = json::parse(&candidateJson, text.data(), text.data() + text.size());
            if (result == 0) {
                parsed = std::move(candidateJson);
                break;
            }
            if (attempt < maxAttempts) {
                std::this_thread::sleep_for(std::chrono::milliseconds(50));
            }
        }

        if (result != 0) {
            logger.Error("解析json配置文件失败 已重试%d次 错误: %d", maxAttempts, result);
            return false;
        }

        Config::ConfigSnapshot candidate;
        if (!readMode(candidate.mode)) return false;

        const char* section = "meta";
        char key[32];
        char cluster[16];

        try {
            candidate.meta.name = parsed["meta"]["name"].get<string_t>();
            candidate.meta.version = parsed["meta"]["version"].get<int>();
            candidate.meta.author = parsed["meta"]["author"].get<string_t>();
            candidate.meta.loglevel = parsed["meta"]["loglevel"].get<string_t>();

            section = "Policy";
            for (int i = 0; i < 4; ++i) {
                FastSnprintf(key, sizeof(key), "c%d", i);
                const int policy = parsed["Policy"][key].get<int>();
                if (policy != 255 && (policy < 0 || policy > 31)) {
                    logger.Error("Policy.%s 超出有效范围: %d", key, policy);
                    return false;
                }
                candidate.policy.cpuPolicy[i] = policy == 255 ? -1 : policy;
            }

            section = "Function.Cpuset";
            auto& cpusetJson = parsed["Function"]["Cpuset"];
            auto& cpuset = candidate.function.cpuset;
            cpuset.enable = cpusetJson["enable"].get<bool>();
            cpuset.topApp = cpusetJson["top_app"].get<string_t>();
            cpuset.foreground = cpusetJson["foreground"].get<string_t>();
            cpuset.background = cpusetJson["background"].get<string_t>();
            cpuset.systemBackground = cpusetJson["system_background"].get<string_t>();
            cpuset.restricted = cpusetJson["restricted"].get<string_t>();

            section = "Function.LaunchBoost";
            auto& boostJson = parsed["Function"]["LaunchBoost"];
            auto& boost = candidate.function.launchBoost;
            boost.enable = boostJson["enable"].get<bool>();
            boost.durationMs = boostJson["boost_rate_limit_ms"].get<int>();
            if (boost.enable && (boost.durationMs <= 0 || boost.durationMs > 5000)) {
                logger.Error("LaunchBoost持续时间超出有效范围: %dms", boost.durationMs);
                return false;
            }
            for (int i = 0; i < 4; ++i) {
                FastSnprintf(key, sizeof(key), "c%d", i);
                boost.boostFreq[i] = boostJson["BoostFreq"][key].get<string_t>();
                if (boost.enable && candidate.policy.cpuPolicy[i] >= 0 && boost.boostFreq[i].empty()) {
                    logger.Error("LaunchBoost.BoostFreq.%s 不能为空", key);
                    return false;
                }
            }

            candidate.function.officialMode = parsed["Function"]["OfficialMode"]["enable"].get<bool>();
            candidate.function.loadBalancing = parsed["Function"]["LoadBalancing"]["enable"].get<bool>();
            candidate.function.disableGpuBoost = parsed["Function"]["DisableGpuBoost"]["enable"].get<bool>();

            section = "Function.Scheduler";
            auto& schedulerJson = parsed["Function"]["Scheduler"];
            auto& scheduler = candidate.function.scheduler;
            scheduler.enable = schedulerJson["enable"].get<bool>();
            scheduler.energyAware = schedulerJson["sched_energy_aware"].get<bool>();
            scheduler.schedstats = schedulerJson["sched_schedstats"].get<bool>();
            scheduler.latencyNs = schedulerJson["sched_latency_ns"].get<string_t>();
            scheduler.migrationCostNs = schedulerJson["sched_migration_cost_ns"].get<string_t>();
            scheduler.minGranularityNs = schedulerJson["sched_min_granularity_ns"].get<string_t>();
            scheduler.wakeupGranularityNs = schedulerJson["sched_wakeup_granularity_ns"].get<string_t>();
            scheduler.nrMigrate = schedulerJson["sched_nr_migrate"].get<string_t>();
            scheduler.utilClampMin = schedulerJson["sched_util_clamp_min"].get<string_t>();
            scheduler.utilClampMax = schedulerJson["sched_util_clamp_max"].get<string_t>();

            section = "Function.Uclamp";
            auto& uclampJson = parsed["Function"]["Uclamp"];
            if (!uclampJson.empty()) {
                auto& uclamp = candidate.function.uclamp;
                uclamp.enable = uclampJson["enable"].get<bool>();
                uclamp.topAppMin = uclampJson["top_app_min"].get<string_t>();
                uclamp.topAppMax = uclampJson["top_app_max"].get<string_t>();
                uclamp.backgroundMin = uclampJson["background_min"].get<string_t>();
                uclamp.backgroundMax = uclampJson["background_max"].get<string_t>();
                uclamp.systemBackgroundMin = uclampJson["system_background_min"].get<string_t>();
                uclamp.systemBackgroundMax = uclampJson["system_background_max"].get<string_t>();
            }

            section = "Switch";
            auto& modeJson = parsed["Switch"][candidate.mode.c_str()];
            for (int i = 0; i < 4; ++i) {
                FastSnprintf(key, sizeof(key), "c%d", i);
                candidate.performance.minFreq[i] = modeJson["MinFreq"][key].get<string_t>();
                candidate.performance.maxFreq[i] = modeJson["MaxFreq"][key].get<string_t>();
                candidate.performance.governor[i] = modeJson["governor"][key].get<string_t>();
                if (candidate.policy.cpuPolicy[i] >= 0 &&
                    (candidate.performance.minFreq[i].empty() ||
                     candidate.performance.maxFreq[i].empty() ||
                     candidate.performance.governor[i].empty())) {
                    logger.Error("Switch.%s CPU簇%s配置不完整", candidate.mode.c_str(), key);
                    return false;
                }
            }

            for (int i = 0; i < 8; ++i) {
                FastSnprintf(key, sizeof(key), "Core%d", i);
                const int online = modeJson["CoreOnline"][key].get<int>();
                if (online != 0 && online != 1) {
                    logger.Error("Switch.%s.CoreOnline.%s 只能为0或1", candidate.mode.c_str(), key);
                    return false;
                }
                candidate.performance.online[i] = online;
            }

            for (int i = 0; i < 4; ++i) {
                FastSnprintf(cluster, sizeof(cluster), "c%d", i);
                for (int j = 1; j <= 12; ++j) {
                    FastSnprintf(key, sizeof(key), "Path%d", j);
                    candidate.schedParam[i].name[j] =
                        modeJson["SchedParam"][cluster][key].get<string_t>();
                    FastSnprintf(key, sizeof(key), "value%d", j);
                    candidate.schedParam[i].value[j] =
                        modeJson["SchedParam"][cluster][key].get<string_t>();
                }
            }
        } catch (const qlib::exception& error) {
            logger.Error("配置节点%s异常 错误消息: %d", section, error.what());
            return false;
        }

        output = std::move(candidate);
        return true;
    }
};
