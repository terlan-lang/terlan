#include "terlan.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check(terlan_result_t *r) {
    if (terlan_result_status(r) != TERLAN_OK) {
        fprintf(stderr, "%s\n", r ? terlan_result_text(r) : "allocation failed");
        abort();
    }
}

static void rejected(terlan_vm_t *vm, unsigned char *image, size_t n) {
    terlan_library_t *lib = NULL;
    terlan_result_t *r = terlan_load_library(vm, image, n, &lib);
    assert(r && !lib && terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    assert(vm);
    FILE *f = fopen(argv[3], "rb");
    assert(f);
    unsigned char image[65536];
    size_t n = fread(image, 1, sizeof image, f);
    assert(feof(f) && n > 6 && n < sizeof image);
    fclose(f);
    rejected(vm, image, n - 1);
    image[n] = 0;
    rejected(vm, image, n + 1);
    image[5]++; /* TLIB contract version */
    rejected(vm, image, n);
    image[5]--;
    terlan_program_t *app = NULL;
    terlan_result_t *r = terlan_load_image(vm, image, n, &app);
    assert(r && !app && terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);

    terlan_library_t *lib = NULL;
    r = terlan_load_library(vm, image, n, &lib);
    check(r);
    assert(lib && terlan_result_kind(r) == TERLAN_DEFINED);
    terlan_result_free(r);
    terlan_vm_destroy(vm);
    memset(image, 0, sizeof image);

    assert(terlan_library_count(lib) == 6);
    assert(!terlan_library_find(lib, "inventory.Stock.shortfall"));
    assert(!terlan_library_find(lib, "inventory.Stock.internal_only"));
    assert(!terlan_library_find(lib, "reorder"));
    assert(!terlan_library_export(lib, 6));
    const terlan_export_t *order = terlan_library_find(lib, "inventory.Stock.reorder");
    assert(order && order == terlan_library_export(lib, 0));
    assert(!strcmp(terlan_export_name(order), "inventory.Stock.reorder"));
    assert(terlan_export_arity(order) == 2 && terlan_export_return(order) == TERLAN_INT);
    assert(terlan_export_parameter(order, 0) == TERLAN_INT);
    assert(terlan_export_parameter(order, 2) == TERLAN_NONE);
    const terlan_export_t *label = terlan_library_export(lib, 1);
    assert(terlan_export_parameter(label, 0) == TERLAN_STRING && terlan_export_return(label) == TERLAN_STRING);
    terlan_arg_t args[] = {{TERLAN_STRING, {.buffer = {"ABC", 3}}},
                           {TERLAN_INT, {.integer = 3}}, {TERLAN_INT, {.integer = 9}}};
    r = terlan_export_call(order, args, 2);
    assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);
    r = terlan_export_call(label, args, 2);
    assert(terlan_result_status(r) == TERLAN_HOST_ERROR);
    terlan_result_free(r);

    int64_t value;
    for (int i = 0; i < 12; ++i) {
        args[1].value.integer = i;
        r = terlan_export_call(order, args + 1, 2);
        check(r);
        assert(terlan_result_int(r, &value) && value == (i < 9 ? 9 - i : 0));
        terlan_result_free(r);
    }
    const terlan_export_t *divide = terlan_library_find(lib, "test.Scalars.divide");
    args[2].value.integer = 0;
    r = terlan_export_call(divide, args + 1, 2);
    assert(terlan_result_status(r) == TERLAN_RUNTIME_ERROR);
    terlan_result_free(r);
    args[2].value.integer = 2;
    r = terlan_export_call(divide, args + 1, 2);
    check(r);
    assert(terlan_result_int(r, &value) && value == 5);
    terlan_result_free(r);
    int32_t yes;
    r = terlan_export_call(terlan_library_find(lib, "test.Scalars.enabled"), NULL, 0);
    check(r);
    assert(terlan_result_bool(r, &yes) && yes);
    terlan_result_free(r);
    terlan_arg_t mixed[] = {{TERLAN_FLOAT, {.floating = -1.25}}, {TERLAN_BOOL, {.boolean = 1}}};
    r = terlan_export_call(terlan_library_find(lib, "test.Scalars.rate"), mixed, 2);
    check(r);
    double x;
    assert(terlan_result_float(r, &x) && x == -2.5);
    terlan_result_free(r);
    unsigned char raw[] = {0, 0xff, 0x7f};
    terlan_arg_t bytes = {TERLAN_BYTES, {.buffer = {raw, sizeof raw}}};
    r = terlan_export_call(terlan_library_find(lib, "test.Scalars.echo"), &bytes, 1);
    check(r);
    assert(terlan_result_length(r) == sizeof raw && !memcmp(terlan_result_data(r), raw, sizeof raw));
    terlan_result_free(r);
    args[1].value.integer = 3;
    args[2].value.integer = 12;
    r = terlan_export_call(label, args, 3);
    check(r);
    terlan_library_destroy(lib);
    assert(!strcmp(terlan_result_text(r), "ABC order 9"));
    terlan_result_free(r);
    puts("Precompiled library, export signatures, calls and recovery passed");
}
