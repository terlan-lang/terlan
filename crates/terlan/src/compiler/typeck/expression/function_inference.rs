use super::*;

mod alias_bounds;
mod explicit_type_args;
mod foreign_method_bounds;
mod trait_bounds;

pub(super) use alias_bounds::check_type_alias_implication_bounds;
pub(crate) use explicit_type_args::bind_explicit_call_type_args;
pub(super) use explicit_type_args::{parse_explicit_call_type_arg, parse_explicit_type};
pub(crate) use trait_bounds::{
    alias_name_for_type, canonicalize_trait_lookup_types, check_function_bounds,
    check_function_call_bounds, collect_trait_bound_impl_type_args, is_key_argument,
    refine_call_local_trait_bounds, structural_implication_field_type, TraitLookupCache,
};
pub(super) use trait_bounds::{
    bound_method_parameters, check_owner_evidence, infer_bound_method, remap_type_var_id,
    trait_identity, unique_bound_method,
};

/// Infers a function call while checking generic trait bounds.
///
/// Inputs:
/// - `scheme`: function type scheme.
/// - `function_name`: optional diagnostic context.
/// - `args`: inferred argument types.
/// - `ctx` and `subst`: active inference context and substitutions.
///
/// Output:
/// - Instantiated return type or diagnostic string.
///
/// Transformation:
/// - Instantiates generic variables, unifies parameters with arguments,
///   validates generic bounds, and returns the substituted return type.
pub(crate) fn infer_function_with_bounds(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, String> {
    infer_function_with_explicit_type_args(scheme, function_name, args, &[], ctx, subst)
}

/// Infers a function call with optional explicit generic arguments.
///
/// Inputs:
/// - `scheme`: function type scheme.
/// - `function_name`: optional diagnostic context.
/// - `args`: inferred argument types.
/// - `type_args`: explicit source type arguments from `name[Type](...)`.
/// - `ctx` and `subst`: active inference context and substitutions.
///
/// Output:
/// - Instantiated return type or diagnostic string.
///
/// Transformation:
/// - Instantiates generic variables, binds explicit call type arguments to the
///   scheme's deterministic type-variable order, unifies parameters with
///   value arguments, validates bounds, and returns the substituted result.
pub(crate) fn infer_function_with_explicit_type_args(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, String> {
    infer_function_call(scheme, function_name, args, type_args, ctx, subst)
        .map_err(CallFailure::into_message)
}

/// Retain a declaration slot when a failure has a unique argument source.
pub(crate) enum CallFailure<P> {
    Call(String),
    Argument(P, String),
}

impl<P> CallFailure<P> {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::Argument(_, message) | Self::Call(message) => message,
        }
    }
}

pub(super) type RejectedCall = CallFailure<Box<Type>>;
pub(super) type RejectedArgument = CallFailure<(usize, Box<Type>)>;

