//! Keeps constructor conditionals open until their signature arguments are known.

use super::super::ts_type_mapping::{TsConditionalType, TsConstructorUtility};
use super::*;
use crate::support::js_binding_registry::{
    TypeScriptConstructorSignature, CONSTRUCTOR_INSTANCE, FROM_CONSTRUCTOR,
    FUNCTION_OR_CONSTRUCTOR, MAP_CONSTRUCTOR_INSTANCE,
};

pub(super) fn constructor_signatures(
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> BTreeMap<String, TypeScriptConstructorSignature> {
    declarations
        .iter()
        .filter_map(|(path, declaration)| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            let signature = interface
                .members
                .iter()
                .rev()
                .find_map(|member| match member {
                    TsInterfaceMember::Method(method)
                        if method.call_kind == TsCallKind::Construct =>
                    {
                        Some(method)
                    }
                    _ => None,
                })?;
            if !signature.type_params.is_empty() {
                return None;
            }
            let instance = direct_type(&signature.return_type)?;
            let factory = match signature.params.as_slice() {
                [rest] if rest.rest => argument_domain(&rest.ty, declarations).map(|domain| {
                    format!(
                        "std.js.Callable.VariadicFunction[std.js.Callable.{domain}, {instance}]"
                    )
                }),
                parameters
                    if parameters
                        .iter()
                        .all(|parameter| !parameter.optional && !parameter.rest) =>
                {
                    parameters
                        .iter()
                        .map(|parameter| direct_type(&parameter.ty))
                        .collect::<Option<Vec<_>>>()
                        .map(|params| format!("({}) -> {instance}", params.join(", ")))
                }
                _ => None,
            };
            Some((
                path.clone(),
                TypeScriptConstructorSignature {
                    parameters: interface.type_params.clone(),
                    instance,
                    factory,
                },
            ))
        })
        .collect()
}

fn direct_type(ty: &TsTypeRef) -> Option<String> {
    let ty = map_ts_type_to_terlan(ty).terlan_type?;
    (!ty.contains("Option[")).then_some(ty)
}

