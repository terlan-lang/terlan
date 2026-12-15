use super::*;
use crate::terlan_syntax::SyntaxExprFieldOutput;

/// Infers a direct call to a declared template as a generated template function.
///
/// Inputs:
/// - `function_name`: direct call callee name.
/// - `expr`: syntax-output call expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(Type)` when `function_name` resolves to a declared template.
/// - `None` when the call is not a template call.
///
/// Transformation:
/// - Rewrites `Page("Home")` and `Page(title = "Home")` into a synthetic
///   template-instantiation expression, preserving default-property behavior
///   and existing template prop diagnostics.
pub(super) fn infer_syntax_template_call(
    function_name: &str,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let template = ctx.templates.get(function_name)?;
    let mut template_expr = expr.clone();
    if !materialize_template_call(
        function_name,
        &template.prop_order,
        &mut template_expr,
        errors,
    ) {
        return Some(Type::Dynamic);
    }

    Some(infer_syntax_template_instantiation(
        &template_expr,
        locals,
        ctx,
        subst,
        errors,
    ))
}

/// Normalize positional and named arguments before checking or lowering.
/// Move each argument exactly once and leave omitted defaults to the template.
pub(in crate::compiler::typeck) fn materialize_template_call(
    name: &str,
    props: &[String],
    expr: &mut SyntaxExprOutput,
    errors: &mut Vec<String>,
) -> bool {
    let count = expr.children.len().saturating_sub(1);
    if count > props.len() {
        errors.push(format!(
            "template `{}` expected at most {} arguments, found {}",
            name,
            props.len(),
            count
        ));
        return false;
    }
    let mut positional = props.iter();
    let args = std::mem::take(&mut expr.children);
    expr.fields = args
        .into_iter()
        .skip(1)
        .enumerate()
        .map(|(i, value)| {
            let key = expr
                .arg_names
                .get_mut(i)
                .and_then(Option::take)
                .unwrap_or_else(|| positional.next().expect("checked template arity").clone());
            SyntaxExprFieldOutput {
                key,
                required: true,
                value: Box::new(value),
            }
        })
        .collect();
    expr.kind = SyntaxExprKind::TemplateInstantiate;
    expr.text = Some(name.to_owned());
    expr.remote = None;
    expr.arg_names.clear();
    expr.arity = count;
    true
}
