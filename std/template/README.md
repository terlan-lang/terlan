# Std Template Internals

This directory owns the portable source-level template API used by HTML and
artifact-template compilation. Concrete parsing, escaping, validation, and
rendering are compiler-owned; source code works with typed template fragment
values instead of untyped strings.

## Responsibilities

- Define the trusted HTML fragment type used by template interpolation.
- Provide explicit helpers for trusted conversion and fragment joining.
- Keep raw HTML escape hatches rare and visible in source.
- Preserve a target-neutral path for Markdown, JSON, YAML, TOML, and text
  artifact templates.

## Public Surface

- `std.template.Template.Html`: opaque trusted HTML fragment.
- `std.template.Template.trusted`: explicit trusted HTML conversion.
- `std.template.Template.empty`: empty trusted HTML fragment.
- `std.template.Template.join`: concatenates trusted fragments.
- `std.template.Template.to_string`: reads already trusted fragment bytes.

## Core Model

Plain `String` interpolation is escaped as text by the template compiler.
`Html` is the separate type for values that are already trusted to contain HTML.
The package owns the opaque string representation and all four fragment helpers.
Joining reuses `std.core.String.join`; no helper call is replaced by its module
or function name. The compiler still owns checked template syntax, escaping,
diagnostics, and generated render plans. That rendering machinery remains a
separate ownership concern.

Important invariants:

- `String` is not implicitly trusted HTML.
- `trusted` is explicit and should be rare.
- `join` accepts already trusted fragments only.
- Template helpers do not introduce template-specific control flow.

## Linking scripts and stylesheets

A `.terl.html` file can use a complete URL or a literal local path with
dynamic query values.

```html
<link rel="stylesheet" href="/assets/theme.css?v={version}">
<script src="{script}" defer="{deferred}"></script>
```

Use `String` for `version` and `script`, and `Bool` for `deferred`.
The renderer omits a false flag and emits a true flag by presence. This
also applies to `async` and `nomodule`. Complete URL attributes use the
same checks with single quotes, double quotes or no quotes. Use trusted
asset locations. URL scheme checks do not establish trust in a script.

Inside a quoted query, the renderer percent-encodes each dynamic string.
For example, `a&b` becomes `a%26b`. Write separators such as `&amp;`
in the template. Inline HTML uses `${version}` for the same query value.
The literal destination must start with `?` or a single slash followed
by a local path. Keep the path and fragment literal. Interpolation in
script and style bodies, event handlers and style attributes is rejected.

## Edge Cases

- User-provided strings must be escaped before entering HTML output unless they
  are explicitly converted through `trusted`.
- Optional and result values must be handled by user code before interpolation.
- Lists do not auto-render; callers join trusted fragments explicitly.

## Types And Interfaces

`Html`
: Opaque trusted HTML fragment type.

`trusted`
: Explicit conversion from `String` to trusted `Html`.

`empty`
: Empty trusted fragment used by generated templates and helpers.

`join`
: Concatenates trusted fragments in source order.

## Testing Notes

- Positive source tests live beside the module as `TemplateTest.terl`.
- Runtime rendering tests live in the compiler/template command tests.
- Source-authority tests execute changed and renamed providers, plus rejection
  tests for untrusted strings and imported opaque constructors.
