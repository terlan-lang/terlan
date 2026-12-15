//! Disambiguate an imported value from a module prefix before checking and lowering.
use super::*;

/// The parser treats an uppercase call prefix as a module. A selected
/// zero-payload type is also a value. Recover the same field access as a
/// let-bound receiver while keeping explicit modules and existing calls intact.
pub(super) fn resolve(
    module: &mut SyntaxModuleOutput,
    resolved: &ResolvedModule,
    aliases: &HashMap<String, TypeAlias>,
    modules: &HashMap<String, String>,
) {
    let mut values = HashMap::new();
    for (name, imported) in &resolved.imported_types {
        if modules
            .get(name)
            .is_some_and(|provider| provider != &imported.source_module)
        {
            continue;
        }
        let Some(alias) = aliases.get(name) else {
            continue;
        };
        if alias.is_opaque
            || !alias.params.is_empty()
            || !matches!(
                expand_type_aliases(&alias.body, aliases),
                Type::LiteralAtom(_)
            )
        {
            continue;
        }
        if let Some(interface) = resolved.interface_map.get(&imported.source_module) {
            values.insert(name.as_str(), interface);
        }
    }
    if values.is_empty() {
        return;
    }
    for declaration in &mut module.declarations {
        crate::value_lifecycle::visit_declaration_exprs_mut(&mut declaration.payload, |expr| {
            if expr.kind != SyntaxExprKind::Call {
                return;
            }
            let Some(provider) = expr.remote.as_deref().and_then(|name| values.get(name)) else {
                return;
            };
            let Some(callee) = expr.children.first_mut() else {
                return;
            };
            let Some(method) = callee.text.as_ref() else {
                return;
            };
            let key = (method.clone(), expr.arity);
            if provider.functions.contains_key(&key)
                || provider.function_overloads.contains_key(&key)
            {
                return;
            }
            let mut receiver = callee.clone();
            receiver.kind = SyntaxExprKind::Var;
            receiver.text = expr.remote.take();
            callee.kind = SyntaxExprKind::FieldAccess;
            callee.arity = 1;
            callee.children.push(receiver);
        });
    }
}
