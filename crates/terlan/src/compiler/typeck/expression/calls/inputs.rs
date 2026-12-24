//! Calls and record initializers differ in how they find contracts, but
//! share the same inference order and evidence for dependent callbacks.
use super::*;

pub(in super::super) struct Inputs<F> {
    at: F,
    deferred: Vec<bool>,
}

impl<'a, F: Fn(usize) -> &'a SyntaxExprOutput> Inputs<F> {
    pub(in super::super) fn new(
        len: usize,
        at: F,
        locals: &HashMap<String, Type>,
        ctx: &ExprInferContext<'_>,
    ) -> Self {
        let deferred = (0..len)
            .map(|i| callback_arguments::defer_argument(at(i), locals, ctx))
            .collect();
        Self { at, deferred }
    }

    pub(in super::super) fn needs_context(&self) -> bool {
        self.deferred.contains(&true)
    }

    /// Check independent inputs once, retaining source order for dispatch.
    pub(in super::super) fn infer(
        &self,
        expected_arg_types: Option<&[Option<Type>]>,
        locals: &HashMap<String, Type>,
        ctx: &ExprInferContext<'_>,
        subst: &mut HashMap<TypeVarId, Type>,
        errors: &mut Vec<String>,
    ) -> Option<Vec<Type>> {
        let mut failed = false;
        let inputs = self
            .deferred
            .iter()
            .enumerate()
            .map(|(index, deferred)| {
                if *deferred {
                    // This slot awaits a callback. Only checked arguments can
                    // bind a generic parameter, including a declared Dynamic.
                    return Type::Placeholder;
                }
                let arg = (self.at)(index);
                let before = errors.len();
                let expected = expected_arg_types
                    .and_then(|all| all.get(index))
                    .and_then(Option::as_ref);
                let actual =
                    infer_syntax_expr_in_context(arg, expected, locals, ctx, subst, errors);
                // Visit independent siblings, but never dispatch on diagnostic recovery.
                failed |= errors.len() > before && matches!(actual, Type::Dynamic);
                actual
            })
            .collect();
        (!failed).then_some(inputs)
    }

    /// Propagate each producer's output to its consumers without rechecking it.
    pub(in super::super) fn finish(
        self,
        arg_types: &mut [Type],
        parameters: Option<&[Type]>,
        locals: &HashMap<String, Type>,
        ctx: &ExprInferContext<'_>,
        subst: &mut HashMap<TypeVarId, Type>,
        errors: &mut Vec<String>,
    ) -> Option<()> {
        // Sibling callbacks share one instantiation. The final call check
        // still owns acceptance and diagnostics, including overload choice.
        let mut evidence = HashMap::new();
        // Keep open inputs separate from the substitutions used to resolve
        // a function reference. An anonymous function must be safe for
        // every value admitted by its declared input domain.
        let open_inputs = parameters
            .into_iter()
            .flatten()
            .zip(arg_types.iter())
            .filter_map(|(param, actual)| match (param, actual) {
                (Type::Var(id), Type::Dynamic) if !ctx.current_type_parameters.contains_key(id) => {
                    Some((*id, Type::Dynamic))
                }
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        for index in callback_arguments::dependency_order(&self.deferred, parameters) {
            let arg = (self.at)(index);
            let expected = parameters.and_then(|all| all.get(index)).map(|ty| {
                let ty = apply_subst(ty, &evidence);
                if !open_inputs.is_empty() && callback_arguments::needs_context(arg) {
                    apply_subst(&ty, &open_inputs)
                } else {
                    ty
                }
            });
            let before = errors.len();
            let actual =
                infer_syntax_expr_in_context(arg, expected.as_ref(), locals, ctx, subst, errors);
            if errors.len() > before && matches!(actual, Type::Dynamic) {
                return None;
            }
            if let Some(contract) =
                expected.filter(|ty| errors.len() == before && max_type_var(ty).is_some())
            {
                // check_argument commits substitutions only on success.
                let _ = function_inference::check_argument(&contract, &actual, ctx, &mut evidence);
            }
            arg_types[index] = actual;
        }
        Some(())
    }
}
