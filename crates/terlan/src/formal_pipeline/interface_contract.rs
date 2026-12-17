//! Public-interface derivation from canonical source modules.

use std::collections::HashMap;

use crate::terlan_hir::{syntax_module_output_to_interface, ModuleInterface};
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::terlan_typeck::{expand_interface_includes, has_struct_includes};

/// Expands source-visible interface shapes to a fixed point before consumers
/// resolve inherited fields. Invalid expansions are never installed.
pub(crate) fn expand_interface_graph<'a>(
    modules: impl IntoIterator<Item = &'a SyntaxModuleOutput>,
    interfaces: &mut HashMap<String, ModuleInterface>,
) {
    let modules = modules.into_iter().collect::<Vec<_>>();
    for _ in 0..modules.len() {
        let mut changed = false;
        for &module in &modules {
            let (mut expanded, errors) = crate::terlan_typeck::expand_syntax_macros_with_interfaces(
                module.clone(),
                interfaces,
            );
            if !errors.is_empty()
                || crate::terlan_hir::expand_syntax_shape_imports(&mut expanded, interfaces)
                    .is_err()
            {
                continue;
            }
            // Only inheritance needs resolved parent fields. Ordinary declarations
            // already have their complete source interface after macro/shape expansion.
            if has_struct_includes(&expanded) {
                let (included, errors) = expand_interface_includes(expanded, interfaces);
                if !errors.is_empty() {
                    continue;
                }
                expanded = included;
            }
            let interface = syntax_module_output_to_interface(&expanded);
            changed |= interfaces.get(&module.module_name).is_none_or(|current| {
                current.to_terlan_interface_type_text() != interface.to_terlan_interface_type_text()
            });
            interfaces.insert(module.module_name.clone(), interface);
        }
        if !changed {
            break;
        }
    }
}

#[cfg(test)]
#[path = "interface_contract_test.rs"]
mod tests;