/// Recover only for a single declaration. Replay independently checked inputs
/// in isolation, without substitutions from the failing argument or caller.
pub(super) fn infer_declared_call(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, RejectedArgument> {
    infer_function_call(scheme, function_name, args, type_args, ctx, subst).map_err(|failure| {
        match failure {
            CallFailure::Call(message) => CallFailure::Call(message),
            CallFailure::Argument(index, message) => {
                let result = if closed_result(&scheme.ret) {
                    scheme.ret.clone()
                } else {
                    recovery_result(scheme, &args[..index], type_args, ctx).unwrap_or(Type::Dynamic)
                };
                CallFailure::Argument((index, Box::new(result)), message)
            }
        }
    })
}

fn closed_result(ty: &Type) -> bool {
    let mut vars = Vec::new();
    collect_type_vars_in_order(ty, &mut vars);
    vars.is_empty()
}

fn recovery_result(
    scheme: &FunctionScheme,
    prefix: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let mut trial = HashMap::new();
    let first = call_type_var_floor(prefix, type_args, ctx, &trial);
    let fresh = instantiate_function_scheme_from(scheme, first);
    bind_explicit_call_type_args(&fresh, first, None, type_args, ctx, &mut trial).ok()?;
    for (index, (param, actual)) in fresh.params.iter().zip(prefix).enumerate() {
        if !defer_call_argument(&fresh, index, ctx) {
            check_argument(param, actual, ctx, &mut trial).ok()?;
        }
    }
    let result = apply_subst(&fresh.ret, &trial);
    closed_result(&result).then_some(result)
}

impl RejectedCall {
    pub(super) fn report(self, errors: &mut Vec<String>) -> Type {
        let (ty, message) = match self {
            Self::Call(message) => (Type::Dynamic, message),
            Self::Argument(result, message) => (*result, message),
        };
        errors.push(message);
        ty
    }
}

impl<P> From<String> for CallFailure<P> {
    fn from(message: String) -> Self {
        Self::Call(message)
    }
}

/// Check the type arguments written at the call site against the selected
/// declaration slots. A function value has no binders of its own.
pub(super) fn check_type_argument_arity(
    name: &str,
    expected: usize,
    supplied: &[SyntaxTypeOutput],
) -> Result<(), String> {
    if supplied.len() == expected {
        return Ok(());
    }
    Err(format!(
        "wrong type-argument arity for {name}: expected {expected} type args, found {}",
        supplied.len()
    ))
}

/// Contextual callbacks and the final method check must project the same
/// explicit arguments past the variables supplied by the receiver.
fn bind_receiver_arguments(
    scheme: &FunctionScheme,
    first: TypeVarId,
    function_name: Option<&str>,
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    if type_args.is_empty() {
        return Ok(());
    }
    explicit_type_args::bind_explicit_variables(
        scheme,
        function_name,
        type_args,
        ctx,
        subst,
        explicit_type_args::ordered_function_scheme_type_vars(scheme, first),
        true,
    )
}

/// Only method syntax can omit variables fixed by its receiver. Reuse
/// ordinary call inference when no explicit arguments need projection.
pub(super) fn infer_receiver_call(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, CallFailure<usize>> {
    if type_args.is_empty() {
        return infer_function_call(scheme, function_name, args, type_args, ctx, subst);
    }
    let first = call_type_var_floor(args, type_args, ctx, subst);
    let instantiated = ctx.instantiate_function(scheme, first);
    bind_receiver_arguments(&instantiated, first, function_name, type_args, ctx, subst)?;
    infer_instantiated_function_with_bounds_from(
        &instantiated,
        function_name,
        args,
        ctx,
        subst,
        Some(first),
    )
}

pub(super) fn infer_function_call(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, CallFailure<usize>> {
    let first_var = call_type_var_floor(args, type_args, ctx, subst);
    let instantiated = ctx.instantiate_function(scheme, first_var);
    bind_explicit_call_type_args(
        &instantiated,
        first_var,
        function_name,
        type_args,
        ctx,
        subst,
    )?;
    let infer = |trial: &mut HashMap<TypeVarId, Type>| {
        infer_instantiated_function_with_bounds_from(
            &instantiated,
            function_name,
            args,
            ctx,
            trial,
            Some(first_var),
        )
    };
    if !type_args.is_empty()
        || instantiated.bounds.is_empty()
        || !args.iter().any(is_union_alternative)
    {
        return infer(subst);
    }

    // Exact implementations win. Only reconsider a singleton after the
    // ordinary call fails, keeping each trial's substitutions isolated.
    let mut trial = subst.clone();
    match infer(&mut trial) {
        Ok(result) => {
            *subst = trial;
            Ok(result)
        }
        Err(original) => {
            let mut contextual = subst.clone();
            if infer_union_inputs(&instantiated, args, ctx, &mut contextual, first_var) {
                if let Ok(result) = infer(&mut contextual) {
                    *subst = contextual;
                    return Ok(result);
                }
            }
            Err(original)
        }
    }
}

fn is_union_alternative(ty: &Type) -> bool {
    matches!(ty, Type::LiteralAtom(_))
        || matches!(ty, Type::Tuple(items) if matches!(items.first(), Some(Type::LiteralAtom(_))))
}

fn infer_union_inputs(
    scheme: &FunctionScheme,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    floor: TypeVarId,
) -> bool {
    let mut inputs = Vec::new();
    let mut anchors = Vec::new();
    for (index, (parameter, actual)) in scheme.params.iter().zip(args).enumerate() {
        if defer_call_argument(scheme, index, ctx) {
            continue;
        }
        if matches!(parameter, Type::Var(_)) && is_union_alternative(actual) {
            inputs.push((parameter, actual));
        } else {
            if check_argument(parameter, actual, ctx, subst).is_err() {
                return false;
            }
            let arg = apply_subst(actual, subst);
            if max_type_var(&arg).is_none() && !matches!(arg, Type::Never | Type::Dynamic) {
                anchors.push(parameter);
            }
        }
    }
    // A concrete argument in the same bound must identify the contract.
    // The existing refinement pass declines conflicting implementations.
    let mut anchored = scheme.clone();
    anchored.bounds.retain(|bound| {
        inputs
            .iter()
            .any(|(param, _)| bound.trait_args.contains(param))
            && anchors.iter().any(|param| bound.trait_args.contains(param))
    });
    if anchored.bounds.is_empty() {
        return false;
    }
    trait_bounds::refine_with_inputs(&anchored, ctx, subst, floor, &inputs);
    inputs.iter().any(|(param, actual)| {
        let domain = expand_type_aliases(&apply_subst(param, subst), ctx.aliases);
        matches!(domain, Type::Union(_)) && is_subtype_with_aliases(actual, &domain, ctx.aliases)
    })
}

fn call_type_var_floor(
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> TypeVarId {
    let explicit_type_var_floor = type_args
        .iter()
        .filter_map(|type_arg| parse_explicit_call_type_arg(type_arg, ctx).ok())
        .filter_map(|ty| max_type_var(&ty))
        .max()
        .map(|id| id + 1)
        .unwrap_or(0);
    ctx.fresh_start(next_function_type_var(args, subst).max(explicit_type_var_floor))
}

/// Project parameter contracts for calls with a receiver in the first slot.
pub(super) fn contextual_argument_types(
    scheme: &FunctionScheme,
    args: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    contextual_parameters(scheme, args.iter().map(Some), type_args, true, ctx, subst)
}

/// Missing arguments are pending checks, never evidence for a substitution.
pub(super) fn contextual_parameters<'a>(
    scheme: &FunctionScheme,
    args: impl Iterator<Item = Option<&'a Type>> + Clone,
    type_args: &[SyntaxTypeOutput],
    receiver: bool,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    ctx.reserve_fresh_types(args.clone().flatten());
    let floor = call_type_var_floor(&[], type_args, ctx, subst);
    let scheme = ctx.instantiate_function(scheme, floor);
    let mut trial = subst.clone();
    if receiver {
        bind_receiver_arguments(&scheme, floor, None, type_args, ctx, &mut trial).ok()?;
    } else {
        bind_explicit_call_type_args(&scheme, floor, None, type_args, ctx, &mut trial).ok()?;
    }
    contextual_instantiated_parameters(&scheme, args, ctx, trial, floor)
}

/// A bound method already has its owner and independent arguments in the
/// caller's namespace. Use that same instantiation for callback parameters.
fn contextual_instantiated_parameters<'a>(
    scheme: &FunctionScheme,
    args: impl Iterator<Item = Option<&'a Type>>,
    ctx: &ExprInferContext<'_>,
    mut trial: HashMap<TypeVarId, Type>,
    floor: TypeVarId,
) -> Option<Vec<Type>> {
    for (index, (expected, actual)) in scheme.params.iter().zip(args).enumerate() {
        let Some(actual) = actual else { continue };
        // An open input cannot choose between overloaded function values.
        // Its domain is still available when checking a lambda body.
        if !matches!(actual, Type::Placeholder | Type::Dynamic)
            && !defer_call_argument(scheme, index, ctx)
        {
            check_argument(expected, actual, ctx, &mut trial).ok()?;
        }
    }
    trait_bounds::refine_record_field_types(scheme, ctx, &mut trial, floor);
    // Instantiation already reserved the callee variables. Keep them inside
    // partially solved parameter shapes so the callback can refine them.
    refine_call_local_trait_bounds(scheme, ctx, &mut trial, floor);
    Some(
        scheme
            .params
            .iter()
            .map(|ty| expand_type_aliases(&apply_subst(ty, &trial), ctx.aliases))
            .collect(),
    )
}

fn defer_call_argument(scheme: &FunctionScheme, index: usize, ctx: &ExprInferContext<'_>) -> bool {
    scheme.skip_inference.get(index).copied().unwrap_or(false)
        || trait_bounds::is_projected_argument(scheme, index, ctx, false)
}

pub(super) fn is_projected_call_argument(
    scheme: &FunctionScheme,
    index: usize,
    ctx: &ExprInferContext<'_>,
) -> bool {
    trait_bounds::is_projected_argument(scheme, index, ctx, true)
}

/// A callback consuming T can supply its complete tagged domain before
/// the first value argument fixes T to a single constructor. A callback
/// with an open, unrelated or narrower input is never evidence for widening.
fn callback_domain(
    parameter: &Type,
    argument: &Type,
    variable: &Type,
    value: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    fn inputs(ty: &Type) -> Option<&[Type]> {
        match ty {
            Type::Function { params, .. } | Type::Callable { params, .. } => Some(params),
            _ => None,
        }
    }
    let params = inputs(parameter)?;
    let args = inputs(argument)?;
    if params.len() != args.len() {
        return None;
    }
    let pos = params.iter().position(|ty| ty == variable)?;
    let domain = &args[pos];
    if max_type_var(domain).is_some() {
        return None;
    }
    let mut actual = value;
    let expanded = expand_type_aliases(domain, ctx.aliases);
    let mut expected = &expanded;
    while let (Some(a), Some(b)) = (
        portable_list_element(actual),
        portable_list_element(expected),
    ) {
        actual = a;
        expected = b;
    }
    (is_union_alternative(actual)
        && matches!(expected, Type::Union(_))
        && is_subtype_with_aliases(value, domain, ctx.aliases))
    .then(|| domain.clone())
}

/// Infers an instantiated callable while permitting its own fresh variables
/// to be completed by a unique visible trait conformance.
fn infer_instantiated_function_with_bounds_from(
    scheme: &FunctionScheme,
    function_name: Option<&str>,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    call_local_var_floor: Option<TypeVarId>,
) -> Result<Type, CallFailure<usize>> {
    if scheme.params.len() != args.len() {
        return Err(format!(
            "wrong arity for function call: expected {} args, found {}",
            scheme.params.len(),
            args.len()
        )
        .into());
    }

    // A singleton argument must not fix a shared generic before a later
    // argument supplies its complete domain (for example Lt and Comparison).
    // Explicit type arguments are already bound and remain authoritative.
    let deferred = |index: usize| defer_call_argument(scheme, index, ctx);
    for (index, expected) in scheme.params.iter().enumerate() {
        if deferred(index) {
            continue;
        }
        let Type::Var(id) = expected else { continue };
        if subst.contains_key(id) {
            continue;
        }
        let mut candidates = scheme
            .params
            .iter()
            .zip(args)
            .enumerate()
            .filter_map(|(index, (parameter, argument))| {
                if deferred(index) {
                    return None;
                }
                let argument = if parameter == expected {
                    argument
                } else if portable_list_element(parameter) == Some(expected) {
                    // List[A] supplies independent evidence about A. Only use
                    // closed tagged alternatives here, never the empty tail.
                    let element = portable_list_element(argument)?;
                    if !is_union_alternative(element) && !matches!(element, Type::Union(_)) {
                        return None;
                    }
                    element
                } else {
                    return None;
                };
                let argument = apply_subst(argument, subst);
                max_type_var(&argument).is_none().then_some(argument)
            })
            .collect::<Vec<_>>();
        if let [value] = candidates.as_slice() {
            let mut domains = scheme
                .params
                .iter()
                .zip(args)
                .enumerate()
                .filter(|(index, _)| !deferred(*index))
                .filter_map(|(_, (param, arg))| callback_domain(param, arg, expected, value, ctx));
            if let Some(domain) = domains.next() {
                if domains.all(|other| other == domain) {
                    candidates.push(domain);
                }
            }
        }
        if candidates.len() < 2 {
            continue;
        }
        if let Some(common) = candidates.iter().find(|candidate| {
            candidates
                .iter()
                .all(|argument| is_subtype_with_aliases(argument, candidate, ctx.aliases))
        }) {
            unify(expected, common, subst)?;
        } else if let Some(domain) = declared_list_domain(scheme, expected, &candidates, ctx) {
            unify(expected, &domain, subst)?;
        }
    }

    for (index, (expected, actual)) in scheme.params.iter().zip(args).enumerate() {
        if !deferred(index) {
            if let Some(narrowed) =
                trait_bounds::narrow_record_bound_union(expected, actual, scheme, ctx, subst)
            {
                let mut trial = subst.clone();
                if check_argument(&narrowed, actual, ctx, &mut trial).is_ok() {
                    *subst = trial;
                    continue;
                }
            }
            if let Err(message) = check_argument(expected, actual, ctx, subst) {
                trait_bounds::check_named_argument_evidence(
                    scheme,
                    function_name,
                    args,
                    ctx,
                    subst,
                )?;
                return Err(CallFailure::Argument(index, message));
            }
        }
    }
    if let Some(call_local_var_floor) = call_local_var_floor {
        // An indexed value argument is checked against the field type learned
        // from the receiver. The argument cannot choose that field type.
        trait_bounds::refine_record_field_types(scheme, ctx, subst, call_local_var_floor);
    }
    for (index, (expected, actual)) in scheme.params.iter().zip(args).enumerate() {
        if deferred(index) {
            let expected = apply_subst(expected, subst);
            if trait_bounds::accepts_conditional_unknown_argument(
                scheme, index, &expected, actual, ctx, subst,
            ) {
                continue;
            }
            let mut trial = subst.clone();
            check_argument(&expected, actual, ctx, &mut trial)
                .map_err(|message| CallFailure::Argument(index, message))?;
            if expected != apply_subst(&expected, &trial) {
                return Err(CallFailure::Argument(
                    index,
                    "a NoInfer argument cannot determine the expected type".into(),
                ));
            }
            *subst = trial;
        }
    }

    trait_bounds::retain_callable_result_evidence(scheme, function_name, args, ctx, subst)?;
    if let Some(call_local_var_floor) = call_local_var_floor {
        refine_call_local_trait_bounds(scheme, ctx, subst, call_local_var_floor);
        foreign_method_bounds::refine(scheme, ctx, subst, call_local_var_floor);
    }
    check_function_call_bounds(scheme, function_name, args, ctx, subst)?;

    Ok(instantiate_type(&scheme.ret, subst))
}

/// A constructor and a prior list can carry complementary alternatives of
/// one visible, transparent union. Require complete tag and payload agreement
/// before binding A. Never invent an arbitrary union to make a call succeed.
fn declared_list_domain(
    scheme: &FunctionScheme,
    expected: &Type,
    candidates: &[Type],
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    if !candidates.iter().all(is_union_alternative)
        || !scheme
            .params
            .iter()
            .any(|p| portable_list_element(p) == Some(expected))
    {
        return None;
    }
    let domain = normalize_union(candidates.to_vec());
    let Type::Union(actual) = &domain else {
        return None;
    };
    let declared = ctx.aliases.values().any(|alias| {
        if alias.is_opaque
            || !matches!(&alias.body, Type::Union(arms) if arms.len() == actual.len())
        {
            return false;
        }
        let Type::Union(arms) = expand_type_aliases(&alias.body, ctx.aliases) else {
            return false;
        };
        if arms.len() != actual.len() || !arms.iter().all(is_union_alternative) {
            return false;
        }
        let mut trial = HashMap::new();
        for arm in &arms {
            let mut matches = actual.iter().filter_map(|value| {
                let mut local = trial.clone();
                unify(arm, value, &mut local).ok().map(|_| local)
            });
            let Some(next) = matches.next() else {
                return false;
            };
            if matches.next().is_some() {
                return false;
            }
            trial = next;
        }
        let instantiated = apply_subst(&Type::Union(arms), &trial);
        is_subtype_with_aliases(&domain, &instantiated, ctx.aliases)
            && is_subtype_with_aliases(&instantiated, &domain, ctx.aliases)
    });
    declared.then_some(domain)
}

pub(super) fn check_argument(
    expected: &Type,
    actual: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let expected_substituted = apply_subst(expected, subst);
    let actual_substituted = apply_subst(actual, subst);
    if is_subtype_with_aliases(&actual_substituted, &expected_substituted, ctx.aliases) {
        return Ok(());
    }
    // A failed structural match may already have bound a variable in
    // an earlier field or callback input. Retry the expanded contracts
    // from the original evidence, never from that partial substitution.
    let mut trial = subst.clone();
    if let Err(message) = unify(expected, actual, &mut trial) {
        let expected_expanded = expand_type_aliases(&expected_substituted, ctx.aliases);
        let actual_expanded = expand_type_aliases(&actual_substituted, ctx.aliases);
        trial.clone_from(subst);
        if !is_subtype_with_aliases(&actual_expanded, &expected_expanded, ctx.aliases)
            && unify(&expected_expanded, &actual_expanded, &mut trial).is_err()
        {
            trial.clone_from(subst);
            if !infer_intersection_argument(&expected_expanded, &actual_expanded, ctx, &mut trial)?
            {
                return Err(message);
            }
        }
    }
    check_parameter_independence(ctx.rigid_type_parameters, &trial)?;
    *subst = trial;
    Ok(())
}

fn infer_intersection_argument(
    expected: &Type,
    actual: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<bool, String> {
    let Some(operands) = intersection_operands(actual) else {
        return Ok(false);
    };
    if intersection_operands(expected).is_some() {
        return Ok(false);
    }
    let mut pending = operands.iter().collect::<Vec<_>>();
    let mut matched = None;
    while let Some(operand) = pending.pop() {
        if let Some(nested) = intersection_operands(operand) {
            pending.extend(nested);
            continue;
        }
        let mut trial = subst.clone();
        if is_subtype_with_aliases(operand, expected, ctx.aliases)
            || unify(expected, operand, &mut trial).is_ok()
        {
            if matched.as_ref().is_some_and(|previous| previous != &trial) {
                return Err(format!(
                    "intersection operands infer different type arguments for {}",
                    pretty_type(expected),
                ));
            }
            matched = Some(trial);
        }
    }
    if let Some(matched) = matched {
        *subst = matched;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
mod list_domain_tests {
    use crate::terlan_typeck::test_support::check_syntax_output_with_std_interfaces;

    #[test]
    fn inferred_list_elements_require_a_declared_constructor_domain() {
        let source = r#"
module examples.Series.
import std.collections.List.{List}.
import std.core.Option.{Option, None, Some}.
uniform[A](n: Int, item: A, xs: List[A]): List[A] ->
    if { n == 0 -> xs; _ -> uniform(n - 1, item, [item | xs]) }.
pub schedule(): List[Option[Float]] ->
    let locked = uniform(1, None, []);
    let strikes = uniform(1, Some(1.0), locked);
    strikes.
"#;
        let check =
            |input: &str| check_syntax_output_with_std_interfaces(input, "std/core/Option.terl");
        let diagnostics = check(source);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        for invalid in [
            source.replace("Some(1.0)", "Some(true)"),
            source.replace("None, []", "Some(true), []"),
            source.replace("uniform(1, Some", "uniform[Some[Float]](1, Some"),
            source.replace("Some(1.0)", "1.0"),
        ] {
            assert!(!check(&invalid).is_empty(), "unexpected success: {invalid}");
        }
    }
}
