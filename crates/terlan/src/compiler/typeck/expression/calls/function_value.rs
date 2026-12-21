use super::*;

pub(super) const DYNAMIC_CALL: &str =
    "cannot call a value of type Dynamic without a function signature";

/// A failed lookup may already have diagnosed the callee. Otherwise every
/// computed value and field needs a checked signature before invocation.
pub(super) fn signature<'a>(
    expr: &SyntaxExprOutput,
    ty: &'a Type,
    prior_errors: usize,
    errors: &mut Vec<String>,
) -> Option<(&'a [Type], &'a Type)> {
    let message = match ty {
        Type::Function { params, ret } | Type::Callable { params, ret, .. } => {
            return Some((params, ret));
        }
        _ if errors.len() != prior_errors => return None,
        Type::Dynamic => DYNAMIC_CALL.to_string(),
        _ => match expr.children.first() {
            Some(field) if field.kind == SyntaxExprKind::FieldAccess => format!(
                "field `{}` is not callable; found {}",
                field.text.as_deref().unwrap_or_default(),
                pretty_type(ty)
            ),
            _ => format!(
                "function-value invocation requires function value, found {}",
                pretty_type(ty)
            ),
        },
    };
    errors.push(spanned_expression_error(expr.span.into(), message));
    None
}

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

    let before = errors.len();
    let callee_type = apply_subst(
        &infer_syntax_expr(callee, locals, ctx, subst, errors),
        subst,
    );
    let signature = signature(expr, &callee_type, before, errors);
    let expected = signature.map_or(&[][..], |(params, _)| params);
    let args = expr
        .children
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, arg)| {
            infer_syntax_expr_in_context(arg, expected.get(index), locals, ctx, subst, errors)
        })
        .collect::<Vec<_>>();
    let Some((params, ret)) = signature else {
        return Type::Dynamic;
    };
    check_call(expr, params, ret, &args, ctx, subst, errors)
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
