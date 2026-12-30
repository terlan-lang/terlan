#pragma once

#include "result.hpp"
#include <atomic>
#include <cerrno>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/inotify.h>
#include <sys/wait.h>

struct terlan_vm {
    std::string worker, platform;
};

namespace embedding {
enum class Phase { idle, running, interrupted };

struct Directory {
    char name[32] = "/tmp/terlan-eval-XXXXXX";

    Directory() {
        if (!mkdtemp(name)) throw std::runtime_error("Cannot create evaluation directory");
    }
    ~Directory() {
        for (auto file : {"source", "base", "input", "post", "request", "result"}) {
            char path[64];
            snprintf(path, sizeof path, "%s/%s", name, file);
            unlink(path);
        }
        rmdir(name);
    }
    std::string path(const char *file) const { return std::string(name) + "/" + file; }

    void write(const char *file, std::string_view bytes) {
        int fd = open(path(file).c_str(), O_WRONLY | O_CLOEXEC | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
        if (fd < 0) throw std::runtime_error("Cannot open Terlan request");
        while (!bytes.empty()) {
            ssize_t n = ::write(fd, bytes.data(), bytes.size());
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) {
                close(fd);
                throw std::runtime_error("Cannot write Terlan request");
            }
            bytes.remove_prefix(n);
        }
        if (close(fd)) throw std::runtime_error("Cannot close Terlan request");
    }
};

// This inode stays private to its owner. Publishing a hard link into the
// worker directory avoids a host-side write or copy on repeated invocation.
class Input {
    Directory dir;
public:
    const std::string path = dir.path("input");
    const size_t size;
    void *address;

    explicit Input(size_t length) : size(length) {
        int fd = open(path.c_str(), O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, 0600);
        if (fd < 0) throw std::runtime_error("Cannot create input mapping");
        address = posix_fallocate(fd, 0, size) ? MAP_FAILED
            : mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        close(fd);
        if (address == MAP_FAILED) throw std::runtime_error("Cannot map Terlan input");
    }
    Input(const Input &) = delete;
    Input &operator=(const Input &) = delete;
    ~Input() { munmap(address, size); }
};

struct Pipe {
    int fd[2];
    Pipe() {
        if (pipe2(fd, O_CLOEXEC)) throw std::runtime_error("Cannot open output pipe");
        for (auto &end : fd) {
            if (end > STDERR_FILENO) continue;
            int copy = fcntl(end, F_DUPFD_CLOEXEC, 3);
            if (copy < 0) {
                close(fd[0]);
                close(fd[1]);
                throw std::runtime_error("Cannot reserve output pipe");
            }
            close(end);
            end = copy;
        }
        if (fcntl(fd[0], F_SETFL, O_NONBLOCK) < 0) {
            close(fd[0]);
            close(fd[1]);
            throw std::runtime_error("Cannot set pipe mode");
        }
    }
    void close_writer() {
        close(fd[1]);
        fd[1] = -1;
    }
    ~Pipe() {
        close(fd[0]);
        if (fd[1] >= 0) close(fd[1]);
    }
};

struct Watch {
    int fd;
    explicit Watch(const char *path) : fd(inotify_init1(IN_CLOEXEC | IN_NONBLOCK)) {
        if (fd < 0 || inotify_add_watch(fd, path, IN_CLOSE_WRITE) < 0) {
            if (fd >= 0) close(fd);
            throw std::runtime_error("Cannot watch Terlan replies");
        }
    }
    ~Watch() { close(fd); }

