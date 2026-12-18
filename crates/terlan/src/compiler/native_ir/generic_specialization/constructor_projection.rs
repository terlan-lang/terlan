//! Resolves constructor-dependent host types in specialized CoreIR.

use super::templates::{binding_type, indexed_union};
use crate::support::js_binding_registry;
use crate::terlan_typeck::{CoreTupleTypeElem, CoreType};

pub(in crate::compiler::native_ir) fn constructor_factory(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [value] = arguments else {
        return None;
    };
    if let Some((signature, args)) = declared_constructor(value) {
        return constructor_binding_type(
            signature.factory.as_deref()?,
            &signature.parameters,
            args,
        );
    }
    match value {
        CoreType::Union(arms) => indexed_union(
            arms.iter()
                .map(|arm| constructor_factory(std::slice::from_ref(arm))),
        ),
        CoreType::Apply { constructor, args } if variadic_constructor(constructor) => {
            let name = if constructor.ends_with(".VariadicConstructorOf") {
                "std.js.Callable.VariadicFunction"
            } else {
                "std.js.Callable.VariadicCallable"
            };
            Some(CoreType::Apply {
                constructor: name.into(),
                args: args.clone(),
            })
        }
        CoreType::Named(name) if js_binding_registry::is_constructor(name) => {
            let signature = js_binding_registry::fixed_constructor_signature(name)?;
            Some(CoreType::Arrow {
                params: signature
                    .parameters
                    .iter()
                    .map(|param| binding_type(&param.ty))
                    .collect::<Option<Vec<_>>>()?,
                return_type: Box::new(binding_type(&signature.return_type)?),
            })
        }
        _ => non_constructor(value).then(|| value.clone()),
    }
}

pub(in crate::compiler::native_ir) fn map_constructor_instance(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [value, CoreType::Apply { constructor, args }] = arguments else {
        return None;
    };
    if !matches!(args.as_slice(), [CoreType::Named(slot)] if slot == js_binding_registry::CONSTRUCTOR_INSTANCE)
    {
        return None;
    }
    constructor_instance(value, &|instance| CoreType::Apply {
        constructor: constructor.clone(),
        args: vec![instance],
    })
}

pub(in crate::compiler::native_ir) fn constructor_result(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [value] = arguments else {
        return None;
    };
    constructor_instance(value, &|instance| instance)
}

pub(in crate::compiler::native_ir) fn constructor_arguments(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [value] = arguments else {
        return None;
    };
    let mut domains = Vec::new();
    let mut unrestricted = false;
    constructor_domains(value, &mut domains, &mut unrestricted)?;
    Some(
        domains
            .into_iter()
            .reduce(|left, right| CoreType::Apply {
                constructor: "std.js.Intersection.Intersection".into(),
                args: vec![left, right],
            })
            .unwrap_or_else(|| {
                if unrestricted {
                    argument_array(CoreType::Named("std.js.Unknown.Unknown".into()))
                } else {
                    CoreType::Never
                }
            }),
    )
}

fn constructor_domains(
    value: &CoreType,
    domains: &mut Vec<CoreType>,
    unrestricted: &mut bool,
) -> Option<()> {
    if let CoreType::Union(arms) = value {
        return arms
            .iter()
            .try_for_each(|arm| constructor_domains(arm, domains, unrestricted));
    }
    if non_constructor(value) {
        return Some(());
    }
    let domain = match constructor_factory(std::slice::from_ref(value))? {
        CoreType::Arrow { params, .. } if params.is_empty() => argument_array(CoreType::Never),
        CoreType::Arrow { params, .. } => {
            CoreType::Tuple(params.into_iter().map(CoreTupleTypeElem::Type).collect())
        }
        CoreType::Apply { constructor, args } if variadic_function(&constructor) => {
            match args.first()? {
                CoreType::Named(domain) => match domain.as_str() {
                    "std.js.Callable.NeverArguments" => argument_array(CoreType::Never),
                    "std.js.Callable.AnyArguments" | "std.js.Callable.UnknownArguments" => {
                        *unrestricted = true;
                        return Some(());
                    }
                    _ => return None,
                },
                _ => return None,
            }
        }
        _ => return None,
    };
    if !domains.contains(&domain) {
        domains.push(domain);
    }
    Some(())
}

fn argument_array(element: CoreType) -> CoreType {
    CoreType::Apply {
        constructor: "std.js.Array.Array".into(),
        args: vec![element],
    }
}

fn constructor_instance(
    value: &CoreType,
    wrap: &impl Fn(CoreType) -> CoreType,
) -> Option<CoreType> {
    if let Some((signature, args)) = declared_constructor(value) {
        return Some(wrap(constructor_binding_type(
            &signature.instance,
            &signature.parameters,
            args,
        )?));
    }
    match value {
        CoreType::Union(arms) => {
            let mut values = arms
                .iter()
                .map(|arm| constructor_instance(arm, wrap))
                .collect::<Option<Vec<_>>>()?;
            values.retain(|value| *value != CoreType::Never);
            Some(indexed_union(values.into_iter().map(Some)).unwrap_or(CoreType::Never))
        }
        CoreType::Apply { constructor, args } if variadic_constructor(constructor) => {
            let instance = match args.as_slice() {
                [_, instance] if constructor.ends_with(".VariadicConstructorOf") => {
                    instance.clone()
                }
                [_] if constructor.ends_with(".VariadicConstructor") => {
                    CoreType::Named("std.js.Unknown.Unknown".into())
                }
                _ => return None,
            };
            Some(wrap(instance))
        }
        CoreType::Named(name) if js_binding_registry::is_constructor(name) => {
            let signature = js_binding_registry::fixed_constructor_signature(name)?;
            Some(wrap(binding_type(&signature.return_type)?))
        }
        _ if non_constructor(value) => Some(CoreType::Never),
        _ => None,
    }
}

fn declared_constructor(
    value: &CoreType,
) -> Option<(
    &'static js_binding_registry::TypeScriptConstructorSignature,
    &[CoreType],
)> {
    let (name, args) = match value {
        CoreType::Named(name) => (name, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    Some((js_binding_registry::constructor_signature(name)?, args))
}

fn constructor_binding_type(
    text: &str,
    parameters: &[String],
    args: &[CoreType],
) -> Option<CoreType> {
    (parameters.len() == args.len()).then_some(())?;
    let substitutions = parameters
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect();
    Some(super::substitute(
        &binding_type(text)?,
        parameters,
        &substitutions,
    ))
}

fn variadic_constructor(name: &str) -> bool {
    matches!(
        name,
        "std.js.Callable.VariadicConstructor" | "std.js.Callable.VariadicConstructorOf"
    )
}

fn variadic_function(name: &str) -> bool {
    matches!(
        name,
        "std.js.Callable.VariadicCallable" | "std.js.Callable.VariadicFunction"
    )
}

fn non_constructor(value: &CoreType) -> bool {
    match value {
        CoreType::Apply { constructor, .. } => {
            variadic_function(constructor)
                || (!js_binding_registry::is_constructor(constructor)
                    && js_binding_registry::is_callable(constructor))
        }
        CoreType::Named(name) => {
            !js_binding_registry::is_constructor(name)
                && (js_binding_registry::typescript_record_shape(name).is_some()
                    || js_binding_registry::is_callable(name))
        }
        CoreType::Deferred | CoreType::Dynamic | CoreType::Term | CoreType::Union(_) => false,
        _ => true,
    }
}
