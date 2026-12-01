# Changelog

## 0.0.11

### Compiler correctness

- Preserve declared generic parameter order, imported generic trait results,
  generic receiver specialization, and contextual union identity through
  package interfaces and native lowering.
- Make failed compilation transactional: valid dependency interfaces remain
  available and native planning stops after fatal frontend diagnostics.
- Make type imports retain their provider's receiver and static operations,
  while unqualified functions and constructors still require explicit imports.
- Include type-only dependencies and imported support modules in focused test
  closures without treating support modules as tests or coverage owners.

### Compilation performance

- Compile focused tests and VM entry points from their reachable import closure,
  excluding unused modules and native providers from normal and low-memory
  builds.
- Reuse unchanged dependency interfaces, compiler candidates, native planning
  artifacts, and one validation feature graph across local checks.
- Report phase timings, current RSS, peak RSS, reachable work, cache outcomes,
  and periodic planning progress for slow compiler operations.

### Standard library and JavaScript

- Add lazy `Option.with_default_else` and overflow-safe
  `Int.checked_mul_div` operations.
- Resolve local TypeScript declaration imports, re-exports, class members, and
  inheritance when generating bindings. Public aliases retain typed members
  instead of becoming `Dynamic`. Generated manifests pin transitive inputs and
  report incomplete coverage for unsupported declarations.

### Before upgrading

Regenerate package interfaces and rebuild applications, tests, and native
packages with the 0.0.11 compiler. Existing source remains compatible, but
cached interfaces produced by older compilers do not contain the corrected
generic and type-import closure metadata.

Release notes describe changes users will notice, compatibility and security
impacts, and any action required when upgrading. They are not an engineering
activity log. Internal implementation and validation details belong in maintainer
documentation; unchanged capabilities do not need a release recap.

## 0.0.10

### Language contracts

- Allow explicit constructors to return their declared result type, including
  `Option[T]` and `Result[T, E]`, without requiring validation annotations.
- Preserve concrete generic arguments through imported trait dispatch and
  nested managed result layouts.

### Standard library and runtime

- Add exact binary file output with `std.io.File.write_bytes`.
- Add owner-authenticated `Process.unlink`, `Process.demonitor`, and
  `Process.release` lifecycle operations.

### Applications and JavaScript

- Build native applications as a single executable with the application image
  and VM embedded, removing the separate VM directory from application deployment.
- Generate JavaScript bindings from local TypeScript declarations or a manifest
  of pinned declaration inputs. Supported bindings include writable properties,
  complete data-record constructors, and callback lifecycle helpers.
- Generate typed CSS and bundle application stylesheets through the web build.
- Use Angular.ts's Terlan integration package for Angular binding generation
  and component lifecycle helpers.

### Package publishing

- Derive default package compiler requirements from the current minor release,
  so freshly published packages remain resolvable by the compiler that built them.

### Before upgrading

Rebuild applications and native packages with the new compiler. Native methods
now use a bodyless `@compiler.native` declaration; remove the annotation's
redundant symbol argument and the `native.` body from handwritten declarations.
Generated JavaScript bindings retain their generator-owned interop declarations.

`FixedArray` is now `Array`, and public type paths use the owning module directly.
Update imports and type annotations accordingly. Typed CSS accepts property
values directly, replacing the previous optional-property wrappers and getters.

The compiler's `terlc bind angular-ts` command has been removed. Use Angular.ts's
`integrations/terlan` package, which calls `terlc bind typescript --manifest` and
records the selected runtime version and declaration hashes.

## 0.0.9

### Compiler updates

- Add `terlc self-update` to install the latest stable GitHub release, list
  available versions, or choose a version explicitly or interactively.

### Build and release reliability

- Reuse unchanged compiler and validation artifacts, and resume interrupted
  release preparation without repeating completed work.
- Fix compiled calls and nested collection values involving generic unions.
- Find the installed storage worker beside the VM when durable storage is
  configured, while allowing other applications to run without that worker.
- Build library and service projects without requiring a `Main` module.

### Before upgrading

Rebuild compiled applications with the 0.0.9 compiler and use its bundled VM and
native worker. The generated native call interface has changed.

## 0.0.8

### Reliability and security

- Boolean expressions that conditionally perform I/O now evaluate correctly
  in compiled applications and scripts, fixing incorrect results and crashes.
- Native workers are prevented from accessing files and connections through
  unintentionally inherited handles.

### Before upgrading

Foundations tracing and OTLP export are temporarily unavailable. Logging and
metrics remain supported. If your application relies on Foundations tracing,
you will need another tracing solution before upgrading.

