#pragma once

#include <string>
#include "Json/string.hpp"

using string_t = qlib::string_t;

namespace Config {
    struct MetaConfig {
        string_t name;
        int version = -1;
        string_t author;
        string_t loglevel;
    };

    struct PolicyConfig {
        int cpuPolicy[4] = { -1, -1, -1, -1 };
    };

    struct CpusetConfig {
        bool enable = false;
        string_t topApp;
        string_t foreground;
        string_t background;
        string_t systemBackground;
        string_t restricted;
    };

    struct LaunchBoostConfig {
        bool enable = false;
        int durationMs = 0;
        string_t boostFreq[4];
    };

    struct SchedulerConfig {
        bool enable = false;
        bool energyAware = false;
        bool schedstats = false;
        string_t latencyNs;
        string_t migrationCostNs;
        string_t minGranularityNs;
        string_t wakeupGranularityNs;
        string_t nrMigrate;
        string_t utilClampMin;
        string_t utilClampMax;
    };

    struct UclampConfig {
        bool enable = false;
        string_t topAppMin;
        string_t topAppMax;
        string_t backgroundMin;
        string_t backgroundMax;
        string_t systemBackgroundMin;
        string_t systemBackgroundMax;
    };

    struct FunctionConfig {
        CpusetConfig cpuset;
        LaunchBoostConfig launchBoost;
        SchedulerConfig scheduler;
        UclampConfig uclamp;
        bool officialMode = false;
        bool loadBalancing = false;
        bool disableGpuBoost = false;
    };

    struct PerformanceConfig {
        int online[8] = { -1, -1, -1, -1, -1, -1, -1, -1 };
        string_t minFreq[4];
        string_t maxFreq[4];
        string_t governor[4];
    };

    struct SchedParam {
        string_t name[13];
        string_t value[13];
    };

    struct ConfigSnapshot {
        MetaConfig meta;
        PolicyConfig policy;
        FunctionConfig function;
        PerformanceConfig performance;
        SchedParam schedParam[4];
        std::string mode;
    };
}