    bool completed() {
        alignas(inotify_event) char buffer[4096];
        ssize_t size = read(fd, buffer, sizeof buffer);
        if (size < 0 && (errno == EAGAIN || errno == EINTR)) return false;
        if (size <= 0) throw std::runtime_error("Cannot watch Terlan replies");
        for (ssize_t i = 0; i < size;) {
            auto event = reinterpret_cast<const inotify_event *>(buffer + i);
            if (event->mask & (IN_Q_OVERFLOW | IN_IGNORED))
                throw std::runtime_error("Lost Terlan reply notification");
            if (event->len && !strcmp(event->name, "result")) return true;
            i += sizeof(inotify_event) + event->len;
        }
        return false;
    }
};

class Worker {
    Directory dir;
    Pipe out, err;
    Watch watch{dir.name};
    pid_t pid = -1;

public:
    Worker(terlan_vm &vm, const std::string &prior) {
        dir.write("base", prior);
        std::string parent = "/proc/" + std::to_string(getpid());
        char *args[] = {vm.worker.data(), vm.platform.data(), dir.name, parent.data(), nullptr};
        char *env[] = {nullptr};
        posix_spawn_file_actions_t actions;
        if (posix_spawn_file_actions_init(&actions)) throw std::runtime_error("Cannot initialize spawn");
        bool failed = posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
            || posix_spawn_file_actions_adddup2(&actions, out.fd[1], 1)
            || posix_spawn_file_actions_adddup2(&actions, err.fd[1], 2)
            || posix_spawn_file_actions_addclosefrom_np(&actions, 3)
            || posix_spawn(&pid, args[0], &actions, nullptr, args, env);
        posix_spawn_file_actions_destroy(&actions);
        if (failed) throw std::runtime_error("Cannot launch Terlan evaluator");
        out.close_writer();
        err.close_writer();
    }

    ~Worker() {
        int status;
        pid_t rc;
        do { rc = waitpid(pid, &status, WNOHANG); } while (rc < 0 && errno == EINTR);
        if (rc == 0) {
            kill(pid, SIGKILL);
            while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
        }
    }

    std::string request(const char *mode, std::string_view source, const char *data, size_t count,
                        const Input *mapped, terlan_output_fn output, void *ctx, std::atomic<Phase> &phase, terlan_result &r) {
        if (strcmp(mode, "invoke") && strcmp(mode, "call") && strcmp(mode, "export")) dir.write("source", source);
        auto input = dir.path("input");
        if (unlink(input.c_str()) && errno != ENOENT) throw std::runtime_error("Cannot clear Terlan input");
        if (mapped) {
            if (link(mapped->path.c_str(), input.c_str())) throw std::runtime_error("Cannot share Terlan input");
        } else if (data) dir.write("input", {data, count});
        dir.write("post", mode);
        if (rename(dir.path("post").c_str(), dir.path("request").c_str()))
            throw std::runtime_error("Cannot submit Terlan request");

        // A reply closes after all output writes. Drain both pipes again on
        // completion, even when poll only reported the file notification.
        pollfd descriptors[] = {{out.fd[0], POLLIN, 0}, {err.fd[0], POLLIN, 0}, {watch.fd, POLLIN, 0}};
        size_t remaining = payload_limit;
        bool complete = false;
        while (!complete) {
            if (phase.load() == Phase::interrupted) return {};
            if (poll(descriptors, 3, 20) < 0) {
                if (errno == EINTR) continue;
                throw std::runtime_error("Cannot poll guest output");
            }
            complete = descriptors[2].revents && watch.completed();
            for (int i = 0; i < 2; ++i) {
                if (!complete && !descriptors[i].revents) continue;
                do {
                    if (phase.load() == Phase::interrupted) return {};
                    char chunk[8192];
                    ssize_t n = read(descriptors[i].fd, chunk, sizeof chunk);
                    if (n < 0 && errno == EINTR) continue;
                    if (n < 0 && errno == EAGAIN) break;
                    if (n <= 0) throw std::runtime_error("Terlan evaluator stopped");
                    if (size_t(n) > remaining) throw std::runtime_error("Console output exceeds 8 MiB");
                    remaining -= n;
                    if (output) output(ctx, i ? TERLAN_STDERR : TERLAN_STDOUT, chunk, n);
                } while (complete);
            }
        }
        if ((data || mapped) && unlink(input.c_str())) throw std::runtime_error("Cannot release Terlan input");
        return Reader().parse(r, dir.path("result").c_str(), source.size());
    }
};
}
