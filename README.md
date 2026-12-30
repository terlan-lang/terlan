# Terlan

## Write once. Compile everywhere.

Terlan is a statically typed, functional programming language for safe and
predictable software.

It is designed for industrial systems across VM-hosted, web, native, and future
embedded targets.
The default runtime, `terlan-vm`, runs native images and manages actor
scheduling, mailboxes, supervision, and hot reload.

Terlan favors explicit types, immutable data, pattern matching, readable
functional pipelines, and target-specific standard libraries. Advanced features
are being added where they make production code clearer: table-driven tests,
property tests, shape guards, string and binary patterns, typed templates,
native bindings, and VM-owned HTTP/networking.

## Status

Current version: `0.0.11`.

Terlan is still early and experimental. The syntax, runtime, standard library,
VM, editor integrations, and release tooling are changing quickly. The current
goal is not maturity; the goal is to make the VM-default compiler path real,
tested, and predictable.

Current direction:

- `terlc` is the compiler and project tool.
- `terlan-vm` is the default runtime target under active hardening.
- VM tests cover actor behavior, message delivery, and failure recovery.
- JavaScript, Wasm, HTTP, native packages, editor tooling, and debugger support
  are active experimental surfaces.
- Standard-library APIs must have executable coverage, adversarial tests where
  appropriate, and documentation that can be served to tools.

## Install

Install the latest published platform artifact:

Starting with 0.0.10, Linux x86-64 binaries require glibc 2.35 or newer;
Linux AArch64 binaries require glibc 2.39 or newer. The installer checks this requirement and starts
the downloaded executables before replacing an existing installation. These
GNU/Linux artifacts require their native libraries, including libpq; they do
not support musl-based distributions such as Alpine.

```sh
curl -fsSL https://raw.githubusercontent.com/terlan-lang/terlan/main/install.sh | sh
```

Pin a published release through the installer:

```sh
curl -fsSL https://raw.githubusercontent.com/terlan-lang/terlan/main/install.sh | env TERLAN_VERSION=v0.0.11 sh
```

On Windows, use PowerShell:

```powershell
iwr https://raw.githubusercontent.com/terlan-lang/terlan/main/install.ps1 -UseBasicParsing | iex
```

### Build from source on Linux x86-64

The default build starts from a trusted pair of `RunImage` and `compiler.bin`
in `compiler/frontend/_build/native/`. Run `make build` with that pair. For a
clean checkout with only a trusted self-hosted native compiler, use the
`TERLAN_SEED` option on the first build.

```sh
make build TERLAN_SEED=/absolute/path/to/Compile
./bin/terlc --run --std std compiler/programs/tests/numeric/Arithmetic.terl
./bin/terlc --build --std std example.bin compiler/programs/tests/numeric/Arithmetic.terl
./bin/terlan-vm example.bin
```

The build uses Bash, GNU Make, coreutils, flock and readelf. Each generation
builds the VM and compiler image from source. The rebuilt VM compiles that
image ahead of time. Two generations must agree byte for byte, including
a separate direct compilation of the compiler from the same sources.

Run `make seed` with GNU tar and gzip to export the VM and portable compiler
image. Before exporting, the build uses the candidate archive to bootstrap
a fresh source tree. The recovered compiler, VM, image and compressed
archive must all match the originals byte for byte. The build prints the
SHA-256 digest of `compiler/frontend/_build/terlan-seed-linux-x86_64.tar.gz`.
Distribute the archive with its source revision and provide the digest
through a trusted channel. It contains only `RunImage` and `compiler.bin`.

To bootstrap another checkout, set `trusted_digest` to the 64 hexadecimal
digits obtained independently for that archive. The build checks a private
copy before using either tool. To check a download manually and reproduce
the archive, run these commands from the matching source revision.

```sh
archive=/absolute/path/to/terlan-seed-linux-x86_64.tar.gz
printf '%s  %s\n' "$trusted_digest" "$archive" | sha256sum --check - &&
    make seed test test-image TERLAN_SEED="$archive" TERLAN_SEED_SHA256="$trusted_digest" &&
    cmp "$archive" compiler/frontend/_build/terlan-seed-linux-x86_64.tar.gz
```

