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
    // A generic supplied parameter does not make a concrete default
    // generic. Only omitted slots can introduce declaration variables.
    // Share one fresh substitution across all such slots in this call.
    let fresh = std::cell::OnceCell::new();
    complete_call_with_defaults(args, names, parameters, scheme.params.len(), |index| {
        let parameter = &scheme.params[index];
        if max_type_var(parameter).is_none() {
            return parameter.clone();
        }
        let instantiated = fresh
            .get_or_init(|| ctx.instantiate_function(scheme, next_function_type_var(args, subst)));
        instantiated.params[index].clone()
    })
}
