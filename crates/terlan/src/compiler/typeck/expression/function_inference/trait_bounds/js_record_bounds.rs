//! Checks the argument slots that supply evidence for JavaScript record bounds.

use super::*;

pub(super) fn has_object_identity(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    let qualified = qualify_imported_named_heads(ty, ctx);
    let Type::Named { module, name, .. } = &qualified else {
        return false;
    };
    let module = module.as_deref().unwrap_or(ctx.current_module);
    let path = crate::terlan_hir::public_type_path(module, name);
    crate::support::js_binding_registry::is_declared_object_type(&path)
        || crate::support::js_binding_registry::is_property_key_record(&path)
        || has_string_dictionary_identity(&qualified, ctx)
}

pub(super) fn has_property_key_record_identity(
    module: Option<&str>,
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> bool {
    let path = crate::terlan_hir::public_type_path(module.unwrap_or(ctx.current_module), name);
    crate::support::js_binding_registry::is_property_key_record(&path)
}

pub(super) fn has_string_dictionary_identity(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    let Type::Named { module, name, args } = ty else {
        return false;
    };
    if !args.is_empty() {
        return false;
    }
    let module = module.as_deref().unwrap_or(ctx.current_module);
    let path = crate::terlan_hir::public_type_path(module, name);
    crate::support::js_binding_registry::typescript_dictionary_shape(&path)
        .is_some_and(|shape| shape.dictionary_element().is_some())
}

pub(super) fn has_string_identity(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    match ty {
        Type::Binary => true,
        Type::Union(arms) => {
            !arms.is_empty() && arms.iter().all(|arm| has_string_identity(arm, ctx))
        }
        Type::Named { .. } => {
            let qualified = qualify_imported_named_heads(ty, ctx);
            if crate::terlan_typeck::type_system::js_string_literal(&qualified).is_some() {
                return true;
            }
            let Type::Named { module, name, args } = qualified else {
                return false;
            };
            if module.as_deref() == Some("std.js.StringKeys")
                && name == "StringKeys"
                && args.len() == 1
            {
                return true;
            }
            if !args.is_empty() {
                return false;
            }
            let module = module.as_deref().unwrap_or(ctx.current_module);
            let binding_module = if module.rsplit('.').next() == Some(name.as_str()) {
                module.to_owned()
            } else {
                format!("{module}.{name}")
            };
            crate::support::js_binding_registry::has_string_identity(&binding_module)
        }
        _ => false,
    }
}

pub(super) fn check_arguments(
    bound: &FunctionBound,
    shape: JsShapeBound,
    parameters: &[Type],
    arguments: &[Type],
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [Type::Var(subject)] = bound.trait_args.as_slice() else {
        return Ok(());
    };
    for (parameter, argument) in parameters.iter().zip(arguments) {
        let parameter = expand_type_aliases(parameter, ctx.aliases);
        let argument = qualify_imported_named_heads(&apply_subst(argument, subst), ctx);
        let argument = expand_type_aliases(&argument, ctx.aliases);
        if has_unchecked_slot(&parameter, &argument, *subject) {
            return Err(format!(
                "at `{context}` call site: Dynamic cannot provide evidence of {}",
                shape.description()
            ));
        }
    }
    Ok(())
}

// A factory result can supply the record bound. Fields of a known record
// and generic arguments unrelated to that bound may still be Dynamic.
pub(super) fn has_unchecked_slot(parameter: &Type, argument: &Type, subject: TypeVarId) -> bool {
    match (parameter, argument) {
        (_, Type::Dynamic) => occurs(subject, parameter, &HashMap::new()),
        (_, Type::Union(arms)) => arms
            .iter()
            .any(|argument| has_unchecked_slot(parameter, argument, subject)),
        (Type::Union(arms), _) => arms
            .iter()
            .any(|parameter| has_unchecked_slot(parameter, argument, subject)),
        (
            Type::Named {
                module: left_module,
                name: left_name,
                args: left,
            },
            Type::Named {
                module: right_module,
                name: right_name,
                args: right,
            },
        ) if left_module == right_module && left_name == right_name => left
            .iter()
            .zip(right)
            .any(|(parameter, argument)| has_unchecked_slot(parameter, argument, subject)),
        (
            Type::Function { ret: left, .. } | Type::Callable { ret: left, .. },
            Type::Function { ret: right, .. } | Type::Callable { ret: right, .. },
        ) => has_unchecked_slot(left, right, subject),
        (
            Type::Named {
                module: Some(module),
                name,
                args,
            },
            Type::Function { ret, .. } | Type::Callable { ret, .. },
        ) if module == "std.js.Callable" && name == "VariadicFunction" => {
            matches!(args.as_slice(), [_, result] if has_unchecked_slot(result, ret, subject))
        }
        (Type::List(left), Type::List(right))
        | (Type::Array { elem: left, .. }, Type::Array { elem: right, .. }) => {
            has_unchecked_slot(left, right, subject)
        }
        (Type::Tuple(left), Type::Tuple(right)) => left
            .iter()
            .zip(right)
            .any(|(parameter, argument)| has_unchecked_slot(parameter, argument, subject)),
        (Type::Map(left), Type::Map(right)) => left.iter().any(|parameter| {
            right
                .iter()
                .find(|argument| argument.key == parameter.key)
                .is_some_and(|argument| {
                    has_unchecked_slot(&parameter.value, &argument.value, subject)
                })
        }),
        _ => false,
    }
}
