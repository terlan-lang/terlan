//! Checks TypeScript method applications proved during binding generation.

use super::*;
use crate::support::js_binding_registry;

fn normalize(ty: &Type, ctx: &ExprInferContext<'_>, subst: &HashMap<TypeVarId, Type>) -> Type {
    let ty = qualify_imported_named_heads(&apply_subst(ty, subst), ctx);
    let ty = expand_type_aliases(&ty, ctx.aliases);
    normalize_host_names(ty, ctx.current_module)
}

fn normalize_host_names(ty: Type, current_module: &str) -> Type {
    let Type::Named {
        mut module,
        name,
        args,
    } = ty
    else {
        return ty;
    };
    if let Ok(registry) = js_binding_registry::registry() {
        let shorthand = module.as_ref().map(|prefix| format!("{prefix}.{name}"));
        if let Some(path) = shorthand.filter(|path| registry.modules.contains_key(path)) {
            module = Some(path);
        } else if module.is_none()
            && current_module.rsplit('.').next() == Some(name.as_str())
            && registry.modules.contains_key(current_module)
        {
            module = Some(current_module.into());
        }
    }
    Type::Named {
        module,
        name,
        args: args
            .into_iter()
            .map(|arg| normalize_host_names(arg, current_module))
            .collect(),
    }
}

fn manifest_type(text: &str, ctx: &ExprInferContext<'_>) -> Option<Type> {
    let mut vars = HashMap::new();
    let ty = parse_type_expr(text, &HashSet::new(), &mut vars, &mut 0)?;
    vars.is_empty()
        .then(|| normalize(&ty, ctx, &HashMap::new()))
}

fn results(
    operation: &str,
    receiver: &Type,
    input: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Vec<Type> {
    let mut results = Vec::new();
    for bound in ctx.current_bounds {
        if !is_typescript_method_bound(&bound.trait_name, ctx) {
            continue;
        }
        let [Type::LiteralAtom(name), bound_receiver, bound_input, output] =
            bound.trait_args.as_slice()
        else {
            continue;
        };
        if name == operation
            && normalize(bound_receiver, ctx, subst) == *receiver
            && normalize(bound_input, ctx, subst) == *input
        {
            results.push(normalize(output, ctx, subst));
        }
    }
    for application in js_binding_registry::method_applications(operation) {
        if manifest_type(&application.receiver, ctx).as_ref() == Some(receiver)
            && manifest_type(&application.input, ctx).as_ref() == Some(input)
        {
            if let Some(output) = manifest_type(&application.output, ctx) {
                results.push(output);
            }
        }
    }
    if results.is_empty() {
        if let Some(result) =
            crate::commands::bind::type_projection::evaluate_method(operation, receiver, input)
                .as_ref()
                .and_then(crate::terlan_typeck::type_system::record_property_at::declared_type)
        {
            results.push(normalize(&result, ctx, subst));
        }
    }
    results
}

fn unique_result(
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    let [Type::LiteralAtom(operation), receiver, input, _] = args else {
        return None;
    };
    if matches!(receiver, Type::Dynamic) || matches!(input, Type::Dynamic) {
        return None;
    }
    let mut results = results(operation, receiver, input, ctx, subst).into_iter();
    let first = results.next()?;
    results.all(|result| result == first).then_some(first)
}

pub(super) fn refine(
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    call_floor: TypeVarId,
) {
    for bound in &scheme.bounds {
        if !is_typescript_method_bound(&bound.trait_name, ctx) {
            continue;
        }
        let args = bound
            .trait_args
            .iter()
            .map(|ty| normalize(ty, ctx, subst))
            .collect::<Vec<_>>();
        let [_, _, _, Type::Var(output)] = args.as_slice() else {
            continue;
        };
        if *output >= call_floor {
            if let Some(result) = unique_result(&args, ctx, subst) {
                if result != Type::Var(*output) {
                    // Use the usual occurs check for forwarded bounds.
                    let _ = unify(&Type::Var(*output), &result, subst);
                }
            }
        }
    }
}

pub(super) fn check_bound(
    bound: &FunctionBound,
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let args = bound
        .trait_args
        .iter()
        .map(|ty| normalize(ty, ctx, subst))
        .collect::<Vec<_>>();
    if unique_result(&args, ctx, subst).as_ref() == args.get(3) && args.len() == 4 {
        return Ok(());
    }
    Err(format!(
        "at `{context}` call site: no checked TypeScript method application for {}",
        args.iter().map(pretty_type).collect::<Vec<_>>().join(", ")
    ))
}

pub(super) fn check_arguments(
    bound: &FunctionBound,
    params: &[Type],
    args: &[Type],
    context: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [_, receiver, input, _] = bound.trait_args.as_slice() else {
        return check_bound(bound, context, ctx, subst);
    };
    for subject in [receiver, input] {
        for (param, actual) in params
            .iter()
            .zip(args)
            .filter(|(param, _)| *param == subject)
        {
            if normalize(param, ctx, subst) != normalize(actual, ctx, subst) {
                return Err(format!(
                    "at `{context}` call site: expected checked TypeScript receiver and input"
                ));
            }
        }
    }
    Ok(())
}
