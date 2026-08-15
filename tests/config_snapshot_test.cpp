#include "JsonConfig.hpp"
#include <cstdio>

static bool unchanged(const Config::ConfigSnapshot& config,
                      int version, int policy, const string_t& maxFreq) {
    return config.mode == "balance" &&
           config.meta.version == version &&
           config.policy.cpuPolicy[3] == policy &&
           !strcmp(config.performance.maxFreq[3].c_str(), maxFreq.c_str());
}

int main(int argc, char** argv) {
    if (argc != 6) return 2;

    Config::ConfigSnapshot config;
    JsonConfig valid(argv[1], argv[2]);
    if (!valid.readConfig(config)) return 3;
    if (config.mode != "balance" || config.policy.cpuPolicy[3] != 7 ||
        config.function.launchBoost.durationMs != 48) return 4;

    const int version = config.meta.version;
    const int policy = config.policy.cpuPolicy[3];
    const string_t maxFreq = config.performance.maxFreq[3];

    JsonConfig malformed(argv[3], argv[2]);
    if (malformed.readConfig(config) || !unchanged(config, version, policy, maxFreq)) return 5;

    JsonConfig missingField(argv[4], argv[2]);
    if (missingField.readConfig(config) || !unchanged(config, version, policy, maxFreq)) return 6;

    JsonConfig invalidMode(argv[1], argv[5]);
    if (invalidMode.readConfig(config) || !unchanged(config, version, policy, maxFreq)) return 7;

    std::puts("config snapshot tests passed");
    return 0;
}
