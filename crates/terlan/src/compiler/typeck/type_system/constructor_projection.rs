//! Evaluates TypeScript conditional projections on checked signatures.

use super::*;
use crate::support::js_binding_registry as bindings;
use std::collections::HashSet;

pub(crate) fn is_function_or_constructor(value: &Type) -> bool {
    match value {
        Type::Function { .. } | Type::Callable { .. } | Type::Never => true,
        Type::Union(arms) => arms.iter().all(is_function_or_constructor),
        Type::Named {
            module: Some(module),
            name,
            ..
        } => {
            is_variadic_function(module, name)
                || is_variadic_constructor(module, name)
                || bindings::is_constructor(&public_type_path(module, name))
                || bindings::is_callable(&public_type_path(module, name))
        }
        _ => false,
    }
}

pub(super) fn factory(arguments: &[Type]) -> Option<Type> {
    let [value] = arguments else {
        return None;
    };
    match value {
        Type::Union(arms) => Some(normalize_union(
            arms.iter()
                .map(|arm| factory(std::slice::from_ref(arm)))
                .collect::<Option<Vec<_>>>()?,
        )),
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            if is_variadic_constructor(module, name) {
                let function = if name == "VariadicConstructorOf" {
                    "VariadicFunction"
                } else {
                    "VariadicCallable"
                };
                return Some(callable(function, args.clone()));
            }
            let path = public_type_path(module, name);
            if let Some(signature) = bindings::constructor_signature(&path) {
                return binding_type(signature.factory.as_deref()?, &signature.parameters, args);
            }
            if bindings::is_constructor(&path) {
                if !args.is_empty() {
                    return None;
                }
                let signature = bindings::fixed_constructor_signature(&path)?;
                let params = signature
                    .parameters
                    .iter()
                    .map(|param| binding_type(&param.ty, &[], &[]))
                    .collect::<Option<Vec<_>>>()?;
                return Some(Type::Function {
                    params,
                    ret: Box::new(binding_type(&signature.return_type, &[], &[])?),
                });
            }
            known_non_constructor(value).then(|| value.clone())
        }
        _ => known_non_constructor(value).then(|| value.clone()),
    }
}

pub(super) fn map_instance(arguments: &[Type]) -> Option<Type> {
    let [value, Type::Named { module, name, args }] = arguments else {
        return None;
    };
    if args.as_slice() != [callable("ConstructorInstance", vec![])] {
        return None;
    }
    map_constructor_instances(value, &|instance| Type::Named {
        module: module.clone(),
        name: name.clone(),
        args: vec![instance],
    })
}

pub(super) fn result(arguments: &[Type]) -> Option<Type> {
    let [value] = arguments else {
        return None;
    };
    map_constructor_instances(value, &|instance| instance)
}

pub(super) fn arguments(arguments: &[Type]) -> Option<Type> {
    let [value] = arguments else {
        return None;
    };
    let mut domains = Vec::new();
    let mut unrestricted = false;
    constructor_domains(value, &mut domains, &mut unrestricted)?;
    Some(
        domains
            .into_iter()
            .reduce(|left, right| Type::Named {
                module: Some("std.js.Intersection".into()),
                name: "Intersection".into(),
                args: vec![left, right],
            })
            .unwrap_or_else(|| {
                if unrestricted {
                    argument_array(unknown())
                } else {
                    Type::Never
                }
            }),
    )
}

