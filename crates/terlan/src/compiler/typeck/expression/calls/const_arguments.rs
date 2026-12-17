//! Preserve checked literals across binding calls.

use super::*;

pub(super) fn string_literal_type(
    ty: &Type,
    literal: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    if crate::terlan_typeck::type_system::js_string_literal(ty) == Some(literal) {
        return Some(ty.clone());
    }
    match ty {
        Type::Union(members) => members
            .iter()
            .find_map(|member| string_literal_type(member, literal, ctx)),
        Type::Named { module, name, args } if args.is_empty() => {
            let module = crate::terlan_hir::public_type_path(
                module.as_deref().unwrap_or(ctx.current_module),
                name,
            );
            crate::support::js_binding_registry::contains_string_literal(&module, literal)
                .then(|| ty.clone())
        }
        _ => None,
    }
}

pub(super) fn const_method_parameter(
    scheme: &FunctionScheme,
    parameter: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<&'static [serde_json::Value]> {
    scheme.bounds.iter().find_map(|bound| {
        use crate::support::js_binding_registry as bindings;
        if is_typescript_method_bound(&bound.trait_name, ctx) {
            return matches!(&bound.trait_args[..], [Type::LiteralAtom(operation), _, input, _]
                if input == parameter && bindings::typescript_method_has_const_input(operation))
            .then_some(&[][..]);
        }
        let [input, Type::Named {
            module: Some(module),
            name,
            args,
        }] = bound.trait_args.as_slice()
        else {
            return None;
        };
        if bound.trait_name != STRUCTURAL_IMPLICATION_BOUND
            || input != parameter
            || crate::terlan_hir::public_type_path(module, name) != bindings::TYPESCRIPT_ARGUMENT
        {
            return None;
        }
        let [Type::LiteralAtom(operation), _, _] = args.as_slice() else {
            return None;
        };
        bindings::typescript_argument_widened_fields(operation)
    })
}

pub(super) fn const_method_argument_type(
    expr: &SyntaxExprOutput,
    ty: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    widened_fields: &[serde_json::Value],
) -> Type {
    let mut ty = ty.clone();
    let mut trial = None;
    let mut infer_element = |item: &SyntaxExprOutput| {
        let trial = trial.get_or_insert_with(|| subst.clone());
        call_observations::capture(|| infer_syntax_expr(item, locals, ctx, trial, &mut Vec::new()))
            .0
    };
    if let (Some(callback), Type::Named { args, .. }) =
        (const_tuple_pack_callback(expr, &ty, locals, ctx), &mut ty)
    {
        if let [callback_type] = args.as_mut_slice() {
            preserve_const_literals(callback, callback_type, widened_fields, &mut infer_element);
        }
    } else {
        preserve_const_literals(expr, &mut ty, widened_fields, &mut infer_element);
    }
    ty
}

fn const_tuple_pack_callback<'a>(
    expr: &'a SyntaxExprOutput,
    ty: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
) -> Option<&'a SyntaxExprOutput> {
    if expr.kind != SyntaxExprKind::Call
        || !expr.type_args.is_empty()
        || expr.arg_names.iter().any(Option::is_some)
    {
        return None;
    }
    let arity = expr.children.len().checked_sub(1)?;
    let function = syntax_callee_name(expr)?;
    if expr.remote.is_none()
        && (locals.contains_key(function)
            || ctx.local_fns.contains_key(&(function.to_owned(), arity)))
    {
        return None;
    }
    let (module, operation) = host_call_target(expr, function, ctx)?;
    let Type::Named {
        module: Some(owner),
        name,
        args,
    } = qualify_imported_named_heads(ty, ctx)
    else {
        return None;
    };
    if !matches!(
        args.as_slice(),
        [Type::Function { .. } | Type::Callable { .. }]
    ) {
        return None;
    }
    let result = crate::terlan_hir::public_type_path(&owner, &name);
    let callback = expr.children.last()?;
    (callback.kind == SyntaxExprKind::Fun
        && crate::support::js_binding_registry::tuple_pack_preserves_final_type(
            module, operation, arity, &result,
        ))
    .then_some(callback)
}

fn preserve_const_literals(
    expr: &SyntaxExprOutput,
    ty: &mut Type,
    widened_fields: &[serde_json::Value],
    infer_element: &mut impl FnMut(&SyntaxExprOutput) -> Type,
) {
    match (&expr.kind, ty) {
        (SyntaxExprKind::Binary, ty @ Type::Binary) => {
            if let Some(literal) = expr
                .text
                .as_deref()
                .and_then(|text| serde_json::from_str::<String>(text).ok())
            {
                *ty = Type::Named {
                    module: Some("std.js.String".into()),
                    name: "Literal".into(),
                    args: vec![Type::LiteralAtom(literal)],
                };
            }
        }
        (SyntaxExprKind::Map, Type::Map(fields)) => {
            for (source, field) in expr.fields.iter().zip(fields) {
                if widened_fields.iter().any(|key| {
                    key.as_str().is_some_and(|key| {
                        crate::support::js_binding_registry::record_key_matches(&field.key, key)
                    })
                }) {
                    continue;
                }
                preserve_const_literals(&source.value, &mut field.value, &[], infer_element);
            }
        }
        (SyntaxExprKind::Fun, Type::Function { ret, .. } | Type::Callable { ret, .. }) => {
            if let [clause] = expr.clauses.as_slice() {
                if clause.guard.is_none() {
                    preserve_const_literals(&clause.body, ret, widened_fields, infer_element);
                }
            }
        }
        (SyntaxExprKind::Tuple, Type::Tuple(items)) => {
            for (source, ty) in expr.children.iter().zip(items) {
                preserve_const_literals(source, ty, &[], infer_element);
            }
        }
        (SyntaxExprKind::List, ty @ Type::List(_))
        | (SyntaxExprKind::Array, ty @ Type::Array { .. }) => {
            *ty = Type::Tuple(
                expr.children
                    .iter()
                    .map(|item| {
                        let mut ty = infer_element(item);
                        preserve_const_literals(item, &mut ty, &[], infer_element);
                        ty
                    })
                    .collect(),
            );
        }
        _ => {}
    }
}
