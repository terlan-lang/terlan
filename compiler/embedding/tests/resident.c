#include "terlan.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void ok(terlan_result_t *r) {
    if (!r || terlan_result_status(r) != TERLAN_OK) {
        fprintf(stderr, "Unexpected failure: %s\n", r ? terlan_result_text(r) : "allocation failed");
        abort();
    }
}

static int64_t integer(const terlan_result_t *r) {
    int64_t value;
    assert(terlan_result_int(r, &value));
    return value;
}

static terlan_program_t *prepare(terlan_session_t *s, int mode, const char *code) {
    terlan_program_t *program = NULL;
    terlan_result_t *r = terlan_prepare(s, mode, code, &program);
    ok(r);
    assert(program && terlan_result_kind(r) == TERLAN_DEFINED);
    terlan_result_free(r);
    return program;
}

static void test_capture(terlan_session_t *s) {
    // Each call gets different launch arguments but exactly the same timestamp.
    // Recompiling and rerunning the initializer would change the timestamp.
    terlan_program_t *p = prepare(s, TERLAN_CLOSURE,
        "import std.system.Arguments. import std.time.Clock. "
        "import std.core.Option.{Some}. module host.Capture. "
        "pub main(): () -> {Int, String} -> let seed = Clock.unix_time_ns(); "
        "() -> {seed, case Arguments.get(0) { Some(data) -> data; _ -> \"\" }}.");
    terlan_result_t *first = terlan_invoke(p, "first", 5);
    ok(first);
    assert(terlan_result_kind(first) == TERLAN_TUPLE && terlan_result_count(first) == 2);
    int64_t seed = integer(terlan_result_child(first, 0));
    assert(seed > 0);
    for (int i = 0; i < 50; ++i) {
        terlan_result_t *r = terlan_invoke(p, "next", 4);
        ok(r);
        assert(integer(terlan_result_child(r, 0)) == seed);
        assert(!strcmp(terlan_result_text(terlan_result_child(r, 1)), "next"));
        terlan_result_free(r);
    }
    terlan_program_destroy(p);
    assert(!strcmp(terlan_result_text(terlan_result_child(first, 1)), "first"));
    terlan_result_free(first);
}

static void test_mapping(terlan_session_t *s) {
    terlan_program_t *p = prepare(s, TERLAN_SCRIPT,
        "import std.system.Arguments. import std.core.Option.{Some}. import std.vm.Bytes. "
        "Bytes.from_utf8(case Arguments.get(0) { Some(data) -> data; _ -> \"\" }).");
    const size_t length = 262144;
    assert(!terlan_buffer_create(0) && !terlan_buffer_create(8388609));
    terlan_buffer_t *b = terlan_buffer_create(length);
    assert(b && terlan_buffer_length(b) == length);
    char *data = terlan_buffer_data(b);
    memset(data, 'a', length);
    terlan_result_t *first = terlan_invoke_buffer(p, b);
    ok(first);
    assert(terlan_result_kind(first) == TERLAN_BYTES && terlan_result_length(first) == length);
    const char *view = terlan_result_data(first);
    assert(!memcmp(view, data, length));
    memset(data, 'b', length);
    terlan_result_t *second = terlan_invoke_buffer(p, b);
    ok(second);
    assert(terlan_result_length(second) == length && !memcmp(terlan_result_data(second), data, length));
    terlan_result_t *third = terlan_invoke(p, "c", 1);
    ok(third);
    assert(terlan_result_length(third) == 1 && data[0] == 'b');
    terlan_buffer_destroy(b);
    terlan_program_destroy(p);
    assert(view[0] == 'a' && view[length - 1] == 'a');
    assert(((const char *)terlan_result_data(second))[length - 1] == 'b');
    terlan_result_free(first);
    terlan_result_free(second);
    terlan_result_free(third);
}

