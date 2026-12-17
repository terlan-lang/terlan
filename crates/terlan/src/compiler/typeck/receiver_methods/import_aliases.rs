//! Preserve selected import aliases without changing callable provider identity.

use super::{ReceiverMethodDispatchSignature, SyntaxDeclarationPayload, SyntaxModuleOutput};
use crate::terlan_syntax::SyntaxImportKind;

pub(super) fn extend(
    module: &SyntaxModuleOutput,
    methods: &mut Vec<((String, usize), ReceiverMethodDispatchSignature)>,
) {
    let mut aliases = Vec::new();
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            ..
        } = &declaration.payload
        else {
            continue;
        };
        for item in items {
            let Some(alias) = item.as_alias.as_ref().filter(|alias| *alias != &item.name) else {
                continue;
            };
            for ((name, arity), signature) in methods.iter() {
                if name == &item.name
                    && signature.imported_from.as_deref() == Some(module_name.as_str())
                {
                    let mut signature = signature.clone();
                    signature
                        .source_name
                        .get_or_insert_with(|| item.name.clone());
                    aliases.push(((alias.clone(), *arity), signature));
                }
            }
        }
    }
    methods.extend(aliases);
}
