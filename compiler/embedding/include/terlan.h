#ifndef TERLAN_H
#define TERLAN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TERLAN_ABI_VERSION 1u
typedef struct terlan_vm terlan_vm_t;
typedef struct terlan_session terlan_session_t;
typedef struct terlan_result terlan_result_t;
typedef struct terlan_program terlan_program_t;
typedef struct terlan_buffer terlan_buffer_t;
typedef struct terlan_library terlan_library_t;
typedef struct terlan_export terlan_export_t;

/* Fixed-width discriminators, independent of the host's enum layout. */
typedef int32_t terlan_status_t;
enum {
    TERLAN_OK, TERLAN_COMPILE_ERROR, TERLAN_RUNTIME_ERROR,
    TERLAN_INTERRUPTED, TERLAN_HOST_ERROR
};
typedef int32_t terlan_kind_t;
enum {
    TERLAN_NONE, TERLAN_DEFINED, TERLAN_INT, TERLAN_FLOAT,
    TERLAN_BOOL, TERLAN_STRING, TERLAN_DISPLAY, TERLAN_BYTES, TERLAN_LIST, TERLAN_TUPLE,
    TERLAN_RECORD, TERLAN_VARIANT, TERLAN_MAP, TERLAN_SET
};
enum { TERLAN_STDOUT = 1, TERLAN_STDERR = 2 };

/* Borrowed chunks, valid during this synchronous callback only. Chunks may
 * split a UTF-8 sequence. Do not throw or reenter except to interrupt. */
typedef void (*terlan_output_fn)(void *context, int32_t stream,
                                 const char *bytes, size_t length);

uint32_t terlan_abi_version(void);
/* Paths are copied. The VM configuration may be freed after session creation.
 * Constructors return NULL on failure. All destructors accept NULL. */
terlan_vm_t *terlan_vm_create(const char *worker_path, const char *std_path);
void terlan_vm_destroy(terlan_vm_t *vm);
terlan_session_t *terlan_session_create(const terlan_vm_t *vm);
/* Create an independent checkpoint for editing an earlier cell. */
terlan_session_t *terlan_session_clone(const terlan_session_t *session);
void terlan_session_destroy(terlan_session_t *session);
void terlan_session_reset(terlan_session_t *session);
void terlan_session_set_output(terlan_session_t *session, terlan_output_fn fn, void *context);

/* Serialize all operations on one session except interrupt. The caller must
 * keep the session alive until both eval and any concurrent interrupt return.
 * Eval takes a NUL-terminated UTF-8 script cell. Only successful declarations
 * persist. Results are owned by the caller and survive session destruction.
 * NULL signals allocation failure. Inspect status before using the payload. */
terlan_result_t *terlan_eval(terlan_session_t *session, const char *source);
/* Pass a separate UTF-8 payload (up to 8 MiB) as Arguments.get(0) for
 * this call only. A non-NULL pointer with length zero is an empty argument.
 * NULL with zero length is equivalent to terlan_eval. */
terlan_result_t *terlan_eval_with_input(terlan_session_t *session, const char *source,
                                        const char *data, size_t length);
/* Compile and run a complete .terl module with a public main. Uses the same
 * input convention but neither reads nor changes the session declarations. */
terlan_result_t *terlan_run_module(terlan_session_t *session, const char *source,
                                   const char *data, size_t length);

/* Borrowed call arguments, valid until terlan_call returns. String and Bytes
 * lengths count bytes. List and tuple lengths count nested terlan_arg_t items.
 * Bytes arguments require the session to import std.vm.Bytes as Bytes. */
typedef struct terlan_arg {
    terlan_kind_t kind;
    union {
        int64_t integer;
        double floating;
        int32_t boolean;
        struct { const void *data; size_t length; } buffer;
    } value;
} terlan_arg_t;

/* Resolve a session function or an imported name such as Math.abs.
 * The compiler type-checks each call. The name must be dot-separated ASCII
 * identifiers. The generated expression is subject to normal script limits. */
terlan_result_t *terlan_call(terlan_session_t *session, const char *name,
                             const terlan_arg_t *arguments, size_t count);
int32_t terlan_session_interrupt(terlan_session_t *session);

/* Compile once in an independent worker. SCRIPT snapshots the session's
 * declarations, MODULE uses its own public main, and CLOSURE runs a module
 * initializer once, retaining the zero-argument function and its captures.
 * Free the returned diagnostic/result separately. *program is NULL on failure.
 * No callback is inherited. An interrupt invalidates that program. */
