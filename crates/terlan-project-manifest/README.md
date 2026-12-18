# Terlan project manifests

This crate parses `terlan.toml` from source text and validates package metadata,
source roots, dependencies, and build profiles. It uses the supplied path for
diagnostics and leaves file access to the caller.

## Usage

```rust
use std::path::Path;
use terlan_project_manifest::parse_project_manifest;

let source = "[package]\nname = \"demo\"\nversion = \"1.0.0\"\n";
let manifest = parse_project_manifest::<()>(source, Path::new("terlan.toml")).unwrap();
assert_eq!(manifest.package.name, "demo");
```

Use `()` to validate the manifest alone. The compiler supplies its descriptor
type, loads the accelerator contract from the package directory, and checks
the declared schema before attaching it.

Run `cargo test --locked -p terlan-project-manifest` for the parser tests.
The compiler owns integration tests for project builds, accelerator loading,
and the VM TLS bridge.
