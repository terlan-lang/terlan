use std::collections::{HashMap, HashSet};

use crate::terlan_hir::ModuleInterface;
use crate::terlan_syntax::{
    syntax_module_import_identities, SyntaxDeclarationPayload, SyntaxImportKind, SyntaxModuleOutput,
};

/// Loads the minimal embedded and source-backed std interface closure for one test module.
pub(crate) fn checked_in_std_interfaces_for_module(
    module: &SyntaxModuleOutput,
) -> HashMap<String, ModuleInterface> {
    let mut catalog = HashMap::new();
    crate::formal_pipeline::load_embedded_std_interfaces(&mut catalog, None);
    let mut pending = syntax_module_import_identities(module)
        .into_iter()
        .filter(|module_name| module_name.starts_with("std."))
        .collect::<Vec<_>>();
    pending.extend(
        crate::terlan_hir::syntax_module_output_to_interface(module)
            .dependency_modules
            .into_iter()
            .filter(|module_name| module_name.starts_with("std.")),
    );
    pending.extend(collapsed_std_module_candidates(module));
    let mut selected = HashSet::new();
    let mut interfaces = HashMap::new();
    let mut source_modules = Vec::new();

    while let Some(module_name) = pending.pop() {
        if !selected.insert(module_name.clone()) {
            continue;
        }
        let interface = if let Some(interface) = catalog.get(&module_name).cloned() {
            interface
        } else {
            let active = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
            let Some(path) =
                crate::commands::source_libraries::imported_std_source_path(&module_name, &active)
            else {
                continue;
            };
            let source = std::fs::read_to_string(&path).expect("read shipped test dependency");
            let syntax = crate::formal_pipeline::parse_source_as_syntax_output(
                &path.to_string_lossy(),
                &source,
            )
            .expect("parse shipped test dependency");
            assert_eq!(syntax.module_name, module_name);
            let interface = crate::terlan_hir::syntax_module_output_to_interface(&syntax);
            source_modules.push(syntax);
            interface
        };
        pending.extend(interface.dependency_modules.iter().cloned());
        interfaces.insert(module_name, interface);
    }
    crate::formal_pipeline::interface_contract::expand_interface_graph(
        &source_modules,
        &mut interfaces,
    );
    interfaces
}

fn collapsed_std_module_candidates(module: &SyntaxModuleOutput) -> Vec<String> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                import_kind: SyntaxImportKind::Module,
                module_name,
                items,
                ..
            } if module_name.starts_with("std.") && !items.is_empty() => Some((module_name, items)),
            _ => None,
        })
        .flat_map(|(module_name, items)| {
            items
                .iter()
                .map(move |item| format!("{module_name}.{}", item.name))
        })
        .collect()
}
