#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct { int64_t count; } Counter;

static int32_t counter_open(int64_t initial, Counter **out) {
    *out = malloc(sizeof **out);
    if (!*out) return 1;
    (*out)->count = initial;
    return 0;
}

static int64_t counter_value(Counter *counter, int64_t unit) {
    return counter->count * unit;
}

static void counter_drop(Counter *counter) {
    free(counter);
}

// A single-use actor-local worker. Never expose a pointer to the client.
#define OWNER "Y291bnRlcg=="
#define TYPE "Y291bnRlci5BcGkuQ291bnRlcg=="
#define HANDLE "h:" OWNER ":1:1:" TYPE

int main(void) {
    char line[256], operation[64], args[128], extra;
    unsigned serial;
    Counter *live = NULL;
    int released = 0;
    while (fgets(line, sizeof line, stdin)) {
        if (sscanf(line, "call %u %63s %127[^\n]%c", &serial, operation, args, &extra) != 4 || extra != '\n') break;
        if (!strcmp(operation, "Y291bnRlci5vcGVu") && !live && !released && !strcmp(args, "i:1")) {
            if (counter_open(1, &live)) break;
            printf("reply %u 1 ok_handle " OWNER " 1 1 " TYPE "\n", serial);
        } else if (!strcmp(operation, "Y291bnRlci52YWx1ZQ==") && live && !strcmp(args, HANDLE " i:2")) {
            printf("reply %u 1 ok_int %lld\n", serial, (long long)counter_value(live, 2));
        } else if (!strcmp(operation, "Y291bnRlci5kcm9w") && live && !strcmp(args, HANDLE)) {
            counter_drop(live);
            live = NULL;
            released = 1;
            printf("reply %u 1 ok_unit\n", serial);
        } else break;
        if (fflush(stdout)) break;
    }
    if (live) counter_drop(live);
    return !(released && feof(stdin));
}