static void test_structures(terlan_session_t *s) {
    terlan_result_t *r = terlan_eval(s,
        "import std.core.Option.{Some}. import std.vm.Bytes. import std.collections.{Map, Set}. "
        "struct Row {name: String, value: Int}. "
        "{[Row(\"a\", 1), Row(\"b\", -300)], Some(true), Bytes.from_list([0,255]), 4294967296, "
        "Map[Int, String]({7, \"seven\"}), Set[Int](3, 1)}.");
    ok(r);
    assert(terlan_result_count(r) == 6 && !terlan_result_child(r, 6));
    const terlan_result_t *map = terlan_result_child(r, 4);
    assert(terlan_result_kind(map) == TERLAN_MAP && terlan_result_count(map) == 1);
    const terlan_result_t *pair = terlan_result_child(map, 0);
    assert(terlan_result_kind(pair) == TERLAN_TUPLE && terlan_result_count(pair) == 2);
    assert(integer(terlan_result_child(pair, 0)) == 7);
    assert(!strcmp(terlan_result_text(terlan_result_child(pair, 1)), "seven"));
    const terlan_result_t *set = terlan_result_child(r, 5);
    assert(terlan_result_kind(set) == TERLAN_SET && terlan_result_count(set) == 2);
    assert(integer(terlan_result_child(set, 0)) + integer(terlan_result_child(set, 1)) == 4);
    const terlan_result_t *rows = terlan_result_child(r, 0);
    assert(terlan_result_kind(rows) == TERLAN_LIST && terlan_result_count(rows) == 2);
    const terlan_result_t *row = terlan_result_child(rows, 1);
    assert(terlan_result_kind(row) == TERLAN_RECORD && terlan_result_count(row) == 2);
    assert(!strcmp(terlan_result_text(terlan_result_child(row, 0)), "b"));
    assert(integer(terlan_result_child(row, 1)) == -300);
    const terlan_result_t *variant = terlan_result_child(r, 1);
    assert(terlan_result_kind(variant) == TERLAN_VARIANT);
    int32_t value;
    assert(terlan_result_bool(terlan_result_child(variant, 0), &value) && value);
    assert(integer(terlan_result_child(r, 3)) == INT64_C(4294967296));
    const terlan_result_t *blob = terlan_result_child(r, 2);
    const unsigned char *view = terlan_result_data(blob);
    assert(terlan_result_length(blob) == 2);
    terlan_session_reset(s);
    assert(view[0] == 0 && view[1] == 255);
    terlan_result_free(r);
}

static void test_image(terlan_vm_t *vm, const char *file) {
    FILE *stream = fopen(file, "rb");
    assert(stream);
    unsigned char image[65536];
    size_t size = fread(image, 1, sizeof image, stream);
    assert(feof(stream) && size > 1);
    fclose(stream);
    terlan_program_t *p = NULL;
    terlan_result_t *r = terlan_load_image(vm, image, size - 1, &p);
    assert(!p && terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
    r = terlan_load_image(vm, image, size, &p);
    ok(r);
    terlan_result_free(r);
    memset(image, 0, size);
    for (int i = 0; i < 2; ++i) {
        r = terlan_invoke(p, i ? "ok" : NULL, i ? 2 : 0);
        ok(r);
        assert(integer(r) == 42 + i);
        terlan_result_free(r);
    }
    terlan_program_destroy(p);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    assert(vm);
    test_image(vm, argv[3]);
    terlan_session_t *s = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    assert(s);
    test_capture(s);
    test_structures(s);
    test_mapping(s);
    terlan_program_t *p = NULL;
    terlan_result_t *r = terlan_prepare(s, TERLAN_SCRIPT, "missing(1).", &p);
    assert(!p && terlan_result_status(r) == TERLAN_COMPILE_ERROR);
    terlan_result_free(r);
    p = prepare(s, TERLAN_MODULE,
        "import std.system.Arguments. module host.Div. pub main(): Int -> 42 div Arguments.count().");
    r = terlan_invoke(p, NULL, 0);
    assert(terlan_result_status(r) == TERLAN_RUNTIME_ERROR);
    terlan_result_free(r);
    r = terlan_invoke(p, "x", 1);
    ok(r);
    assert(integer(r) == 42);
    terlan_result_free(r);
    terlan_program_destroy(p);

    r = terlan_eval(s, "inc(x: Int): Int -> x + 1.");
    ok(r);
    terlan_result_free(r);
    p = prepare(s, TERLAN_SCRIPT, "inc(9).");
    terlan_session_destroy(s);
    r = terlan_invoke(p, NULL, 0);
    ok(r);
    assert(integer(r) == 10);
    terlan_result_free(r);
    terlan_program_destroy(p);
    puts("Persistent programs, captures, portable images and nested results passed");
}
