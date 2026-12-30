#include "terlan.h"

#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static terlan_result_t *call(terlan_session_t *s, const char *name, const terlan_arg_t *args, size_t count) {
    terlan_result_t *result = terlan_call(s, name, args, count);
    assert(result);
    if (terlan_result_status(result) != TERLAN_OK) {
        fprintf(stderr, "%s -> %s\n", name, terlan_result_text(result));
        abort();
    }
    return result;
}

int main(int argc, char **argv) {
    assert(argc == 3);
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    terlan_session_t *s = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    assert(s);
    terlan_result_t *r = terlan_eval(s,
        "import std.vm.Bytes. import std.collections.List. "
        "identity(x: Int): Int -> x. twice(x: Float): Float -> x * 2.0. "
        "copy(x: String): String -> x. raw(x: Bytes): Bytes -> x. "
        "pick(flag: Bool, x: Int, y: Int): Int -> if { flag -> x; _ -> y }. "
        "total(xs: List[Int]): Int -> xs[0] + xs[1]. "
        "left(pair: {Int, Int}): Int -> let {a, _} = pair; a. "
        "zero(): Int -> 0.");
    if (terlan_result_kind(r) != TERLAN_DEFINED) {
        fprintf(stderr, "%s\n", terlan_result_text(r));
        return 1;
    }
    terlan_result_free(r);

    int64_t n;
    r = call(s, "zero", NULL, 0);
    assert(terlan_result_int(r, &n) && n == 0);
    terlan_result_free(r);
    terlan_arg_t args[] = {{TERLAN_BOOL, {.boolean = 0}},
                           {TERLAN_INT, {.integer = 17}}, {TERLAN_INT, {.integer = 25}}};
    r = call(s, "pick", args, 3);
    assert(terlan_result_int(r, &n) && n == 25);
    terlan_result_free(r);

    terlan_arg_t group = {TERLAN_LIST, {.buffer = {args + 1, 2}}};
    r = call(s, "total", &group, 1);
    assert(terlan_result_int(r, &n) && n == 42);
    terlan_result_free(r);
    group.kind = TERLAN_TUPLE;
    r = call(s, "left", &group, 1);
    assert(terlan_result_int(r, &n) && n == 17);
    terlan_result_free(r);

    terlan_arg_t min = {TERLAN_INT, {.integer = INT64_MIN}};
    r = call(s, "identity", &min, 1);
    assert(terlan_result_int(r, &n) && n == INT64_MIN);
    terlan_result_free(r);
    terlan_arg_t f = {TERLAN_FLOAT, {.floating = -2.0}};
    r = call(s, "twice", &f, 1);
    double d;
    assert(terlan_result_float(r, &d) && d == -4.0);
    terlan_result_free(r);

    const char message[] = "α\0\n\"\\${1 / 0}.";
    terlan_arg_t str = {TERLAN_STRING, {.buffer = {message, sizeof message - 1}}};
    r = call(s, "copy", &str, 1);
    assert(terlan_result_length(r) == sizeof message - 1);
    assert(!memcmp(message, terlan_result_data(r), sizeof message - 1));
    terlan_result_free(r);
    const unsigned char bytes[] = {0, 1, 127, 128, 255};
    terlan_arg_t input = {TERLAN_BYTES, {.buffer = {bytes, sizeof bytes}}};
    r = call(s, "raw", &input, 1);
    assert(terlan_result_length(r) == sizeof bytes && !memcmp(bytes, terlan_result_data(r), sizeof bytes));
    terlan_result_free(r);

    f.value.floating = NAN;
    r = terlan_call(s, "twice", &f, 1);
    assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
    r = terlan_call(s, "zero(); zero", NULL, 0);
    assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
    r = terlan_call(s, "identity", &str, 1);
    assert(terlan_result_status(r) == TERLAN_COMPILE_ERROR);
    terlan_result_free(r);
    terlan_session_destroy(s);
    puts("Typed calls passed");
}
