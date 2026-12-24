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

/// Keep the cast as the sole layout witness for a checked product.
/// A union still needs the constructor to identify its selected variant.
pub(super) fn resolve_cast_constructor(
    value: &mut CoreExpr,
    target: &CoreType,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
    expand_recursive: bool,
) -> bool {
    let CoreExpr::ConstructorCall {
        constructor,
        constructor_identity,
        type_args,
        args,
    } = value
    else {
        return false;
    };
    let identity = constructor_identity.as_deref().unwrap_or(constructor);
    if let Some(tag) =
        transparent_alias_constructor_tag(identity, args.len(), module, imports, aliases)
    {
        for ty in type_args {
            *ty = resolve(
                ty,
                module,
                imports,
                aliases,
                &mut HashSet::new(),
                expand_recursive,
            );
        }
        for arg in args.iter_mut() {
            super::resolve_expr(arg, module, imports, aliases, expand_recursive);
        }
        if matches!(target, CoreType::Tuple(_)) {
            let mut items = Vec::with_capacity(args.len() + 1);
            items.push(CoreExpr::Atom(tag));
            items.append(args);
            *value = CoreExpr::Tuple(items);
        }
        return true;
    }

    // Only the matching nominal owner can supply field types when the
    // inferred arguments survive solely on the specialization cast.
    if aliases.defer_inferred_constructors || !type_args.is_empty() {
        return false;
    }
    let CoreType::Apply {
        constructor,
        args: inferred,
    } = target
    else {
        return false;
    };
    let Some((canonical, alias)) = find_alias(identity, module, imports, aliases) else {
        return false;
    };
    if &canonical != constructor {
        return false;
    }
    let Some(mut record) =
        struct_value(&canonical, alias, inferred, args, aliases, expand_recursive)
    else {
        return false;
    };
    super::resolve_expr(&mut record, module, imports, aliases, expand_recursive);
    *value = record;
    true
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
    let record = struct_value(
        &canonical,
        alias,
        type_args,
        args,
        aliases,
        expand_recursive,
    )?;
    Some(CoreExpr::Cast {
        expr: Box::new(record),
        target_type: CoreType::Apply {
            constructor: canonical,
            args: type_args.to_vec(),
        },
    })
}

fn struct_value(
    canonical: &str,
    alias: &super::Alias,
    type_args: &[CoreType],
    args: &[CoreExpr],
    aliases: &AliasScope<'_>,
    expand_recursive: bool,
) -> Option<CoreExpr> {
    let CoreType::Struct { fields, .. } = &alias.body else {
        return None;
    };
    if type_args.is_empty() || fields.len() != args.len() || alias.params.len() != type_args.len() {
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
    Some(CoreExpr::RecordConstruct {
        name: canonical.to_owned(),
        fields,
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

pub(super) fn prepare_shared_record(
    owner: &str,
    args: &mut [CoreType],
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) {
    if let Some((_, alias)) = find_alias(owner, module, imports, aliases) {
        if let CoreType::Struct { fields, .. } = &alias.body {
            crate::compiler::native_ir::dynamic_return::prepare_record_storage(
                fields,
                &alias.params,
                args,
            );
        }
    }
}

pub(super) fn prepare_stored_callback(
    value: &mut CoreExpr,
    module: &str,
    imports: &[String],
    aliases: &AliasScope<'_>,
) {
    if let CoreExpr::Lam {
        parameter_types, ..
    } = value
    {
        // A stored closure must accept the same shared layout as its
        // enclosing record before specializing calls inside its body.
        for ty in parameter_types.iter_mut().flatten() {
            crate::compiler::native_ir::dynamic_return::prepare_shared_payload(
                ty,
                |owner, args| {
                    prepare_shared_record(owner, args, module, imports, aliases);
                },
            );
        }
    }
}
