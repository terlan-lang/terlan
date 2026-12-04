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
    match ty {
        Type::Named {
            module: None,
            name,
            args,
        } => {
            let args = args
                .iter()
                .map(|arg| qualify_type_names(arg, qualified_names))
                .collect();
            if let Some(qualified) = qualified_names.get(name) {
                Type::Named {
                    module: qualified.module.clone(),
                    name: qualified.name.clone(),
                    args,
                }
            } else {
                Type::Named {
                    module: None,
                    name: name.clone(),
                    args,
                }
            }
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            let args = args
                .iter()
                .map(|arg| qualify_type_names(arg, qualified_names))
                .collect();
            let visible_name = format!("{module}.{name}");
            if let Some(qualified) = qualified_names.get(&visible_name) {
                Type::Named {
                    module: qualified.module.clone(),
                    name: qualified.name.clone(),
                    args,
                }
            } else {
                Type::Named {
                    module: Some(module.clone()),
                    name: name.clone(),
                    args,
                }
            }
        }
        Type::List(inner) => Type::List(Box::new(qualify_type_names(inner, qualified_names))),
        Type::Tuple(items) => Type::Tuple(
            items
                .iter()
                .map(|item| qualify_type_names(item, qualified_names))
                .collect(),
        ),
        Type::Union(items) => Type::Union(
            items
                .iter()
                .map(|item| qualify_type_names(item, qualified_names))
                .collect(),
        ),
        Type::Map(fields) => Type::Map(
            fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: qualify_type_names(&field.value, qualified_names),
                    required: field.required,
                    readonly: field.readonly,
                })
                .collect(),
        ),
        Type::Function { params, ret } => Type::Function {
            params: params
                .iter()
                .map(|param| qualify_type_names(param, qualified_names))
                .collect(),
            ret: Box::new(qualify_type_names(ret, qualified_names)),
        },
        Type::Callable {
            params,
            ret,
            effects,
        } => crate::terlan_typeck::types::callable_type(
            params
                .iter()
                .map(|param| qualify_type_names(param, qualified_names))
                .collect(),
            qualify_type_names(ret, qualified_names),
            qualify_type_names(effects, qualified_names),
        ),
        Type::Array { size, elem } => Type::Array {
            size: *size,
            elem: Box::new(qualify_type_names(elem, qualified_names)),
        },
        other => other.clone(),
    }
}
