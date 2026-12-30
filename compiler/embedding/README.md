# Embedding Terlan from C or C++

The experimental v1 interface in [terlan.h](include/terlan.h) lets a native
host evaluate Terlan scripts, call functions and run standalone modules.
The [session implementation](src/embedding/Session.terl) uses the self-hosted
compiler and the VM's ordinary application execution policy.

## Build and test

From the repository root, with the current `bin/terlc`, the matching `std`
tree, GNU Make, glibc 2.35 or later on Linux x86-64, a C++17 compiler and
a C11 compiler for the examples, run these commands.

```sh
make embedding
make embedding-check
```

The optional target builds `compiler/embedding/_build/libterlan.so.1`,
its linker symlink and the matching `terlan-eval` executable. The regular
compiler bootstrap has no C++ dependency. Link with `-lterlan`, arrange
for the dynamic loader to find the library, and pass the evaluator path
and standard library directory to `terlan_vm_create`. Deploy these together.
The worker's file protocol is private. The public ABI version is available
through `terlan_abi_version()` and the ELF symbol version is `TERLAN_1`.

## Choose an entry point

| Task | API |
| --- | --- |
| Evaluate a script or add declarations | `terlan_eval` or `terlan_eval_with_input` |
| Call a function with scalars, lists or tuples | `terlan_call` generates a checked expression for each call |
| Call a function repeatedly with the same argument kinds | `terlan_prepare_call` once, then `terlan_invoke_call` for each set of values |
| Run a standalone module once | `terlan_run_module` |
| Reuse a script, module or captured closure | `terlan_prepare` once, then `terlan_invoke` or `terlan_invoke_buffer` |
| Run a portable application built with `terlc --build` | `terlan_load_image` once, then `terlan_invoke` or `terlan_invoke_buffer` |
| Call named functions from a precompiled library | `terlan_load_library`, `terlan_library_find`, then `terlan_export_call` |

### Build and load a library

From the repository root, build a portable VM library with a matching
self-hosted compiler. Run `make build` first if your compiler predates
`--export`.

```sh
./bin/terlc --build --std std \
    --export inventory.Stock.reorder --export inventory.Stock.label \
    compiler/embedding/_build/Stock.tlib compiler/embedding/examples/Stock.terl
```

Each flag selects one fully qualified public function from the application.
No `main()` is required. Only the selected names appear in the export table,
in flag order. The compiler links their dependencies into one function table.
The example [Stock.terl](examples/Stock.terl) uses a private helper in both
exports. Its other public function remains inaccessible to the host.

A library supports 1 to 256 named functions. Names use dot-separated ASCII
identifiers up to 1024 bytes. Use ordinary top-level functions with concrete
signatures, up to 128 positional parameters and an explicit result type.
Int, Float, Bool, String and Bytes can cross the boundary. Supply every
argument, including parameters with defaults. Wrap generic or structured
operations with a concrete function if needed.

1. Pass trusted image bytes and a VM configuration to `terlan_load_library`.
   Inspect and free its result. On success the library owns its worker and
   the caller can release both inputs.
2. Enumerate with `terlan_library_count` and `terlan_library_export` or
   resolve a name with `terlan_library_find`. An unknown name returns NULL.
   The export and its name are borrowed from the library.
3. Inspect `terlan_export_arity`, `terlan_export_parameter` and
   `terlan_export_return`. Call `terlan_export_call` with matching tagged
   values. Each call starts a fresh VM frame on the shared compiled code.
   The worker decodes values directly and never compiles a call expression.
4. Serialize calls across the library. Use `terlan_library_set_output` for
   console output. A successful `terlan_library_interrupt` invalidates the
   worker for **all** its exports. Destroy and reload the library to resume.
   An ordinary function error leaves the library available for the next call.
5. Call `terlan_library_destroy` after the last operation. Previously returned
   result objects retain their own storage until freed.

The TLIB header records a contract version, a VM image version and the
export count. Each entry contains its qualified name, VM address, parameter
kinds and result kind. The loader checks the table against the decoded
functions before accepting calls. Deploy images with a compatible worker.
The format is experimental and separate from application and test images.

