use super::*;

/// Returns qualified names for interface-owned public and opaque types.
///
/// Inputs:
/// - `interface`: module interface with module name and type declarations.
///
/// Outputs:
/// - Map from local type name to qualified module/type identity.
///
/// Transformation:
/// - Attaches the interface module path to every exported type name so imported
///   signatures can resolve local references deterministically.
pub(crate) fn interface_qualified_type_names(
    interface: &ModuleInterface,
) -> HashMap<String, QualifiedTypeName> {
    let mut names = HashMap::new();
    for name in interface
        .public_types
        .iter()
        .chain(interface.opaque_types.iter())
    {
        let qualified = QualifiedTypeName {
            module: Some(interface.module.clone()),
            name: name.clone(),
        };
        names.insert(name.clone(), qualified.clone());
        names.insert(
            crate::terlan_hir::public_type_path(&interface.module, name),
            qualified,
        );
    }
    names
}

/// Qualifies local named types using an interface-owned type map.
///
/// Inputs:
/// - `ty`: parsed type to rewrite.
/// - `qualified_names`: local names mapped to qualified type identities.
///
/// Outputs:
/// - Type with matching unqualified names rewritten to qualified names.
///
/// Transformation:
/// - Recursively walks compound types and rewrites only names present in the
///   interface qualification map.
pub(crate) fn qualify_type_names(
    ty: &Type,
    qualified_names: &HashMap<String, QualifiedTypeName>,
) -> Type {
    qualify_in_scope(ty, qualified_names, None)
}

/// When checking calls, local types have no module qualifier and a list
/// literal can denote the visible List provider. Both contexts must resolve
/// a public default type path (such as demo.Clock) to its full owner.
pub(crate) fn qualify_in_scope(
    ty: &Type,
    names: &HashMap<String, QualifiedTypeName>,
    current_module: Option<&str>,
) -> Type {
    let qualify = |ty: &Type| qualify_in_scope(ty, names, current_module);
    match ty {
        Type::Named { module, name, args } => {
            let args = args.iter().map(qualify).collect();
            let resolved = match module {
                Some(owner) => names.get(&format!("{owner}.{name}")),
                None => names.get(name),
            };
            let (owner, name) = resolved.map_or((module, name), |ty| (&ty.module, &ty.name));
            Type::Named {
                module: owner
                    .as_ref()
                    .filter(|owner| Some(owner.as_str()) != current_module)
                    .cloned(),
                name: name.clone(),
                args,
            }
        }
        Type::Apply { constructor, args } => Type::Apply {
            constructor: *constructor,
            args: args.iter().map(qualify).collect(),
        },
        Type::List(inner) => {
            let inner = qualify(inner);
            match (current_module, names.get("List")) {
                // A local name has no module qualifier. In List's defining
                // module, erasing the owner would turn the builtin list into
                // an unrelated nominal List and lose element unification.
                (Some("std.collections.List"), Some(list)) if list.module.is_none() => {
                    Type::List(Box::new(inner))
                }
                (Some(_), Some(list)) => Type::Named {
                    module: list.module.clone(),
                    name: list.name.clone(),
                    args: vec![inner],
                },
                _ => Type::List(Box::new(inner)),
            }
        }
        Type::Tuple(items) => Type::Tuple(items.iter().map(qualify).collect()),
        Type::Union(items) => Type::Union(items.iter().map(qualify).collect()),
        Type::Map(fields) => Type::Map(
            fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: qualify(&field.value),
                    required: field.required,
                    readonly: field.readonly,
                })
                .collect(),
        ),
        Type::Function { params, ret } => Type::Function {
            params: params.iter().map(qualify).collect(),
            ret: Box::new(qualify(ret)),
        },
        Type::Callable {
            params,
            ret,
            effects,
        } => crate::terlan_typeck::types::callable_type(
            params.iter().map(qualify).collect(),
            qualify(ret),
            qualify(effects),
        ),
        Type::Array { size, elem } => Type::Array {
            size: *size,
            elem: Box::new(qualify(elem)),
        },
        other => other.clone(),
    }
}
