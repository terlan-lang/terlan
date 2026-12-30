#include "terlan.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static terlan_result_t *run(terlan_session_t *session, const char *code, int status, int kind) {
    terlan_result_t *result = terlan_eval(session, code);
    assert(result);
    if (terlan_result_status(result) != status || terlan_result_kind(result) != kind) {
        fprintf(stderr, "%s -> status %d, kind %d\n", code, terlan_result_status(result), terlan_result_kind(result));
        fwrite(terlan_result_data(result), 1, terlan_result_length(result), stderr);
        fputc('\n', stderr);
        abort();
    }
    return result;
}

struct console {
    char text[3][128];
    size_t size[3];
};

static void receive(void *context, int32_t stream, const char *bytes, size_t count) {
    struct console *console = context;
    assert(stream == TERLAN_STDOUT || stream == TERLAN_STDERR);
    assert(console->size[stream] + count < sizeof console->text[stream]);
    memcpy(console->text[stream] + console->size[stream], bytes, count);
    console->size[stream] += count;
}

int main(int argc, char **argv) {
    assert(argc == 3 && terlan_abi_version() == TERLAN_ABI_VERSION);
    assert(!terlan_vm_create(NULL, argv[2]));
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    assert(vm);
    terlan_session_t *s = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    assert(s);
    terlan_result_free(run(s, NULL, TERLAN_HOST_ERROR, TERLAN_NONE));
    char *oversized = malloc((1u << 20) + 2);
    assert(oversized);
    memset(oversized, 'x', (1u << 20) + 1);
    oversized[(1u << 20) + 1] = 0;
    terlan_result_free(run(s, oversized, TERLAN_HOST_ERROR, TERLAN_NONE));
    free(oversized);
    terlan_result_free(run(s, "square(x: Int): Int -> x * x.", TERLAN_OK, TERLAN_DEFINED));
    terlan_session_t *branch = terlan_session_clone(s);
    assert(branch);
    terlan_result_t *answer = run(s, "square(12)", TERLAN_OK, TERLAN_INT);
    int64_t n = 0;
    assert(terlan_result_int(answer, &n) && n == 144);
    terlan_result_t *module = terlan_run_module(s,
        "module api.Main. square(x: Int): Int -> x + 1. pub main(): Int -> square(12).", NULL, 0);
    assert(terlan_result_int(module, &n) && n == 13);
    terlan_result_free(module);
    double f = -1;
    assert(!terlan_result_float(answer, &f) && f == -1);

    terlan_result_t *r = run(s, "4 / 0", TERLAN_RUNTIME_ERROR, TERLAN_NONE);
    size_t start, stop;
    assert(strstr(terlan_result_text(r), "Cell.terls:1:1"));
    assert(terlan_result_span(r, &start, &stop) && start == 0 && stop == 5);
    terlan_result_free(r);
    r = run(s, "unknown(1)", TERLAN_COMPILE_ERROR, TERLAN_NONE);
    assert(terlan_result_span(r, &start, &stop) && start < stop && stop <= strlen("unknown(1)"));
    terlan_result_free(r);
    terlan_result_free(run(s, "failed(): Int -> 3. 4 / 0.", TERLAN_RUNTIME_ERROR, TERLAN_NONE));
    terlan_result_free(run(s, "failed()", TERLAN_COMPILE_ERROR, TERLAN_NONE));
    r = run(s, "square(4) == 16", TERLAN_OK, TERLAN_BOOL);
    int32_t b = 0;
    assert(terlan_result_bool(r, &b) && b);
    terlan_result_free(r);
    terlan_session_reset(s);
    terlan_result_free(run(s, "square(2)", TERLAN_COMPILE_ERROR, TERLAN_NONE));
    r = run(branch, "square(2)", TERLAN_OK, TERLAN_INT);
    assert(terlan_result_int(r, &n) && n == 4);
    terlan_result_free(r);
    terlan_session_destroy(branch);

    struct console c = {0};
    terlan_session_set_output(s, receive, &c);
    r = run(s, "import std.io.Console. Console.println(\"TL1 int 0 42 -1 -1\"); "
               "Console.eprintln(\"test\"); \"α\\nβ\".", TERLAN_OK, TERLAN_STRING);
    assert(!strcmp(terlan_result_text(r), "α\nβ"));
    terlan_result_free(r);
    r = run(s, "-1.0 / 3.0", TERLAN_OK, TERLAN_FLOAT);
    assert(terlan_result_float(r, &f) && f == -1.0 / 3.0);
    terlan_result_free(r);
    assert(!strcmp(c.text[TERLAN_STDOUT], "TL1 int 0 42 -1 -1\n"));
    assert(!strcmp(c.text[TERLAN_STDERR], "test\n"));

    terlan_session_reset(s);
    r = run(s, "import std.vm.Bytes. Bytes.from_list([137,80,78,71,0,255]).", TERLAN_OK, TERLAN_BYTES);
    const unsigned char expected[] = {137,80,78,71,0,255};
    assert(!terlan_result_text(r) && terlan_result_length(r) == sizeof expected);
    assert(!memcmp(terlan_result_data(r), expected, sizeof expected));
    terlan_result_free(r);
    terlan_session_reset(s);
    const char input[] = "1 / 0.\n\"not source\"";
    r = terlan_eval_with_input(s, "import std.system.Arguments. import std.core.Option.{Some}. "
        "case Arguments.get(0) { Some(data) -> data; _ -> \"\" }.", input, sizeof input - 1);
    assert(terlan_result_kind(r) == TERLAN_STRING);
    assert(terlan_result_length(r) == sizeof input - 1 && !memcmp(terlan_result_data(r), input, sizeof input - 1));
    terlan_result_free(r);
    r = run(s, "Arguments.count()", TERLAN_OK, TERLAN_INT);
    assert(terlan_result_int(r, &n) && n == 0);
    terlan_result_free(r);
    terlan_session_destroy(s);
    assert(!strcmp(terlan_result_text(answer), "144"));
    terlan_result_free(answer);
    puts("C embedding checks passed");
}