See the [C integration test](tests/library.c) for loading, lookup and reuse.
The optional `functions` component in [terlan-postgres](https://github.com/terlan-lang/terlan-postgres)
uses this same public ABI to generate a PostgreSQL module and registration SQL.

### Call a function repeatedly

This C11 example takes a fresh session and prints the squares of 12 and 13.
Preparation checks a direct positional call against the session declarations.
Subsequent invocations bind fresh values to the checked VM entry without
generating source or rerunning the compiler.

```c
#include "terlan.h"
#include <stdio.h>

int squares(terlan_session_t *session) {
    terlan_program_t *square = NULL;
    terlan_kind_t kind = TERLAN_INT;
    terlan_result_t *r = terlan_eval(session, "square(x: Int): Int -> x * x.");
    if (terlan_result_status(r) != TERLAN_OK) goto failed;
    terlan_result_free(r);
    r = terlan_prepare_call(session, "square", &kind, 1, &square);
    if (terlan_result_status(r) != TERLAN_OK) goto failed;
    terlan_result_free(r);
    for (int i = 12; i <= 13; ++i) {
        terlan_arg_t x = {TERLAN_INT, {.integer = i}};
        int64_t value;
        r = terlan_invoke_call(square, &x, 1);
        if (terlan_result_status(r) != TERLAN_OK || !terlan_result_int(r, &value))
            goto failed;
        printf("%lld\n", (long long)value);
        terlan_result_free(r);
    }
    terlan_program_destroy(square);
    return 0;
failed:
    fprintf(stderr, "%s\n", r && terlan_result_text(r) ? terlan_result_text(r) : "Call failed");
    terlan_result_free(r);
    terlan_program_destroy(square);
    return 1;
}
```

Names use dot-separated ASCII identifiers. A prepared call accepts up to
128 Int, finite Float, Bool, UTF-8 String or Bytes arguments. Import
`std.vm.Bytes` as `Bytes` for binary arguments. The count and kinds must
match on every invocation. Use `terlan_call` for nested lists and tuples,
or write a Terlan wrapper for signatures that need more complex conversions.
See [direct calls](tests/direct.c) and [dynamic calls](tests/calls.c).

### Reuse compiled code

- `TERLAN_SCRIPT` snapshots the session declarations and compiles a complete
  script expression with a final period. Interactive `terlan_eval` also
  accepts an expression without its final period.
- `TERLAN_MODULE` compiles a single module with its own imports and public
  `main()`. Each invocation runs that entry again.
- `TERLAN_CLOSURE` runs a module initializer once, with no arguments. Its
  `main()` must return a zero-argument closure. Invocations reuse the
  captured values and get fresh launch arguments.
- `terlan_load_image` accepts a trusted portable application image with
  one entry point. The caller can release the image after loading. Test
  images and native executables are unsupported. For a build example, see
  the [Image.bin rule](Makefile) and [image and closure tests](tests/resident.c).

Each prepare or load operation returns a result to inspect and free, and
writes a separate program handle on success. A program remains usable after
the source session or VM configuration is destroyed. Release it with
`terlan_program_destroy`.

### Render chart data

The [example host](examples/chart.c) sends two values to a fixed
[Terlan program](examples/Chart.terls) as data. The program validates the
values and returns SVG bytes. Run the following after `make embedding-check`.

```sh
cd compiler/embedding
_build/chart _build/terlan-eval ../../std 25,80 < examples/Chart.terls > _build/example.svg
```

For CSV or JSON, keep the data separate from source. The UTF-8 input to
`terlan_eval_with_input`, `terlan_run_module` or `terlan_invoke` appears in
`std.system.Arguments.get(0)` for that launch. A non-NULL empty buffer
passes one empty argument. NULL and a zero length pass no arguments.

For repeated input of a fixed size, allocate a writable mapping with
`terlan_buffer_create`, fill all bytes through `terlan_buffer_data`, and
call `terlan_invoke_buffer`. Keep the buffer alive and unchanged until the
call returns. Then refill it or call `terlan_buffer_destroy`. This avoids a
host-side copy on submission. The worker still reads the input into its VM
heap and serializes results. Scalar calls use a separate encoded buffer.

## Results and lifetime

- Each session copies its VM configuration. Successful imports and
  declarations persist. Cloning snapshots those declarations and reset
  clears them. Failed or interrupted edits leave the checkpoint unchanged.
  Expression-local bindings and mutable VM state do not persist across
  launches. Some function bodies are checked when first called.
- Check `terlan_result_status` before reading a value. Compile, runtime,
  interruption and host errors have diagnostic text. NULL signals allocation
  failure. Source spans, when available, are half-open UTF-8 byte ranges
  within the submission. Named-call spans refer to the generated expression.
- Use checked getters for Int, Float and Bool. Use `terlan_result_data`
  and `terlan_result_length` for Bytes and strings with embedded zeroes.
  `terlan_result_text` returns NULL for Bytes.
- Use `terlan_result_count` and `terlan_result_child` to traverse lists,
  tuples, records, variants, maps and sets. Record fields and variant
  payloads are positional. Map entries are key/value tuples. Other values
  may have only a display representation.
- Free each root result once with `terlan_result_free`. Children and payload
  views borrow from that root. Successful payloads use a read-only mapping
  that stays valid across later calls and handle destruction.

## Workers and limits

Each session starts a worker on first evaluation. Each prepared program
or loaded library owns a separate worker. Reuse handles to amortize startup. The host must
allow the library to wait for its own children. The protocol uses private
directories in `/tmp`, inotify, `/proc` and separate stdout and stderr pipes.

Serialize operations on each session or program except interrupt. Callbacks
run on the calling thread, receive borrowed chunks and may request an
interrupt. No callback is inherited when cloning or preparing a program.
Interrupting a session drops its worker and the next edit restores the last
committed declarations. Interrupting a running program invalidates it.
Prepare or load it again. Ordinary VM runtime errors allow another call.
Keep handles alive until both the call and any concurrent interrupt finish.
See the [C host](tests/host.c) and [C++ interruption test](tests/interrupt.cpp).

Use trusted source, images, worker and standard library. Guest launches have
no filesystem or process grants. Process isolation alone is insufficient for
running untrusted code.

Source including retained declarations and generated syntax is limited to
1 MiB. Portable images are limited to 64 MiB. Input including encoded
arguments, expanded result payload and combined console output each have
an 8 MiB limit. Mapped inputs must have at least one byte. Results allow
up to 65,536 nodes and 64 levels. Normal compiler and VM budgets also apply.
