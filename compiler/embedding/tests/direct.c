#include "terlan.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static void check(terlan_result_t *r) {
    if (terlan_result_status(r) != TERLAN_OK && r) fprintf(stderr, "%s\n", terlan_result_text(r));
    assert(terlan_result_status(r) == TERLAN_OK);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    terlan_session_t *s = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    terlan_result_t *r = terlan_eval(s,
        "import std.vm.Bytes. "
        "sample(n: Int, x: Float, yes: Bool, text: String, data: Bytes): {Int, Float, Bool, String, Bytes} -> "
        "{n, x * 2.0, yes, text, data}. zero(): Int -> 0. diff(a: Int, b: Int): Int -> a - b.");
    check(r);
    terlan_result_free(r);

    terlan_program_t *p = NULL;
    r = terlan_prepare_call(s, "zero", NULL, 0, &p);
    check(r);
    terlan_result_free(r);
    r = terlan_invoke_call(p, NULL, 0);
    check(r);
    int64_t n;
    assert(terlan_result_int(r, &n) && n == 0);
    terlan_result_free(r);
    terlan_program_destroy(p);

    const terlan_kind_t pair[] = {TERLAN_INT, TERLAN_INT};
    r = terlan_prepare_call(s, "diff", pair, 2, &p);
    check(r);
    terlan_result_free(r);
    terlan_arg_t numbers[] = {{TERLAN_INT, {.integer = 8}}, {TERLAN_INT, {.integer = 5}}};
    r = terlan_invoke_call(p, numbers, 2);
    check(r);
    assert(terlan_result_int(r, &n) && n == 3);
    terlan_result_free(r);
    terlan_program_destroy(p);

    const terlan_kind_t signature[] = {TERLAN_INT, TERLAN_FLOAT, TERLAN_BOOL, TERLAN_STRING, TERLAN_BYTES};
    r = terlan_prepare_call(s, "sample", signature, 5, &p);
    check(r);
    terlan_result_free(r);
    terlan_session_destroy(s);
    assert(p);
    const char message[] = "λ\0${4/0}";
    unsigned char data[4096] = {0, 0xff, 1};
    terlan_arg_t args[] = {{TERLAN_INT, {.integer = INT64_MIN}},
                           {TERLAN_FLOAT, {.floating = -0.75}},
                           {TERLAN_BOOL, {.boolean = 1}},
                           {TERLAN_STRING, {.buffer = {message, sizeof message - 1}}},
                           {TERLAN_BYTES, {.buffer = {data, sizeof data}}}};
    for (int i = 0; i < 4; ++i) {
        args[0].value.integer = i ? INT64_C(65534) + i : INT64_MIN;
        args[2].value.boolean = i % 2;
        data[1] = (unsigned char)(255 - i);
        r = terlan_invoke_call(p, args, 5);
        check(r);
        assert(terlan_result_count(r) == 5);
        double x;
        int32_t yes;
        assert(terlan_result_int(terlan_result_child(r, 0), &n) && n == args[0].value.integer);
        assert(terlan_result_float(terlan_result_child(r, 1), &x) && x == -1.5);
        assert(terlan_result_bool(terlan_result_child(r, 2), &yes) && yes == i % 2);
        const terlan_result_t *text = terlan_result_child(r, 3);
        const terlan_result_t *bytes = terlan_result_child(r, 4);
        assert(terlan_result_length(text) == sizeof message - 1);
        assert(!memcmp(terlan_result_data(text), message, sizeof message - 1));
        assert(terlan_result_length(bytes) == sizeof data);
        assert(!memcmp(terlan_result_data(bytes), data, sizeof data));
        terlan_result_free(r);
        r = terlan_invoke_call(p, args, 4);
        assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
        terlan_result_free(r);
        terlan_arg_t saved = args[0];
        args[0] = args[1];
        r = terlan_invoke_call(p, args, 5);
        assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
        terlan_result_free(r);
        args[0] = saved;
    }
    terlan_program_destroy(p);
    puts("Direct calls with precompiled arguments passed");
}