fn constructor_domains(
    value: &Type,
    domains: &mut Vec<Type>,
    unrestricted: &mut bool,
) -> Option<()> {
    if let Type::Union(arms) = value {
        return arms
            .iter()
            .try_for_each(|arm| constructor_domains(arm, domains, unrestricted));
    }
    if known_non_constructor(value) {
        return Some(());
    }
    let domain = match factory(std::slice::from_ref(value))? {
        Type::Function { params, .. } if params.is_empty() => argument_array(Type::Never),
        Type::Function { params, .. } => Type::Tuple(params),
        Type::Callable { params, .. } if params.is_empty() => argument_array(Type::Never),
        Type::Callable { params, .. } => Type::Tuple(params),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if is_variadic_function(&module, &name) => match args.first()? {
            Type::Named {
                module: Some(module),
                name,
                args,
            } if module == "std.js.Callable" && args.is_empty() => match name.as_str() {
                "NeverArguments" => argument_array(Type::Never),
                "AnyArguments" | "UnknownArguments" => {
                    *unrestricted = true;
                    return Some(());
                }
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    if !domains.contains(&domain) {
        domains.push(domain);
    }
    Some(())
}

fn argument_array(element: Type) -> Type {
    Type::Named {
        module: Some("std.js.Array".into()),
        name: "Array".into(),
        args: vec![element],
    }
}

fn unknown() -> Type {
    Type::Named {
        module: Some("std.js.Unknown".into()),
        name: "Unknown".into(),
        args: vec![],
    }
}

fn map_constructor_instances(value: &Type, wrap: &impl Fn(Type) -> Type) -> Option<Type> {
    match value {
        Type::Union(arms) => Some(normalize_union(
            arms.iter()
                .map(|arm| map_constructor_instances(arm, wrap))
                .collect::<Option<Vec<_>>>()?,
        )),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if is_variadic_constructor(module, name) => {
            let instance = match (name.as_str(), args.as_slice()) {
                ("VariadicConstructorOf", [_, instance]) => instance.clone(),
                ("VariadicConstructor", [_]) => unknown(),
                _ => return None,
            };
            Some(wrap(instance))
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } if bindings::is_constructor(&public_type_path(module, name)) => {
            let path = public_type_path(module, name);
            if let Some(signature) = bindings::constructor_signature(&path) {
                return Some(wrap(binding_type(
                    &signature.instance,
                    &signature.parameters,
                    args,
                )?));
            }
            if !args.is_empty() {
                return None;
            }
            let signature = bindings::fixed_constructor_signature(&path)?;
            Some(wrap(binding_type(&signature.return_type, &[], &[])?))
        }
        _ if known_non_constructor(value) => Some(Type::Never),
        _ => None,
    }
}

fn is_variadic_function(module: &str, name: &str) -> bool {
    module == "std.js.Callable" && matches!(name, "VariadicCallable" | "VariadicFunction")
}

fn is_variadic_constructor(module: &str, name: &str) -> bool {
    module == "std.js.Callable" && matches!(name, "VariadicConstructor" | "VariadicConstructorOf")
}

fn known_non_constructor(value: &Type) -> bool {
    match value {
        Type::Var(_)
        | Type::Placeholder
        | Type::Apply { .. }
        | Type::Existential { .. }
        | Type::Dynamic
        | Type::Term
        | Type::Union(_) => false,
        Type::Named {
            module: Some(module),
            name,
            ..
        } => {
            let path = public_type_path(module, name);
            is_variadic_function(module, name)
                || (!bindings::is_constructor(&path)
                    && (bindings::typescript_record_shape(&path).is_some()
                        || bindings::is_callable(&path)))
        }
        Type::Named { module: None, .. } => false,
        _ => true,
    }
}

fn callable(name: &str, args: Vec<Type>) -> Type {
    Type::Named {
        module: Some("std.js.Callable".into()),
        name: name.into(),
        args,
    }
}

fn binding_type(text: &str, parameters: &[String], args: &[Type]) -> Option<Type> {
    if parameters.len() != args.len() {
        return None;
    }
    let mut next = args.len();
    let mut vars = parameters
        .iter()
        .cloned()
        .zip(0..next)
        .collect::<HashMap<_, _>>();
    let ty = parse_type_expr(text, &HashSet::new(), &mut vars, &mut next)?;
    (next == args.len())
        .then(|| super::substitute_type_vars(&ty, &(0..next).zip(args.iter().cloned()).collect()))
}
