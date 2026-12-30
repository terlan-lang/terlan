#include "terlan.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc != 4) {
        fputs("Usage: chart WORKER STD_DIR 42,75 < Chart.terls > chart.svg\n", stderr);
        return EXIT_FAILURE;
    }
    char source[4096];
    size_t n = fread(source, 1, sizeof source, stdin);
    if (n == sizeof source || ferror(stdin)) return EXIT_FAILURE;
    source[n] = 0;
    terlan_vm_t *vm = terlan_vm_create(argv[1], argv[2]);
    terlan_session_t *session = terlan_session_create(vm);
    terlan_vm_destroy(vm);
    terlan_result_t *result = terlan_eval_with_input(session, source, argv[3], strlen(argv[3]));
    terlan_session_destroy(session);

    int status = EXIT_FAILURE;
    if (terlan_result_kind(result) == TERLAN_BYTES) {
        size_t length = terlan_result_length(result);
        if (fwrite(terlan_result_data(result), 1, length, stdout) == length && !fflush(stdout))
            status = EXIT_SUCCESS;
    } else if (result) {
        fprintf(stderr, "Expected SVG bytes, received %s\n", terlan_result_text(result));
    }
    terlan_result_free(result);
    return status;
}