You can also set `TERLAN_SEED` to a trusted directory containing the extracted
pair, which can be read-only. Omit `TERLAN_SEED_SHA256` for directories and
native compiler executables. Generated tools stay in the checkout.

`make test` runs the compiler and VM tests as a native executable.
`make test-image` runs the same suite from a saved image compiled ahead
of time and compares the compiler programs package on the direct and
saved interpreters. Run that package alone from the frontend directory
so the tests can find their sample files.

```sh
(cd compiler/frontend && ../../bin/terlc --test --std ../../std ../programs)
```

`make test-direct` and `make test-saved` exercise the compiler and VM
suites under the interpreter's per-entry limits. `make check` runs all
four paths. Some tests that compile the standard library inside the
interpreter still exhaust the instruction budget.

Run `make proof-check` to exercise the constructive proof library and
[verify the Positive constructor](compiler/proof/README.md) on fresh VM
images from both self-hosted compiler paths. This focused gate also runs
during `make check`. It uses the current toolchain without rebuilding it.

Run `make calculus-check` to check the [resolved language fragment](docs/compiler/calculus/README.md)
against freshly emitted VM programs. Run `make core-typing-spec-check`
alone to validate the typing specification and rule index with the
self-hosted tools.

Run `make test-sources` to rebuild the compiler and test images from
sources read and parsed by the interpreter. Each guest reads its file once.
Large files share that snapshot across workers and split at declaration
boundaries. Each stage has its own budget. Totals include checkpoint
transfers. The native Terlan host pauses and resumes call resolution
inside declarations. It compares call tables, layouts and effect plans
with an uninterrupted link. The host then lowers functions in slices
of up to 48 syntax nodes, preserving local types and pending dependencies.
After encoding, it checks syntax trees against an independent parse.
The compiler, VM and test images must match the reference builds byte for byte.
The rebuilt compiler and the staged test image both run the full suite.

Run `./bin/terlc --fmt-check path` to list files with import changes.
Run `./bin/terlc --fmt path` to apply them. Both commands accept source files
and project directories. Formatting merges and sorts imports, reuses aliases
and shortens unambiguous type paths. Repeated qualified types can introduce
an import. The formatter leaves wildcard imports, commented import groups
and files marked `@do-not-edit true` alone.

Use a session to run successive revisions in one compiler process. Each
path is a separate revision. Project directories and manifests refresh
source files and dependencies on each pass. Single-file `--session` runs
keep a fixed snapshot of the standard library, so restart the session
after editing that library.

```sh
./bin/terlc --session-tests --std std compiler/programs/tests/traits compiler/programs/tests/traits
```

The second pass can reuse the compiled program. It still runs all 21 tests
and charges their execution again. The session reports file reads, scans,
resolution, lowering and reuse counts for each revision.

When test projects change, the compiler reopens each file. It can reuse
checked standard-library modules if their paths, contents and positions
are unchanged and their imports are independent of the application.
It rebuilds application bindings and runs the tests again. A new process
starts cold.

### Embed Terlan in a C or C++ host

Run `make embedding` with the current self-hosted compiler to build the
experimental Linux x86-64 C ABI and its evaluator. A host can evaluate scripts,
prepare typed calls, load application images and read nested results.
Use `terlc --build --export inventory.Stock.reorder --std std Stock.tlib compiler/embedding/examples/Stock.terl`
to publish a named function for hosts to call without compiling source.
Repeat `--export` to include additional functions in the same library.

