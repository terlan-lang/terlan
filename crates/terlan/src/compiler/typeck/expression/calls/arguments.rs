//! Preserve the source call alongside inferred types until dispatch chooses
//! the parameter order, defaults and diagnostic spans.
use super::*;

/// Inferred and source-declared argument metadata for one call site.
#[derive(Clone, Copy)]
pub(super) struct SyntaxCallArguments<'a> {
    pub(super) call: &'a SyntaxExprOutput,
    pub(super) types: &'a [Type],
    pub(super) type_args: &'a [SyntaxTypeOutput],
    pub(super) names: &'a [Option<String>],
    pub(super) expressions: &'a [SyntaxExprOutput],
    pub(super) locals: &'a HashMap<String, Type>,
}

impl<'a> SyntaxCallArguments<'a> {
    pub(super) fn new(
        call: &'a SyntaxExprOutput,
        types: &'a [Type],
        locals: &'a HashMap<String, Type>,
    ) -> Self {
        Self {
            call,
            types,
            type_args: &call.type_args,
            names: &call.arg_names,
            expressions: &call.children[1..],
            locals,
        }
    }

    /// Inference sees declaration order, including defaults. Diagnostics
    /// need the expression that supplied that slot in source order.
    pub(super) fn argument(self, slot: usize, name: Option<&str>) -> Option<&'a SyntaxExprOutput> {
        self.expressions.iter().enumerate().find_map(|(i, expr)| {
            let matches = match self.names.get(i).and_then(Option::as_deref) {
                Some(supplied) => Some(supplied) == name,
                None => i == slot,
            };
            matches.then_some(expr)
        })
    }

    pub(super) fn argument_error(self, slot: usize, name: Option<&str>, message: String) -> String {
        let span = self.argument(slot, name).unwrap_or(self.call).span;
        spanned_expression_error(span.into(), message)
    }
}

/// Supply checked default types in the caller's inference scope.
/// Uninstantiated declaration variables can alias the enclosing function or
/// another call. Constructors already instantiate their parameters up front.
pub(super) fn complete_function_arguments(
    args: &[Type],
    names: &[Option<String>],
    parameters: &[&str],
    scheme: &FunctionScheme,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Vec<Type> {
    let fresh;
    let types = if args.len() < scheme.params.len()
        && scheme.params.iter().any(|ty| max_type_var(ty).is_some())
    {
        fresh = ctx.instantiate_function(scheme, next_function_type_var(args, subst));
        &fresh.params
    } else {
        &scheme.params
    };
    complete_defaulted_call_arg_types(args, names, parameters, types)
}