pub(super) fn map(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(String, Vec<Option<String>>)> {
    lower_alias(alias, declarations, &mut BTreeSet::new())
}

pub(super) fn constructible_union(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(String, String)> {
    let ([parameter], (_, constraints)) = (alias.type_params.as_slice(), map(alias, declarations)?)
    else {
        return None;
    };
    let bound = constraints.into_iter().next().flatten()?;
    let mut value = TsTypeRef::Named(parameter.clone());
    let mut declaration = alias;
    let mut active = BTreeSet::new();
    while let TsTypeRef::Generic { name, args } = &declaration.ty {
        if args.as_slice() != [value.clone()] || !active.insert(name) {
            return None;
        }
        let TsDeclaration::TypeAlias(target) = declarations.get(name)? else {
            return None;
        };
        let [target_parameter] = target.type_params.as_slice() else {
            return None;
        };
        declaration = target;
        value = TsTypeRef::Named(target_parameter.clone());
    }
    let TsTypeRef::Union(arms) = &declaration.ty else {
        return None;
    };
    let mut has_value = false;
    let mut has_conditional = false;
    for arm in arms {
        match arm {
            arm if *arm == value => has_value = true,
            TsTypeRef::Conditional(conditional) if !has_conditional => {
                if conditional.else_type != TsTypeRef::Never
                    || lower_conditional(conditional, &value, declarations).is_none()
                {
                    return None;
                }
                let TsTypeRef::Generic { name, .. } = &conditional.then_type else {
                    return None;
                };
                if !open_instance_constructor(name, declarations) {
                    return None;
                }
                has_conditional = true;
            }
            other if variadic_calls::array_arm(other, declarations, &mut BTreeSet::new()) => {}
            _ => return None,
        }
    }
    (has_value && has_conditional).then(|| (parameter.clone(), bound))
}

fn open_instance_constructor(name: &str, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    let (parameters, instance, rest) = match declarations.get(name) {
        Some(TsDeclaration::TypeAlias(alias)) => {
            let TsTypeRef::Constructor(signature) = &alias.ty else {
                return false;
            };
            let [TsTupleElement { rest: true, ty, .. }] = signature.params.as_slice() else {
                return false;
            };
            if signature.is_abstract {
                return false;
            }
            (&alias.type_params, &signature.instance, ty)
        }
        Some(TsDeclaration::Interface(interface)) => {
            let [TsInterfaceMember::Method(signature)] = interface.members.as_slice() else {
                return false;
            };
            let [TsParameterDeclaration { rest: true, ty, .. }] = signature.params.as_slice()
            else {
                return false;
            };
            if signature.call_kind != TsCallKind::Construct || !signature.type_params.is_empty() {
                return false;
            }
            (&interface.type_params, &signature.return_type, ty)
        }
        _ => return false,
    };
    matches!(parameters.as_slice(), [parameter] if *instance == TsTypeRef::Named(parameter.clone()))
        && matches!(
            argument_domain(rest, declarations),
            Some("AnyArguments" | "UnknownArguments")
        )
}

fn lower_alias(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
    active: &mut BTreeSet<String>,
) -> Option<(String, Vec<Option<String>>)> {
    let ([param], [constraint]) = (
        alias.type_params.as_slice(),
        alias.type_constraints.as_slice(),
    ) else {
        return None;
    };
    if alias.imported || alias.type_defaults.iter().any(Option::is_some) {
        return None;
    }
    let value = TsTypeRef::Named(param.clone());
    let target = match &alias.ty {
        TsTypeRef::Conditional(conditional) => {
            lower_conditional(conditional, &value, declarations)?
        }
        TsTypeRef::Union(arms)
            if arms
                .iter()
                .any(|arm| matches!(arm, TsTypeRef::Conditional(_))) =>
        {
            arms.iter()
                .map(|arm| match arm {
                    TsTypeRef::Conditional(conditional) => {
                        lower_conditional(conditional, &value, declarations)
                    }
                    _ => map_ts_type_to_terlan(arm).terlan_type,
                })
                .collect::<Option<Vec<_>>>()?
                .join(" | ")
        }
        TsTypeRef::Generic { name, args }
            if args.as_slice() == [value] && active.insert(name.clone()) =>
        {
            let TsDeclaration::TypeAlias(target) = declarations.get(name)? else {
                return None;
            };
            lower_alias(target, declarations, active)?;
            map_ts_type_to_terlan(&alias.ty).terlan_type?
        }
        _ => return None,
    };
    let constraint = match constraint {
        None => None,
        Some(TsTypeRef::Union(arms)) => {
            let [first, second] = arms.as_slice() else {
                return None;
            };
            if !(unrestricted_callback(first, declarations)
                && unrestricted_constructor(second, declarations)
                || unrestricted_callback(second, declarations)
                    && unrestricted_constructor(first, declarations))
            {
                return None;
            }
            Some(FUNCTION_OR_CONSTRUCTOR.into())
        }
        _ => return None,
    };
    Some((target, vec![constraint]))
}

fn lower_conditional(
    conditional: &TsConditionalType,
    value: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<String> {
    let TsTypeRef::Named(parameter) = value else {
        return None;
    };
    if conditional.check != *value
        || conditional.distribute_over.as_ref() != Some(parameter)
        || !unrestricted_constructor(&conditional.constraint, declarations)
    {
        return None;
    }
    if conditional.else_type == *value {
        let TsTypeRef::RestCallback {
            rest,
            return_type,
            bivariant: false,
        } = &conditional.then_type
        else {
            return None;
        };
        if matches!(rest.as_ref(), TsTypeRef::ConstructorUtility(TsConstructorUtility::Parameters, source) if source.as_ref() == value)
            && matches!(return_type.as_ref(), TsTypeRef::ConstructorUtility(TsConstructorUtility::Instance, source) if source.as_ref() == value)
        {
            return Some(format!("{FROM_CONSTRUCTOR}[{parameter}]"));
        }
    }
    if conditional.else_type == TsTypeRef::Never {
        let TsTypeRef::Generic { name, args } = &conditional.then_type else {
            return None;
        };
        let [TsTypeRef::ConstructorUtility(TsConstructorUtility::Instance, source)] =
            args.as_slice()
        else {
            return None;
        };
        if source.as_ref() == value && name.contains('.') {
            return Some(format!(
                "{MAP_CONSTRUCTOR_INSTANCE}[{parameter}, {name}[{CONSTRUCTOR_INSTANCE}]]"
            ));
        }
    }
    None
}

fn unrestricted_callback(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    matches!(ty, TsTypeRef::CallableBound)
        || matches!(ty, TsTypeRef::RestCallback { rest, return_type, .. }
            if **return_type == TsTypeRef::Unknown && unrestricted_arguments(rest, declarations))
}

fn unrestricted_constructor(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    let TsTypeRef::Constructor(signature) = ty else {
        return false;
    };
    signature.is_abstract
        && signature.instance == TsTypeRef::Unknown
        && matches!(signature.params.as_slice(), [TsTupleElement { rest: true, ty, .. }]
            if unrestricted_arguments(ty, declarations))
}

fn unrestricted_arguments(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    matches!(
        argument_domain(ty, declarations),
        Some("AnyArguments" | "NeverArguments")
    )
}

fn argument_domain(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<&'static str> {
    let TsTypeRef::Array(element) = ty else {
        return None;
    };
    let mut element = element.as_ref();
    let mut active = BTreeSet::new();
    while let TsTypeRef::Named(name) = element {
        let Some(TsDeclaration::TypeAlias(alias)) = declarations.get(name) else {
            return None;
        };
        if !alias.type_params.is_empty() || !active.insert(name) {
            return None;
        }
        element = &alias.ty;
    }
    match element {
        TsTypeRef::Any => Some("AnyArguments"),
        TsTypeRef::Never => Some("NeverArguments"),
        TsTypeRef::Unknown => Some("UnknownArguments"),
        _ => None,
    }
}
