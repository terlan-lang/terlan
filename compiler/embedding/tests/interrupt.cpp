#include "terlan.h"
#include <atomic>
#include <cassert>
#include <cstdio>
#include <thread>

int main(int argc, char **argv) {
    assert(argc == 3);
    auto vm = terlan_vm_create(argv[1], argv[2]);
    auto s = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    assert(s && !terlan_session_interrupt(s));
    auto decl = terlan_eval(s, "square(x: Int): Int -> x * x.");
    assert(terlan_result_status(decl) == TERLAN_OK);
    terlan_result_free(decl);
    std::atomic<bool> ready{false};
    terlan_session_set_output(s, [](void *ctx, int32_t, const char *, size_t) {
        auto &signal = *static_cast<std::atomic<bool> *>(ctx);
        signal.store(true);
        while (signal.load()) std::this_thread::yield();
    }, &ready);
    std::atomic<bool> finished{false};
    std::thread cancel([&] {
        while (!ready && !finished) std::this_thread::yield();
        assert(ready);
        auto accepted = terlan_session_interrupt(s);
        ready = false;
        assert(accepted);
    });
    auto r = terlan_eval(s, "import std.io.Console. loop(n: Int): Int -> loop(n+1). "
                            "Console.println(\"ready\"); loop(0).");
    finished = true;
    cancel.join();
    assert(terlan_result_status(r) == TERLAN_INTERRUPTED);
    terlan_result_free(r);
    r = terlan_eval(s, "square(6) + 6");
    int64_t value;
    assert(terlan_result_int(r, &value) && value == 42);
    terlan_result_free(r);
    terlan_program_t *p = nullptr;
    r = terlan_prepare(s, TERLAN_MODULE,
        "import std.io.Console. module host.Cancel. pub main(): Unit -> Console.println(\"stop\").", &p);
    assert(terlan_result_status(r) == TERLAN_OK && p);
    terlan_result_free(r);
    terlan_session_destroy(s);
    terlan_program_set_output(p, [](void *ctx, int32_t, const char *, size_t) {
        auto accepted = terlan_program_interrupt(static_cast<terlan_program_t *>(ctx));
        assert(accepted);
    }, p);
    r = terlan_invoke(p, nullptr, 0);
    assert(terlan_result_status(r) == TERLAN_INTERRUPTED);
    terlan_result_free(r);
    r = terlan_invoke(p, nullptr, 0);
    assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
    terlan_program_destroy(p);
    std::puts("C++ interruption and reuse passed");
}
