//! Resolve implicit module usage from checked receiver dispatch.

use std::{collections::BTreeSet, path::Path};

use crate::{
    formal_pipeline::{
        interface_contract::expand_interface_graph, load_external_interfaces_for_module,
    },
    terlan_hir::{resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface},
    terlan_syntax::parse_interface_module_as_syntax_output,
    terlan_typeck::{
        checked_receiver_calls::used_receiver_imports, type_check_syntax_module_output,
    },
};

/// Only invoked when a whole-module import has no textual reference. A
/// matching method name alone cannot distinguish two receiver providers.
pub(super) fn providers(path: &Path, source: &str) -> BTreeSet<String> {
    let Ok(syntax) = super::super::parse_lint_source(path, source) else {
        return BTreeSet::new();
    };
    let mut interfaces =
        load_external_interfaces_for_module(&path.to_string_lossy(), None, &syntax);
    // Lint can run before a build has emitted any project interfaces.
    // Consult direct source imports under the consumer's own source root.
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let relative = format!("{}.terl", syntax.module_name.replace('.', "/"));
    if absolute.ends_with(&relative) {
        if let Some(root) = absolute
            .ancestors()
            .nth(syntax.module_name.split('.').count())
        {
            let mut modules = Vec::new();
            for name in crate::terlan_syntax::syntax_module_import_identities(&syntax) {
                if name.starts_with("std.") || name == syntax.module_name {
                    continue;
                }
                let file = root.join(format!("{}.terl", name.replace('.', "/")));
                let Ok(text) = std::fs::read_to_string(file) else {
                    continue;
                };
                let Ok(provider) = parse_interface_module_as_syntax_output(&text) else {
                    continue;
                };
                if provider.module_name == name {
                    interfaces.insert(name, syntax_module_output_to_interface(&provider));
                    modules.push(provider);
                }
            }
            expand_interface_graph(&modules, &mut interfaces);
        }
    }
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    used_receiver_imports(|| {
        let _ = type_check_syntax_module_output(&syntax, &resolved);
    })
}
