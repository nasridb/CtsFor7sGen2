#pragma once

#include "LibUtils.hpp"
#include "Function.hpp"
#include "JsonConfig.hpp"
#include <poll.h>
#include <sys/timerfd.h>

class Schedule {
private:
    static constexpr const char* stateDirectory = "/sdcard/Android/ctsFor8sGen4";
    static constexpr const char* cpusetEventPath = "/dev/cpuset/top-app";

    std::vector<thread> threads;
    Function function;
    JsonConfig configLoader;
    Config::ConfigSnapshot config;
    Logger logger;
    Utils utils;
    bool boostActive = false;

    void applyConfig() {
        Config::ConfigSnapshot candidate;
        if (!configLoader.readConfig(candidate)) {
            logger.Warn("配置更新失败 继续使用上一份有效配置");
            return;
        }

        config = std::move(candidate);
        logger.setLogLevel(config.meta.loglevel);
        function.applyStatic(config);
        function.applyMode(config);
    }

    void armBoostTimer(int timerFd) {
        itimerspec timer{};
        const int durationMs = config.function.launchBoost.durationMs;
        timer.it_value.tv_sec = durationMs / 1000;
        timer.it_value.tv_nsec = (durationMs % 1000) * 1000000L;
        if (timerfd_settime(timerFd, 0, &timer, nullptr) < 0) {
            logger.Warn("LaunchBoost计时器启动失败: %d(%s)", errno, strerror(errno));
        }
    }

    void cancelBoost(int timerFd) {
        itimerspec timer{};
        timerfd_settime(timerFd, 0, &timer, nullptr);
        boostActive = false;
    }

    void triggerBoost(int timerFd) {
        if (!config.function.launchBoost.enable || timerFd < 0) return;
        if (!boostActive) {
            function.applyBoost(config);
            boostActive = true;
            logger.Debug("前台进程已切换 已触发LaunchBoost");
        }
        armBoostTimer(timerFd);
    }

    void releaseBoost(int timerFd) {
        std::uint64_t expirations = 0;
        if (read(timerFd, &expirations, sizeof(expirations)) < 0 && errno != EAGAIN) {
            logger.Warn("LaunchBoost计时器读取失败: %d(%s)", errno, strerror(errno));
        }
        if (!boostActive) return;
        boostActive = false;
        function.applyMode(config);
        logger.Debug("LaunchBoost已到期 当前模式已恢复");
    }

    bool isStateFileEvent(const inotify_event& event) const {
        if (event.len == 0) return false;
        return !strcmp(event.name, "config.json") || !strcmp(event.name, "mode.txt");
    }

    bool isTopAppEvent(const inotify_event& event) const {
        if (!(event.mask & (IN_CLOSE_WRITE | IN_MODIFY))) return false;
        if (event.len == 0) return true;
        return !strcmp(event.name, "tasks") || !strcmp(event.name, "cgroup.procs");
    }

    void eventLoop() {
        const int inotifyFd = inotify_init1(IN_CLOEXEC | IN_NONBLOCK);
        if (inotifyFd < 0) {
            logger.Error("初始化事件监听失败: %d(%s)", errno, strerror(errno));
            return;
        }

        const uint32_t stateMask = IN_CLOSE_WRITE | IN_MOVED_TO | IN_CREATE;
        const int stateWatch = inotify_add_watch(inotifyFd, stateDirectory, stateMask);
        if (stateWatch < 0) {
            logger.Error("监听配置目录失败: %d(%s)", errno, strerror(errno));
            close(inotifyFd);
            return;
        }

        int cpusetWatch = -1;
        if (config.function.launchBoost.enable) {
            cpusetWatch = inotify_add_watch(inotifyFd, cpusetEventPath,
                                            IN_CLOSE_WRITE | IN_MODIFY);
            if (cpusetWatch < 0) {
                logger.Warn("监听顶层应用切换失败 LaunchBoost暂不可用: %d(%s)",
                            errno, strerror(errno));
            } else {
                logger.Info("监听顶层应用切换事件成功");
            }
        }

        const int timerFd = timerfd_create(CLOCK_MONOTONIC, TFD_CLOEXEC | TFD_NONBLOCK);
        if (timerFd < 0) {
            logger.Warn("创建LaunchBoost计时器失败: %d(%s)", errno, strerror(errno));
        }

        pollfd descriptors[2] = {
            { inotifyFd, POLLIN, 0 },
            { timerFd, POLLIN, 0 },
        };
        char events[8192];

        while (true) {
            const int ready = poll(descriptors, 2, -1);
            if (ready < 0) {
                if (errno == EINTR) continue;
                logger.Error("事件循环异常: %d(%s)", errno, strerror(errno));
                break;
            }

            if (timerFd >= 0 && (descriptors[1].revents & POLLIN)) {
                releaseBoost(timerFd);
            }

            if (!(descriptors[0].revents & POLLIN)) continue;
            const ssize_t length = read(inotifyFd, events, sizeof(events));
            if (length < 0) {
                if (errno == EAGAIN || errno == EINTR) continue;
                logger.Error("读取调度事件失败: %d(%s)", errno, strerror(errno));
                break;
            }

            bool reload = false;
            bool boost = false;
            for (ssize_t offset = 0; offset < length;) {
                const auto* event = reinterpret_cast<const inotify_event*>(events + offset);
                if (event->wd == stateWatch && isStateFileEvent(*event)) reload = true;
                if (event->wd == cpusetWatch && isTopAppEvent(*event)) boost = true;
                offset += sizeof(inotify_event) + event->len;
            }

            if (reload) {
                if (timerFd >= 0) cancelBoost(timerFd);
                applyConfig();

                const bool needsCpusetWatch = config.function.launchBoost.enable;
                if (needsCpusetWatch && cpusetWatch < 0) {
                    cpusetWatch = inotify_add_watch(inotifyFd, cpusetEventPath,
                                                    IN_CLOSE_WRITE | IN_MODIFY);
                } else if (!needsCpusetWatch && cpusetWatch >= 0) {
                    inotify_rm_watch(inotifyFd, cpusetWatch);
                    cpusetWatch = -1;
                }
            }
            if (boost && !reload) triggerBoost(timerFd);
        }

        if (timerFd >= 0) close(timerFd);
        close(inotifyFd);
    }

    void eventTask() {
        while (true) {
            eventLoop();
            sleep(1);
            logger.Warn("正在重新建立调度事件监听");
        }
    }

    void init() {
        char processes[256] = { 0 };
        if (!utils.popenRead("pidof ctsFor8sGen4", processes, sizeof(processes))) {
            logger.Error("进程检测失败");
            exit(-1);
        }

        if (strchr(processes, ' ')) {
            logger.Error("CTS调度已经在运行(pid: %s), 当前进程(pid:%d)即将退出",
                         processes, getpid());
            exit(-1);
        }

        logger.clear_log();
        if (!configLoader.readConfig(config)) {
            logger.Error("初始化配置失败");
            exit(-1);
        }

        logger.setLogLevel(config.meta.loglevel);
        logger.Info("名称: %s", config.meta.name.c_str());
        logger.Info("版本: %d", config.meta.version);
        logger.Info("作者: %s", config.meta.author.c_str());
        logger.Info("日志等级: %s", config.meta.loglevel.c_str());
        function.applyStatic(config);
        function.applyMode(config);
    }

public:
    Schedule& operator=(Schedule&&) = delete;

    Schedule() {
        init();
        threads.emplace_back(thread(&Schedule::eventTask, this));
    }
};