[Install Terlan](https://github.com/terlan-lang/terlan/blob/v0.0.8/README.md#install)
or choose the archive for your operating system and CPU architecture from the
release assets.

## 0.0.7

- Adopt ahead-of-time compilation and `terlan-vm` as the native
  execution path for applications, tests, and the REPL, replacing the
  interpreter-based runtime.
- Run actors concurrently across multiple CPU cores.
- Add executable `.terls` scripts with top-level expressions, no explicit
  `main` function, and inline assertions that report failures to the caller.
- Package the compiler, VM, native worker, standard library, and editor
  support together for Linux, macOS, and Windows on x86_64 and ARM64.
- Remove legacy Erlang/OTP target options and move VM-facing standard-library
  APIs to `std.vm`.
- Add `terlc migrate pattern-head` as a dry-run-first migration assist for
  rejected reverse-alias function-head patterns, with `--write` and `--json`
  modes.

## 0.0.6

- Add an experimental `terlan-vm` distribution alongside the existing
  Erlang/OTP runtime.

## 0.0.5

- Add static-site project scaffolding and `terlc static` commands for emitting,
  checking, and serving static pages from Terlan source, templates, Markdown,
  and imported assets.
- Add typed template validation for HTML, Markdown, JSON, YAML, TOML, and text
  artifact templates, including escaped interpolation and component prop checks.
- Improve HTTP serving, route matching, live
  reload, structured handler logs, dev error pages, cookies, and response
  metadata.
- Add TLS configuration support for manual certificates, local internal TLS,
  and ACME planning with Let's Encrypt defaults and ZeroSSL fallback metadata.
- Add `std.db.Postgres`, typed SQL form validation, and `terlc db` migration
  commands.
- Expand `std.js` bindings for JavaScript and browser DOM APIs.
- Add editor packages for VS Code, Neovim, Emacs, IntelliJ, shared Terlan file
  icons, and Terlan language-server support.
- Add `std.sync.Resource`, `std.log`, `std.template`, `std.http.Router`,
  `std.http.Tls`, and `std.core.Object` release surfaces.

## 0.0.4

- Add the experimental JavaScript build target for library-style ES module
  output through `terlc build --target js`.
- Add explicit JavaScript target profiles for shared, browser, and worker
  output validation.
- Add generated `std.js` bindings for the first standard JavaScript surface:
  `String`, `Array`, `Promise`, `Dom.Document`, and `Dom.HTMLElement`.
- Add browser packaging with `terlc build --target js.browser`, producing a
  runnable `_build/web` artifact with JavaScript modules, imported assets, and
  manifest-declared static assets.
- Add `terlc serve` for local validation and serving of packaged web artifacts.
- Add `terlc init --profile web` to scaffold a minimal browser module, HTTP
  handler module, web assets directory, and project manifest.
- Add `std.http.Request`, `std.http.Response`, `std.http.Error`, and
  `std.data.Json` as the first HTTP/JSON standard-library surface for web
  handlers.
- Add target-profile diagnostics that reject JavaScript-only standard-library
  imports on non-JavaScript targets.

## 0.0.3

- Promote `.terl` as the canonical Terlan source extension and `.terli` as the
  interface extension.
- Improve `terlc init`, `terlc build`, `terlc test`, `terlc repl`, command help,
  and version reporting.
- Add generated standard-library documentation.
- Expand implicit prelude support for core types and target-neutral type
  introspection.
- Add typed `std.core.Error` and derive-aware error inheritance.

## 0.0.2

- Publish the 0.0.2 language-feature and base-standard-library release.
- Add semicolon-separated expression sequencing support for function bodies.
- Add receiver methods, mutable receiver command-style calls, and receiver-aware
  pipe dispatch.
- Add trait conformance support through `implements`, explicit `impl` blocks,
  trait default methods, and generic-bound dispatch.
- Add function-value invocation with `f.(args)`.
- Add portable `Atom["name"]` singleton aliases.
- Expand `std.core` support for `Unit`, `Option`, `Result`, `Ordering`,
  `Bool`, `Int`, `Float`, and `String`.
- Add `std.collections` APIs for `List`, `Map`, `Set`, `Iterable`,
  `Iterator`, and `Enumerable`.
- Add `std.io.File` text APIs and constrained negative diagnostics for invalid
  `std.io` calls.
- Remove redundant early std modules and aliases that are not part of the
  release surface: `std.core.Atom`, `std.core.Function`, `std.core.Identity`,
  and `std.test.Test.assert`.

## 0.0.1

- Publish the first usable-program milestone.
- Include `terlc init` and `terlc build` for applications running on Erlang/BEAM.
- Include initial `std.core` and `std.io` support for simple programs.
- Add release packaging for Linux x86_64.
