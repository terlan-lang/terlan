//! Constructor expansion for nominal structs and tagged aliases.

use super::{
    find_alias, resolve, substitute, AliasScope, CoreExpr, CoreRecordExprField, CoreTupleTypeElem,
    CoreType, HashSet,
};

/// A recursive product stored in a local must keep its declared child
/// layouts even when every child happens to be the same narrow variant.
pub(super) fn type_recursive_children(
    identity: &str,
    args: &mut [CoreExpr],
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) {
    let Some((_, alias)) = find_alias(identity, module, imports, aliases) else {
        return;
    };
    if !alias.recursive || !alias.params.is_empty() {
        return;
    }
    let CoreType::Tuple(fields) = &alias.body else {
        return;
    };
    for (field, arg) in fields.iter().skip(1).zip(args) {
        let (CoreTupleTypeElem::Type(CoreType::Named(name))
        | CoreTupleTypeElem::Field {
            ty: CoreType::Named(name),
            ..
        }) = field
        else {
            continue;
        };
        if let Some(body) = super::recursive_union(name, &alias.module, &alias.imports, aliases) {
            *arg = CoreExpr::Cast {
                expr: Box::new(std::mem::replace(arg, CoreExpr::Int(0))),
                target_type: body,
            };
        }
    }
}

/// Materializes a generic struct with its nominal application and checked
/// field witnesses, rather than the declaration's unresolved layout template.
pub(super) fn explicit_struct_constructor(
    identity: &str,
    type_args: &[CoreType],
    args: &[CoreExpr],
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    expand_recursive: bool,
) -> Option<CoreExpr> {
    if type_args.is_empty() {
        return None;
    }
    let (canonical, alias) = find_alias(identity, module, imports, aliases)?;
    let CoreType::Struct { fields, .. } = &alias.body else {
        return None;
    };
    if fields.len() != args.len() || alias.params.len() != type_args.len() {
        return None;
    }
    let values = alias
        .params
        .iter()
        .cloned()
        .zip(type_args.iter().cloned())
        .collect();
    let fields = fields
        .iter()
        .zip(args)
        .map(|(field, value)| CoreRecordExprField {
            key: field.name.clone(),
            required: true,
            value: CoreExpr::Cast {
                expr: Box::new(value.clone()),
                target_type: resolve(
                    &substitute(&field.ty, &values),
                    &alias.module,
                    &alias.imports,
                    aliases,
                    &mut HashSet::new(),
                    expand_recursive,
                ),
            },
        })
        .collect();
    Some(CoreExpr::Cast {
        expr: Box::new(CoreExpr::RecordConstruct {
            name: canonical.clone(),
            fields,
        }),
        target_type: CoreType::Apply {
            constructor: canonical,
            args: type_args.to_vec(),
        },
    })
}

pub(super) fn transparent_alias_constructor_tag(
    identity: &str,
    arity: usize,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) -> Option<String> {
    let (_, alias) = find_alias(identity, module, imports, aliases)?;
    let CoreType::Tuple(elements) = &alias.body else {
        return None;
    };
    if elements.len() != arity.saturating_add(1) {
        return None;
    }
    let tag = match elements.first()? {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    };
    let scope = AliasScope {
        inventory: aliases.inventory,
        parameters: &alias.params,
        defer_inferred_constructors: aliases.defer_inferred_constructors,
    };
    // The tag can itself be a named atom alias. Resolve it in the tuple
    // provider's scope, just as we resolve the constructor's storage type.
    match resolve(
        tag,
        &alias.module,
        &alias.imports,
        &scope,
        &mut HashSet::new(),
        false,
    ) {
        CoreType::AtomLiteral(tag) => Some(tag),
        _ => None,
    }
}
