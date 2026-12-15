# Terlan C++ Metadata Extractor

This standalone tool is the maintained-Clang boundary for generic C++
bindings. It uses Clang LibTooling and AST Matchers to consume a compilation
database and emit `terlan.cpp.metadata.v1`. The Terlan compiler consumes that
JSON; it does not parse C++ source or compiler-specific AST dumps.

The ordinary repository gate validates the committed fixture result offline:

```sh
make cpp-binding-metadata-extractor-check
```

Live reproduction requires CMake, Clang/LLVM development packages, and an
explicit opt-in:

```sh
TERLAN_CPP_METADATA_LIVE=1 make cpp-binding-metadata-extractor-live-check
```

The tool reads compile commands through Clang's `CommonOptionsParser`. Package
policy is deliberately absent from its output: ownership, thread safety,
selection, and rejection decisions belong to `terlan.cpp.mapping.v1`.
Complete record declarations include normalized non-static field names and
structured type metadata so package policy can review copied value mappings
without reparsing a header.
Complete enum declarations include named enumerators and exact Clang-evaluated
discriminants. Package policy maps a reviewed subset to symbolic Terlan atoms;
the integer values remain provenance and are never part of the public binding.
Record metadata distinguishes all direct bases from the subset reachable by a
public derived-to-base conversion; generated inherited-method adapters use
only the latter.
Unannotated non-const C++ reference parameters are classified as `in_out`;
explicit `CV_OUT` and `CV_IN_OUT` annotations remain authoritative. This lets
ordinary upstream mutation APIs drive generated CXX mutable-free-function
adapters without package-authored metadata patches.

The live gate normalizes only the producer version, which naturally varies by
installed Clang release. All declaration, type, source, annotation, overload,
and compile-command facts must match the committed result.

Packages with same-named headers or transitive public declarations can opt into
canonical matching with `--exact-headers`. Pair it with `--header-root PATH` to
emit source paths relative to a stable package root. `--public-only` excludes
private and protected declarations while retaining namespace declarations.
Repeat `--qualified-symbol NAME` to emit only exact qualified declarations
from those headers. This lets packages select an opaque record and a small
callable slice without importing every method declared beside that record.
Callable IDs distinguish primary templates, non-template overloads, and
concrete template specializations; for example `item()`, `item<type>()`, and
`Scalar::to<long>()` cannot collapse during deterministic deduplication.
Repeat `--symbol-id ID` when one qualified name still denotes multiple
overloads or specializations. Filtering happens after overload-family counts
are computed, so the selected declaration retains truthful ambiguity facts.

## Public API inventory

`--inventory --header-root DIR` emits `terlan.cpp.inventory.v1` for all
public declarations in the selected namespace that originate under DIR
and are reachable from the supplied translation unit. Use an umbrella
header in that unit. Inventory mode traverses source declarations and
skips implicit instantiations, function-local names, deleted functions,
anonymous namespaces and non-public enclosing classes. It records public
constructors, destructors, member and free functions, type aliases, records,
enums, enumerators, fields and variables. The Clang USR identifies each
overload separately. Paths are relative to DIR. Aliases include their
underlying spelling and callable entries include a signature.

Inventory is a separate output mode. Do not feed its rows to the generator
as reviewed ABI metadata. A package can associate USRs with exported Terlan
functions and report the remaining declarations. A mapping for a record
never establishes coverage of any of its member functions. Pin the Clang
major version when comparing inventories because USRs and type spellings
can change between releases.
