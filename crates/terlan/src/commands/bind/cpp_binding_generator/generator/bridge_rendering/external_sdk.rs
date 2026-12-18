//! Emit SDK search paths and Cargo invalidation inputs together.

use super::{render_linked_library, BTreeSet, CppExternalRoot};

pub(super) fn render(build: &mut String, roots: &[CppExternalRoot]) {
    if roots.is_empty() {
        return;
    }
    for key in [
        "CPATH",
        "CPLUS_INCLUDE_PATH",
        "LIBRARY_PATH",
        "INCLUDE",
        "LIB",
    ] {
        build.push_str(&format!(
            "    println!(\"cargo:rerun-if-env-changed={key}\");\n"
        ));
    }
    for (index, external) in roots.iter().enumerate() {
        let variable = format!("external_root_{index}");
        build.push_str(&format!(
            "    println!(\"cargo:rerun-if-env-changed={}\");\n    let {variable} = std::path::PathBuf::from(std::env::var_os({:?}).expect({:?}));\n",
            external.env,
            external.env,
            format!("{} must point at the external C++ SDK root", external.env)
        ));
        for root in &external.include_roots {
            build.push_str(&format!("    build.include({variable}.join({root:?}));\n"));
        }
        for path in &external.library_search_paths {
            build.push_str(&format!(
                "    println!(\"cargo:rustc-link-search=native={{}}\", {variable}.join({path:?}).display());\n"
            ));
        }
        for library in &external.linked_libraries {
            render_linked_library(build, "    ", library);
        }
        // Watch all search directories. A new file in an earlier directory
        // can shadow the previous winner without changing its timestamp.
        let mut watched = BTreeSet::new();
        for input in external
            .include_roots
            .iter()
            .chain(&external.library_search_paths)
            .chain(&external.rebuild_inputs)
        {
            if !watched.insert(input) {
                continue;
            }
            build.push_str(&format!(
                "    println!(\"cargo:rerun-if-changed={{}}\", {variable}.join({input:?}).display());\n"
            ));
        }
    }
}