enum { TERLAN_SCRIPT = 0, TERLAN_MODULE = 1, TERLAN_CLOSURE = 2 };
terlan_result_t *terlan_prepare(const terlan_session_t *session, int32_t mode,
                                const char *source, terlan_program_t **program);
/* Precompile a direct, positional call to a named function using up to 128
 * Int, Float, Bool, String or Bytes arguments. Each invocation supplies
 * fresh values of the specified kinds without generating new source.
 * Use terlan_invoke_call exclusively with this kind of program. */
terlan_result_t *terlan_prepare_call(const terlan_session_t *session, const char *name,
                                     const terlan_kind_t *kinds, size_t count,
                                     terlan_program_t **program);
terlan_result_t *terlan_invoke_call(terlan_program_t *program, const terlan_arg_t *args, size_t count);
/* Load a trusted portable application image produced by terlc --build.
 * The decoder rejects test images. The caller retains the input buffer. */
terlan_result_t *terlan_load_image(const terlan_vm_t *vm, const void *bytes, size_t length,
                                   terlan_program_t **program);
terlan_result_t *terlan_invoke(terlan_program_t *program, const char *data, size_t length);
/* Load a trusted TLIB image built with terlc --build --export. The host can
 * release the image and VM configuration immediately after loading. Free the
 * load result separately. On failure *library is NULL. One worker serves all
 * exports. Names and export handles are borrowed until library destruction.
 * Serialize operations on the library except interrupt. Interrupting a call
 * invalidates execution for this library. Destroy and reload to recover. */
terlan_result_t *terlan_load_library(const terlan_vm_t *vm, const void *bytes, size_t length,
                                     terlan_library_t **library);
size_t terlan_library_count(const terlan_library_t *library);
const terlan_export_t *terlan_library_export(const terlan_library_t *library, size_t index);
const terlan_export_t *terlan_library_find(const terlan_library_t *library, const char *qualified_name);
const char *terlan_export_name(const terlan_export_t *function);
size_t terlan_export_arity(const terlan_export_t *function);
terlan_kind_t terlan_export_parameter(const terlan_export_t *function, size_t index);
terlan_kind_t terlan_export_return(const terlan_export_t *function);
terlan_result_t *terlan_export_call(const terlan_export_t *function, const terlan_arg_t *args, size_t count);
void terlan_library_set_output(terlan_library_t *library, terlan_output_fn fn, void *context);
int32_t terlan_library_interrupt(terlan_library_t *library);
void terlan_library_destroy(terlan_library_t *library);

/* Allocate a writable mapping for UTF-8 input (1 byte to 8 MiB).
 * Producers can fill it in place and use it again
 * after invoke returns. Keep the mapping alive and unchanged during a call.
 * The worker snapshots input in its own VM heap. */
terlan_buffer_t *terlan_buffer_create(size_t length);
void *terlan_buffer_data(terlan_buffer_t *buffer);
size_t terlan_buffer_length(const terlan_buffer_t *buffer);
void terlan_buffer_destroy(terlan_buffer_t *buffer);
terlan_result_t *terlan_invoke_buffer(terlan_program_t *program, const terlan_buffer_t *buffer);
void terlan_program_set_output(terlan_program_t *program, terlan_output_fn fn, void *context);
int32_t terlan_program_interrupt(terlan_program_t *program);
void terlan_program_destroy(terlan_program_t *program);

/* Children are borrowed until the owning root is freed. Maps expose ordered
 * key/value tuples. Out-of-range access returns NULL. */
size_t terlan_result_count(const terlan_result_t *result);
const terlan_result_t *terlan_result_child(const terlan_result_t *result, size_t index);
void terlan_result_free(terlan_result_t *result);
terlan_status_t terlan_result_status(const terlan_result_t *result);
terlan_kind_t terlan_result_kind(const terlan_result_t *result);
/* Borrowed payload. For TERLAN_BYTES use data, text returns NULL.
 * All other kinds have a NUL-terminated display or diagnostic string.
 * Use length for embedded zeroes in either representation. */
const void *terlan_result_data(const terlan_result_t *result);
const char *terlan_result_text(const terlan_result_t *result);
size_t terlan_result_length(const terlan_result_t *result);
/* Getters return 1 on success. A mismatch leaves the destination unchanged. */
int32_t terlan_result_int(const terlan_result_t *result, int64_t *value);
int32_t terlan_result_float(const terlan_result_t *result, double *value);
int32_t terlan_result_bool(const terlan_result_t *result, int32_t *value);
/* Half-open UTF-8 byte interval within the submitted cell, when available. */
int32_t terlan_result_span(const terlan_result_t *result, size_t *start, size_t *stop);

#ifdef __cplusplus
}
#endif
#endif