Run `make embedding-check` for the Terlan, C and C++ tests and a data-to-SVG
example. The [embedding guide](compiler/embedding/README.md) covers library
loading, worker lifetimes and invocation. The optional PostgreSQL binding
generator lives in the `functions` directory of [terlan-postgres](https://github.com/terlan-lang/terlan-postgres).

### Scoped file operations on the self-hosted VM

Pass grants before source paths with `terlc --run` or `terlc --test`.
For a saved image, pass them after the image name to `terlan-vm`.
Each grant lasts for one launch. Building an image never records the grant.

- `--allow-temporary PREFIX` lets the guest create a private directory with
  that exact prefix and remove the directory it received.
- `--allow-temporary-publish PREFIX` also permits `File.write_text_many`
  and `File.write_bytes_many` to create new files inside those directories.
  Removing a directory revokes publication there. Existing files, sibling
  paths and paths containing relative traversal components are excluded.
- `--allow-replace PATH` permits `File.replace_bytes` at that exact path.
  Use a directory whose mutations you control. The Linux backend syncs a
  private file, renames it over the destination, then syncs the directory.
  A failed directory sync can return an error after the new file is visible.
- `--allow-store PATH` permits a supervised child to checkpoint, append
  events and recover a byte store at that exact path. It grants no general
  file replacement permission.
- `--allow-temporary-store PREFIX/LEAF` permits the same operations on
  one filename under a live temporary directory created by this launch.
  Pair it with `--allow-temporary PREFIX`.

The VM checks these grants independently of `--allow-process`. A program
launched as a native child has the host user's filesystem access.

### Tasks on the self-hosted VM

`Task.spawn` queues work immediately. `Task.deferred` waits for the first
call to `task.result()`. Observers share one callback execution and receive
the same typed result. Observing a cancelled task propagates cancellation
to the caller. A child cancelled before observation leaves its parent
running. Tasks share the entry's execution and allocation budgets and
cannot outlive it.

Each VM entry owns one mailbox shared by its tasks. A receive waits for
the oldest message of the requested type. Other types stay queued, even
when they have the same storage layout. A waiting task gives up its turn
until a sender wakes it. If no runnable sender remains, the VM reports
`exec.blocked` at the receive.

```terlan
import std.core.Task.
import std.vm.{Message, Process}.

module example.Inbox.

pub main(): Bool ->
    let target = Process.current[Int]();
    let sender = Task.spawn(() -> target.send(Message.wrap[Int](42)));
    Process.receive[Int]().unwrap() == 42.
```

Use a concrete payload type at `current` and `receive`. The sender
requires an `ActorMessage` implementation. The VM rejects callbacks
and execution-local handles inside messages. The entry's allocation
budget bounds queued messages. Spawning separate actors, filtering with
`receive_where` and sending to other actors remain unsupported on this VM.

Standalone native applications can read completed tasks created with
`Task.done` or `Task.failed`. Scheduled work requires the VM.

`./bin/terlan-vm --emit-host trusted.bin new-executable` creates a standalone
native host without running it. Only use this for trusted tool images.
Use `--emit-tests` for a trusted test image. Both commands reject the
wrong image kind. Running the executable gives it native filesystem access. Launching an
image normally retains the VM's permission checks and guest limits.

The installed release commands below refer to the packaged toolchain.

Once installed, update the complete toolchain from GitHub:

```sh
terlc self-update                 # Install GitHub's latest stable release
terlc self-update --list          # List versions available for this platform
terlc self-update --interactive   # Select a version; Enter chooses latest
terlc self-update 0.0.9           # Install a specific version (v0.0.9 also works)
```

`--version <version>` is also accepted. Prereleases require explicit selection.
Updates preserve the executable's installation directory and use the bundled
installer's checksum verification and rollback. On Windows the installer runs
after `terlc` exits; the command prints a log path to check for completion or
errors. Builds without `registry-network` cannot query GitHub releases.
Older compilers without `self-update` need one update using the installer above.

## Hello World

Create a project:

```sh
terlc init hello
cd hello
```

`terlc init` creates a runnable Terlan module:

```terlan
import std.io.Console.{println}.

module hello.Main.

/**
 * Runs the generated hello-world program.
 */
pub main(): Unit ->
    println("hello from Terlan").
```

Run it:

```sh
terlc run
```

Expected output:

```text
hello from Terlan
```

## Packages and receiver methods

A package namespace is a prefix for the modules under its source roots.
Two local packages with different names can share that prefix. Each fully
qualified module must have a single provider. Two different package roots
cannot claim the same package name and namespace.

Declare an inherent receiver method in the module that defines its type.
To add behavior to an imported type, implement a trait. To use methods
that share a name, import the types and call the method on each receiver.

```terlan
import measure.{Height, Width}.

module measure.Example.

pub dimensions(h: Height, w: Width): {Int, Int} ->
    {h.plus(Height(4)), w.plus(Width(4))}.
```

Here each type defines its own `plus` method. Importing both methods under
the bare name `plus` creates a conflicting binding. A public type may have
a private constructor. In that case, use a public factory from its module.

## Function Head Migration

README quickstart migration example:

```text
Before:
pub full_name(user = {name, family_name}: User): String -> name + " " + family_name.

After:
pub full_name({name, family_name} = user: User): String -> name + " " + family_name.
```

The CLI diagnostic links this rewrite to
`docs/language/function_heads.md#migrationfunction_head_patterninvalid_alias_style`
and the stable ID `migration.function_head_pattern.invalid_alias_style`.

## String Pattern Captures

String patterns can bind delimited text directly. An inferred capture binds a
`String`:

```terlan
let "assets/${bucket}/${file}.txt" = path;
bucket + "/" + file.
```

A typed capture parses and checks the captured text before its clause runs:

```terlan
case request_line {
    "GET /users/${id: Int}" where id > 0 -> id;
    _ -> 0
}.
```

The same capture syntax works in `let`, `case`, function-head, and lambda
patterns. Guards use `where`. Adjacent captures without a literal delimiter are
rejected because their boundary would be ambiguous.

## Tests

`terlc init` also creates a sample test file:

```text
tests/hello/MainTest.terl
```

Run it with:

```sh
terlc test tests/hello/MainTest.terl
```

Expected output:

```text
running 1 tests
test hello_text_is_stable ... ok
test result: ok. 1 passed; 0 failed
```

The standard test library now includes assertion helpers, table-driven tests,
lifecycle hooks, property generators, shrinking/reporting support, and fake-test
detection. These are used by the standard library itself, not kept as examples
only.

## Interface-First Development

Terlan also supports interface-first development. Write public signatures and
opaque types in `.terli` files, then run `terlc check src --interfaces-only` to
check the contracts and their client modules before implementing the paired
`.terl` files. Normal checks and builds enforce those contracts against the
implementations. See the [interface-first workflow](docs/grammar/README.md#interface-first-module-development).

## Runtime Model

Terlan 0.0.8 is centered on `terlan-vm`.

The VM owns the runtime semantics that should not leak into application code:
processes, mailboxes, scheduling, resources, VM-owned collections, native
capability boundaries, HTTP transport ownership, and future debugger and
hot-reload behavior.

Native capabilities are expected to cross a compiler and VM-owned boundary. They
must not depend on ad hoc runtime escape hatches. Where maintained Rust crates
exist for parsing, TLS, SQL, Wasm, or protocol work, Terlan should reuse them
instead of hand-rolling fragile infrastructure.

## Targets

The active targets are:

- `vm`: the default Terlan VM target.
- `js.shared`: library-style JavaScript modules.
- `js.browser`: browser APIs plus packaged web assets.
- `js.worker`: worker-safe JavaScript APIs.
- `wasm.core`: first Wasm core artifact path for explicit ABI types.

Target selection should become increasingly type-driven. For example, importing
`std.wasm.Abi.I32` should be enough for the compiler to infer a Wasm core
artifact when the module shape requires it.

## JavaScript And Web

Terlan can emit library-style JavaScript modules:

```sh
terlc build --target js.shared
```

It can also package a browser web artifact:

```sh
terlc init hello-web --profile web
cd hello-web
terlc build --target js.browser
terlc serve
```

The JavaScript standard library is generated from TypeScript declaration
surfaces and lives under `std.js` and related browser namespaces. Missing
TypeScript standard-library or DOM declarations must be intentional and
justified, not accidental.

The JavaScript target validates emitted JavaScript with Oxc and rejects
target-only imports on incompatible targets.

## HTTP

Terlan HTTP is moving into the VM runtime instead of being a thin wrapper over
another framework. The long-term split is strict:

- maintained Rust crates own protocol parsing and cryptography;
- the Terlan VM owns streams, backpressure, cancellation, handler scheduling,
  session actors, hot reload, and fault-tolerance semantics.

`std.http` currently covers request, response, cookies, routing, sessions, TLS
configuration, and VM transport work. ACME/Let's Encrypt support remains part
of the later hardening track.

## Standard Library

The standard library includes core types, collections, object/map support,
JSON, random, regex, ranges, paths/files, logging, templates, testing, VM
primitives, HTTP descriptors, JavaScript bindings, and Wasm ABI types.

Standard-library APIs are expected to be documented and covered by executable
tests. Coverage gates are intentionally strict so release APIs do not silently
outgrow their tests.

## Editor Support

The repository includes editor support for syntax, icons, runnable tests, and
language-server work. VS Code is the most active integration, with Neovim,
Emacs, and IntelliJ tracked as supported editor surfaces.

Editor integrations should serve documentation for modules, structs, functions,
methods, and generated standard-library declarations.

## Development Checks

Run `make test` to rebuild from the local seed and run the complete compiler
and VM test set as a standalone Linux executable. Every test starts in its
own process. A failure or signal fails the suite after the remaining tests
run. The test target can also be used independently.

```sh
./bin/terlc --build-tests --target linux-x86_64-tests --std std suite tests
./suite
```

Use a new output path for each build. To run the compiler tests with their
relative input paths, use the Make targets from the repository root.

| Command | Execution |
|---|---|
| `make test` | Native suite with 100% declaration coverage, discovery comparison, failure isolation and host image checks |
| `make test-image` | Check project replay against a cold build, then compile a saved test image ahead of time and run every test |
| `make test-direct` | Direct VM execution with 100% declaration coverage required |
| `make test-saved` | Portable test image executed by the rebuilt VM |
| `make check` | All four paths, reporting failure if any path fails |

### Git hooks and hosted checks

Run `bash scripts/git_hooks.sh install` once per checkout. The hooks check
the staged diff, parse shell scripts directly from Git, enforce short commit
messages and require the checked tree for pushes to `main` and version tags.
See [Local Git hooks](scripts/git_hooks/README.md) for the scope of this check.

Compiler CI runs the source checks on pushes to `main` and pull requests.
Configure repository variables `TERLAN_SEED_URL` and `TERLAN_SEED_SHA256`
for the native and saved-image jobs. With both variables absent the automatic
compiler job is skipped. Manual runs require both. The proof workflow remains
available by dispatch and also runs the calculus checks.

### Release validation and publication

Release validation requires a successful compiler test job for the requested
commit. It rebuilds from the pinned seed and checks all four execution paths,
proofs and the calculus. A skipped compiler job cannot qualify.

The tag publisher still verifies the annotated tag and requires an attested,
sealed publication bundle for the same commit. The self-hosted validation
workflow produces no distribution or sealed bundle. New publication through
`make publish` remains unavailable until a self-hosted packaging and
attestation path supplies that evidence.

## Documentation

Language and runtime references

- `docs/grammar/TERLAN_SYNTAX_SPEC.ebnf`
- `docs/compiler/TERLAN_CORE_TYPING_SPEC.md`
- `docs/compiler/TERLAN_TARGET_INFERENCE.md`
- `docs/runtime/TVM_EXECUTABLE_IMAGE_SPEC.md`
- `docs/runtime/TVM_NATIVE_DATA_ABI_SPEC.md`
- `docs/runtime/TERLAN_VM_OWNERSHIP.md`
- `docs/runtime/TERLAN_VM_RUNTIME_CONCEPTS.md`
- `docs/runtime/EDITOR_DEBUGGER_SURFACE.md`
