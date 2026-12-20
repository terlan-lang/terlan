use super::*;

/// Infer the callee first so its parameter types reach anonymous arguments.
pub(crate) fn infer_syntax_function_value_call(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let Some(callee) = expr.children.first() else {
        errors.push("function-value invocation is missing a callee".to_string());
        return Type::Dynamic;
    };

    let callee_type = apply_subst(
        &infer_syntax_expr(callee, locals, ctx, subst, errors),
        subst,
    );
    let expected = match &callee_type {
        Type::Function { params, .. } | Type::Callable { params, .. } => params.as_slice(),
        _ => &[],
    };
    let args = expr
        .children
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, arg)| {
            infer_syntax_expr_in_context(arg, expected.get(index), locals, ctx, subst, errors)
        })
        .collect::<Vec<_>>();
    match callee_type {
        Type::Function { params, ret } | Type::Callable { params, ret, .. } => {
            check_call(expr, &params, &ret, &args, ctx, subst, errors)
        }
        Type::Dynamic => Type::Dynamic,
        other => {
            errors.push(format!(
                "function-value invocation requires function value, found {}",
                pretty_type(&other)
            ));
            Type::Dynamic
        }
    }
}

/// Local names, fields and computed function values obey the same argument
/// relation as a declared function. In particular, widening is directional.
pub(super) fn check_call(
    expr: &SyntaxExprOutput,
    params: &[Type],
    ret: &Type,
    arguments: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let name = syntax_callee_name(expr).unwrap_or("function value");
    if let Err(message) = check_type_argument_arity(name, 0, &expr.type_args) {
        errors.push(message);
        return Type::Dynamic;
    }
    if call_has_named_args(&expr.arg_names) {
        let subject = match expr.children.first().map(|callee| &callee.kind) {
            Some(SyntaxExprKind::FieldAccess) => "function-valued fields",
            _ => "function values",
        };
        errors.push(format!("{subject} do not accept named arguments"));
        return Type::Dynamic;
    }
    if params.len() != arguments.len() {
        errors.push(format!(
            "function arity mismatch: expected {} args, found {}",
            params.len(),
            arguments.len()
        ));
        return Type::Dynamic;
    }
    for (expected, actual) in params.iter().zip(arguments) {
        if let Err(message) = function_inference::check_argument(expected, actual, ctx, subst) {
            errors.push(message);
        }
    }
    apply_subst(ret, subst)
}
