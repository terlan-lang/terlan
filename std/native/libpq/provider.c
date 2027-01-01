/* One process per actor-owned pool. The VM bounds time, stdin and combined
 * output per request. No SQL, credentials or libpq diagnostics go to stderr. */
#define _POSIX_C_SOURCE 200809L
#include <libpq-fe.h>
#include <limits.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { INPUT_LIMIT = 1048576, OUTPUT_LIMIT = 16777216, SLOTS = 16 };

typedef struct {
    PGconn *db;
    int lease;
} Slot;

static Slot slots[SLOTS];
static int next_lease;
static char *url;
static char output[OUTPUT_LIMIT];

static void release(Slot *slot) {
    if (slot->db) PQfinish(slot->db);
    *slot = (Slot){0};
}

static void reply(const char *text) {
    size_t n = strlen(text);
    if (printf("Content-Length: %zu\r\n\r\n", n) < 0 ||
        fwrite(text, 1, n, stdout) != n || fflush(stdout)) exit(1);
}

static void failed(void) {
    reply("{\"version\":1,\"status\":\"error\"}");
}

/* Copy only SQLSTATE before clearing the result. Never forward server text. */
static void capture_state(char state[6], PGresult *result) {
    if (!result || state[0]) return;
    const char *code = PQresultErrorField(result, PG_DIAG_SQLSTATE);
    if (code && strlen(code) == 5 && strspn(code, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ") == 5)
        memcpy(state, code, 6);
}

static void operation_failed(const char *state) {
    if (!state[0]) {
        failed();
        return;
    }
    char message[64];
    snprintf(message, sizeof message, "{\"version\":1,\"status\":\"error\",\"sqlstate\":\"%.5s\"}", state);
    reply(message);
}

/* Decimal byte length, colon, then the exact UTF-8 bytes. A null has
 * length -1 and no payload. C strings must not silently truncate at NUL. */
static char *field(bool nullable, size_t *remaining, bool *has_nul) {
    char digits[12];
    size_t n = 0;
    for (;;) {
        int ch = getchar();
        if (ch == ':') break;
        if (ch == EOF || n >= sizeof digits - 1 ||
            ((ch < '0' || ch > '9') && !(nullable && !n && ch == '-'))) exit(2);
        digits[n++] = (char)ch;
    }
    digits[n] = 0;
    if (nullable && !strcmp(digits, "-1")) return NULL;
    if (!n || digits[0] == '-') exit(2);
    size_t length = strtoul(digits, NULL, 10);
    if (length > *remaining) exit(2);
    *remaining -= length;
    char *value = malloc(length + 1);
    if (!value || fread(value, 1, length, stdin) != length) exit(2);
    if (memchr(value, 0, length)) *has_nul = true;
    value[length] = 0;
    return value;
}

static void quoted(FILE *out, const char *text) {
    fputc('"', out);
    for (const unsigned char *p = (const unsigned char *)text; *p; ++p) {
        if (*p < 32) fprintf(out, "\\u%04x", (unsigned)*p);
        else {
            if (*p == '"' || *p == '\\') fputc('\\', out);
            fputc(*p, out);
        }
    }
    fputc('"', out);
}

static void row(FILE *out, PGresult *result) {
    fputc('[', out);
    for (int i = 0; i < PQnfields(result); ++i) {
        if (i) fputc(',', out);
        fputs("{\"name\":", out);
        quoted(out, PQfname(result, i));
        fprintf(out, ",\"oid\":%u,\"value\":", PQftype(result, i));
        if (PQgetisnull(result, 0, i)) fputs("null", out);
        else quoted(out, PQgetvalue(result, 0, i));
        fputc('}', out);
    }
    fputc(']', out);
}

/* libpq's default notice receiver writes to stderr. The parent treats any
 * stderr output as a broken channel. SQL errors still arrive via PGresult. */
static void discard_notice(void *context, const PGresult *notice) {
    (void)context;
    (void)notice;
}

static bool connected(Slot *slot) {
    if (!slot->db) {
        slot->db = PQconnectdb(url);
        if (slot->db) PQsetNoticeReceiver(slot->db, discard_notice, NULL);
        if (!slot->db || PQstatus(slot->db) != CONNECTION_OK ||
            PQsetClientEncoding(slot->db, "UTF8") != 0) {
            release(slot);
            return false;
        }
    }
    return true;
}

/* Never replay a command after losing its result. Drain all batch
 * replies, including errors. Single-row mode bounds retained PGresults. */
static void run(Slot *slot, const char *sql, int count, const char **params,
                bool batch, bool query) {
    PGconn *db = slot->db;
    int sent = batch ? PQsendQuery(db, sql)
                     : PQsendQueryParams(db, sql, count, NULL, params, NULL, NULL, 0);
    if (!sent || !PQsetSingleRowMode(db)) exit(3);
    FILE *out = fmemopen(output, sizeof output, "w");
    if (!out) exit(3);
    fputs("{\"version\":1,\"status\":\"ok\",\"rows\":[", out);
    bool ok = true, complete = false, first = true;
    long long affected = 0;
    char sqlstate[6] = {0};
    PGresult *res;
    while ((res = PQgetResult(db)) != NULL) {
        switch (PQresultStatus(res)) {
            case PGRES_SINGLE_TUPLE:
                if (query && ok) {
                    if (!first) fputc(',', out);
                    first = false;
                    row(out, res);
                    if (ferror(out)) exit(3);
                }
                break;
            case PGRES_TUPLES_OK:
            case PGRES_COMMAND_OK:
                complete = true;
                affected = strtoll(PQcmdTuples(res), NULL, 10);
                break;
            case PGRES_FATAL_ERROR:
            case PGRES_NONFATAL_ERROR:
            case PGRES_EMPTY_QUERY:
                capture_state(sqlstate, res);
                ok = false;
                break;
            default:
                /* COPY and other unsupported protocols cannot be reused. */
                exit(3);
        }
        PQclear(res);
    }
    fprintf(out, "],\"count\":%lld}", affected);
    if (fflush(out) || ferror(out) || ftell(out) >= OUTPUT_LIMIT || fclose(out)) exit(3);
    if (PQstatus(db) != CONNECTION_OK) exit(3);
    PGTransactionStatusType state = PQtransactionStatus(db);
    if (slot->lease ? state != PQTRANS_INTRANS && state != PQTRANS_INERROR
                    : state != PQTRANS_IDLE) {
        release(slot);
        ok = false;
    }
    if (!ok || !complete) operation_failed(sqlstate);
    else reply(output);
}

static void begin(void) {
    for (int i = 1; i < SLOTS; ++i) {
        Slot *slot = &slots[i];
        if (slot->db) continue;
        if (!connected(slot) || next_lease == INT_MAX) break;
        PGresult *result = PQexec(slot->db, "BEGIN");
        bool ok = PQresultStatus(result) == PGRES_COMMAND_OK;
        char sqlstate[6] = {0};
        if (!ok) capture_state(sqlstate, result);
        PQclear(result);
        if (!ok) {
            release(slot);
            operation_failed(sqlstate);
            return;
        }
        slot->lease = ++next_lease;
        snprintf(output, sizeof output, "{\"version\":1,\"status\":\"ok\",\"lease\":%d}", slot->lease);
        reply(output);
        return;
    }
    failed();
}

static void end(Slot *slot, bool commit) {
    const char *sql = commit ? "COMMIT" : "ROLLBACK";
    PGresult *result = PQexec(slot->db, sql);
    bool ok = PQresultStatus(result) == PGRES_COMMAND_OK && !strcmp(PQcmdStatus(result), sql);
    bool lost = PQstatus(slot->db) != CONNECTION_OK;
    char sqlstate[6] = {0};
    if (!ok) capture_state(sqlstate, result);
    PQclear(result);
    release(slot);
    if (lost) exit(3);
    if (ok) reply("{\"version\":1,\"status\":\"ok\"}");
    else operation_failed(sqlstate);
}

static void dispatch(const char *op, int lease, char *text, int count, const char **params) {
    if (!url) {
        if (strcmp(op, "open") || lease || count) exit(2);
        PQconninfoOption *info = PQconninfoParse(text, NULL);
        if (!info) {
            reply("{\"version\":1,\"status\":\"invalid_url\"}");
            return;
        }
        PQconninfoFree(info);
        url = strdup(text);
        if (!url) exit(3);
        reply("{\"version\":1,\"status\":\"ok\"}");
        return;
    }
    if (!strcmp(op, "begin") && !lease && !count) return begin();
    Slot *slot = slots;
    if (lease) {
        for (++slot; slot < slots + SLOTS && slot->lease != lease; ++slot) {}
        if (slot == slots + SLOTS) {
            reply("{\"version\":1,\"status\":\"expired\"}");
            return;
        }
        if (!strcmp(op, "commit") && !count) return end(slot, true);
        if (!strcmp(op, "rollback") && !count) return end(slot, false);
    }
    bool batch = !strcmp(op, "batch"), query = !strcmp(op, "query");
    if ((!batch && !query && strcmp(op, "execute")) || (batch && count)) exit(2);
    if (!connected(slot)) return failed();
    run(slot, text, count, params, batch, query);
}

int main(void) {
    char header[80], op[16], extra;
    while (fgets(header, sizeof header, stdin)) {
        int lease, count;
        if (!strchr(header, '\n') ||
            sscanf(header, "TPG1 %15s %9d %5d %c", op, &lease, &count, &extra) != 3 ||
            lease < 0 || count < 0 || count > 65535) return 2;
        size_t remaining = INPUT_LIMIT;
        bool has_nul = false;
        char *text = field(false, &remaining, &has_nul);
        const char **params = calloc((size_t)count + 1, sizeof *params);
        if (!params) return 3;
        // Consume every field even on rejection so the next header stays aligned.
        for (int i = 0; i < count; ++i) params[i] = field(true, &remaining, &has_nul);
        if (has_nul) reply("{\"version\":1,\"status\":\"invalid_input\"}");
        else dispatch(op, lease, text, count, params);
        for (int i = 0; i < count; ++i) free((void *)params[i]);
        free(params);
        free(text);
    }
    for (int i = 0; i < SLOTS; ++i) release(&slots[i]);
    free(url);
    return 0;
}
