use std::collections::HashMap;

use crate::terlan_syntax::{
    SyntaxExprKind, SyntaxExprOutput, SyntaxPatternKind, SyntaxPatternOutput,
};

use crate::terlan_typeck::{
    apply_subst, call_has_named_args, complete_defaulted_call_arg_types, expand_resolved_aliases,
    expand_type_aliases, instantiate_constructor_scheme, instantiate_type, interface_type_aliases,
    is_constructor_name, next_constructor_type_var, parse_interface_constructor_schemes,
    reorder_named_call_arg_types, supplied_named_parameter_slots, unify, validate_named_call_args,
    ConstructorScheme, ExprInferContext, Type, TypeAlias, TypeVarId,
};

impl ConstructorScheme {
    pub(super) fn accepts_arity(&self, arity: usize) -> bool {
        arity >= self.min_arity && (self.vararg.is_some() || arity <= self.fixed_params.len())
    }

    /// Keep the same binder order and bounds for contextual hints and the
    /// final call check. Every supplied variadic slot shares its element type.
    pub(super) fn callable(&self, arity: usize) -> super::FunctionScheme {
        let mut params = self.fixed_params.clone();
        if let Some(element) = &self.vararg {
            params.resize(arity.max(params.len() + 1), element.clone());
        }
        super::FunctionScheme {
            skip_inference: Vec::new(),
            params,
            ret: self.ret.clone(),
            generic_params: self.generic_params.clone(),
            bounds: self.bounds.clone(),
        }
    }
}

pub(super) fn imported_constructor_schemes<'a>(
    name: &str,
    ctx: &'a ExprInferContext<'_>,
) -> Option<(&'a super::ModuleInterface, Vec<ConstructorScheme>)> {
    let imported = ctx.constructor_aliases.get(name)?;
    let interface = ctx.interface_map.get(imported.module.as_deref()?)?;
    let schemes = parse_interface_constructor_schemes(
        interface
            .constructors
            .get(&imported.name)
            .map(Vec::as_slice),
        interface,
        ctx.aliases,
    )?;
    Some((interface, schemes))
}

pub(super) fn remote_constructor_schemes<'a>(
    interface: &'a super::ModuleInterface,
    function: &'a str,
    ctx: &ExprInferContext<'_>,
) -> Option<(&'a str, Vec<ConstructorScheme>)> {
    let name = if function == "new" {
        super::interface_default_constructor_name(interface, &interface.module).unwrap_or(function)
    } else {
        function
    };
    let schemes = parse_interface_constructor_schemes(
        interface.constructors.get(name).map(Vec::as_slice),
        interface,
        ctx.aliases,
    )?;
    Some((name, schemes))
}

/// Infers a constructor call from explicit constructors or alias constructors.
///
/// Inputs:
/// - `name`: constructor name from source call syntax.
/// - `args`: inferred argument types.
/// - `arg_names`: optional source argument names parallel to `args`.
/// - `ctx`: expression inference context containing constructor and alias maps.
/// - `subst`: active type-variable substitution.
/// - `errors`: mutable diagnostic text sink.
///
/// Output:
/// - `Some(Type)` when a constructor-like shape exists for `name`.
/// - `None` when `name` is not constructor-like.
///
/// Transformation:
/// - Prefers explicit constructor declarations and falls back to eligible
///   single-shape alias constructors before delegating arity and unification to
///   scheme inference.
pub(super) fn infer_constructor_call(
    name: &str,
    args: &[Type],
    call: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    if let Some(schemes) = ctx.constructors.get(name) {
        return infer_constructor_schemes(name, schemes, args, call, ctx, subst, errors);
    }

    // An imported explicit constructor owns construction authority before an
    // imported transparent alias can suggest a physical initializer shape.
    if let Some((interface, schemes)) = imported_constructor_schemes(name, ctx) {
        let constructed =
            infer_constructor_schemes(name, &schemes, args, call, ctx, subst, errors)?;
        return Some(expand_type_aliases(
            &constructed,
            &interface_type_aliases(interface),
        ));
    }

    let schemes = alias_constructor_call_schemes(name, ctx.aliases)?;
    infer_constructor_schemes(name, &schemes, args, call, ctx, subst, errors)
}

/// Infers a constructor call against a candidate scheme set.
///
/// Inputs:
/// - `name`: constructor name used for diagnostics.
/// - `schemes`: explicit or alias-derived constructor schemes.
/// - `args`: inferred argument types.
/// - `arg_names`: optional source argument names parallel to `args`.
/// - `subst`: active type-variable substitution.
/// - `errors`: mutable diagnostic text sink.
///
/// Output:
/// - `Some(Type)` for a resolved constructor call or dynamic error result.
///
/// Transformation:
/// - Instantiates each candidate with fresh type variables, checks fixed or
///   vararg arity, unifies parameters, and commits only the successful trial
///   substitution.
pub(super) fn infer_constructor_schemes(
    name: &str,
    schemes: &[ConstructorScheme],
    args: &[Type],
    call: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let aliases = ctx.aliases;
    let arg_names = &call.arg_names;
    let mut last_error = None;
    let mut last_named_errors = Vec::new();

    for scheme in schemes {
        let first_var = ctx.fresh_start(next_constructor_type_var(args, subst));
        let instantiated = instantiate_constructor_scheme(scheme, first_var, ctx);
        ctx.reserve_declared_slots(first_var, scheme.generic_params.len());
        ctx.reserve_fresh_types(
            instantiated
                .fixed_params
                .iter()
                .chain(instantiated.vararg.iter())
                .chain(std::iter::once(&instantiated.ret)),
        );
        let mut trial_subst = subst.clone();
        let function_scheme = instantiated.callable(args.len());
        // Constructor type arguments name the owner's binders. Clause-local
        // trait witnesses are inferred from values and checked below.
        let owner;
        let explicit_scheme = if !call.type_args.is_empty() && !scheme.bounds.is_empty() {
            owner = super::FunctionScheme {
                skip_inference: Vec::new(),
                params: (first_var..first_var + scheme.generic_params.len())
                    .map(Type::Var)
                    .collect(),
                ret: Type::Dynamic,
                generic_params: scheme.generic_params.clone(),
                bounds: Vec::new(),
            };
            &owner
        } else {
            &function_scheme
        };
        if let Err(message) = super::expression::bind_explicit_call_type_args(
            explicit_scheme,
            first_var,
            Some(name),
            &call.type_args,
            ctx,
            &mut trial_subst,
        ) {
            last_error = Some(message);
            continue;
        }
        let param_names = instantiated
            .param_names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let effective_args = if call_has_named_args(arg_names) {
            let mut named_errors = Vec::new();
            if !validate_named_call_args(name, arg_names, &param_names, &mut named_errors) {
                last_named_errors = named_errors;
                continue;
            }

            if instantiated.vararg.is_none() {
                if !validate_required_defaulted_constructor_call_args(
                    name,
                    arg_names,
                    &instantiated,
                    &mut named_errors,
                ) {
                    last_named_errors = named_errors;
                    continue;
                }
                complete_defaulted_call_arg_types(
                    args,
                    arg_names,
                    &param_names,
                    &instantiated.fixed_params,
                )
            } else {
                let Some(ordered) = reorder_named_call_arg_types(args, arg_names, &param_names)
                else {
                    last_named_errors =
                        vec![format!("incomplete named arguments for call to `{name}`")];
                    continue;
                };
                ordered
            }
        } else if instantiated.vararg.is_none() && args.len() >= instantiated.min_arity {
            complete_defaulted_call_arg_types(
                args,
                arg_names,
                &param_names,
                &instantiated.fixed_params,
            )
        } else {
            args.to_vec()
        };
        let result = if let Some(vararg) = &instantiated.vararg {
            infer_varargs_constructor_call(
                name,
                &instantiated,
                vararg,
                &effective_args,
                aliases,
                &mut trial_subst,
            )
        } else if effective_args.len() >= instantiated.min_arity
            && effective_args.len() <= instantiated.fixed_params.len()
        {
            infer_fixed_constructor_call(&instantiated, &effective_args, aliases, &mut trial_subst)
        } else {
            Err(format!(
                "constructor {} has arity mismatch: expected {}..{} args, found {}",
                name,
                instantiated.min_arity,
                instantiated.fixed_params.len(),
                effective_args.len()
            ))
        };

        match result {
            Ok(ty) => {
                if let Err(message) = super::expression::check_function_bounds(
                    &function_scheme,
                    Some(name),
                    ctx,
                    &trial_subst,
                ) {
                    last_error = Some(message);
                    continue;
                }
                *subst = trial_subst;
                return Some(ty);
            }
            Err(message) => last_error = Some(message),
        }
    }

    if last_error.is_none() && !last_named_errors.is_empty() {
        errors.extend(last_named_errors);
    } else {
        errors.push(
            last_error
                .unwrap_or_else(|| format!("no matching constructor {} / {}", name, args.len())),
        );
    }
    Some(Type::Dynamic)
}

/// Validates required constructor parameters for default-aware calls.
///
/// Inputs:
/// - `name`: constructor name used in diagnostics.
/// - `arg_names`: optional source names parallel to supplied arguments.
/// - `scheme`: selected constructor scheme.
/// - `errors`: output diagnostic sink.
///
/// Output:
/// - `true` when all required constructor parameters are supplied.
///
/// Transformation:
/// - Computes supplied declaration slots from positional and named arguments,
///   then rejects any required slot before the constructor's `min_arity`.
fn validate_required_defaulted_constructor_call_args(
    name: &str,
    arg_names: &[Option<String>],
    scheme: &ConstructorScheme,
    errors: &mut Vec<String>,
) -> bool {
    let param_names = scheme
        .param_names
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let supplied = supplied_named_parameter_slots(arg_names, &param_names);
    for (index, parameter) in scheme.param_names.iter().take(scheme.min_arity).enumerate() {
        if !supplied.contains(&index) {
            errors.push(format!(
                "missing required argument `{}` for constructor `{}`",
                parameter, name
            ));
        }
    }

    errors.is_empty()
}

/// Infers a fixed-arity constructor call.
///
/// Inputs:
/// - `scheme`: instantiated constructor scheme.
/// - `args`: inferred argument types.
/// - `subst`: active type-variable substitution.
///
/// Output:
/// - Resolved return type or unification error text.
///
/// Transformation:
/// - Unifies each fixed parameter against the corresponding argument and
///   applies the resulting substitution to the constructor return type.
fn infer_fixed_constructor_call(
    scheme: &ConstructorScheme,
    args: &[Type],
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, String> {
    for (expected, actual) in scheme.fixed_params.iter().zip(args.iter()) {
        unify_constructor_argument(expected, actual, aliases, subst)?;
    }

    Ok(instantiate_type(&scheme.ret, subst))
}

/// Infers a vararg constructor call.
///
/// Inputs:
/// - `name`: constructor name used for diagnostics.
/// - `scheme`: instantiated constructor scheme.
/// - `vararg`: repeated parameter type.
/// - `args`: inferred argument types.
/// - `subst`: active type-variable substitution.
///
/// Output:
/// - Resolved return type or unification error text.
///
/// Transformation:
/// - Checks the fixed prefix, then unifies every remaining argument against the
///   repeated vararg type before applying the return substitution.
fn infer_varargs_constructor_call(
    name: &str,
    scheme: &ConstructorScheme,
    vararg: &Type,
    args: &[Type],
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, String> {
    if args.len() < scheme.fixed_params.len() {
        return Err(format!(
            "constructor {} expects at least {} args, found {}",
            name,
            scheme.fixed_params.len(),
            args.len()
        ));
    }

    for (expected, actual) in scheme.fixed_params.iter().zip(args.iter()) {
        unify_constructor_argument(expected, actual, aliases, subst)?;
    }

    for actual in args.iter().skip(scheme.fixed_params.len()) {
        unify_constructor_argument(vararg, actual, aliases, subst)?;
    }

    Ok(instantiate_type(&scheme.ret, subst))
}

fn unify_constructor_argument(
    expected: &Type,
    actual: &Type,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    // Preserve named generic arguments when direct unification succeeds. A
    // structural retry must not inherit partial bindings from a failed attempt.
    let mut trial = subst.clone();
    match unify(expected, actual, &mut trial) {
        Ok(()) => {
            *subst = trial;
            Ok(())
        }
        Err(original) => {
            let expected = apply_subst(expected, subst);
            let actual = apply_subst(actual, subst);
            // Recursive constructors can expose one more layer of their
            // union than the parameter. Compare through the cycle boundary
            // before expanding both sides and unrolling the cycle again.
            if super::is_subtype_with_aliases(&actual, &expected, aliases) {
                return Ok(());
            }
            let expected = expand_resolved_aliases(&expected, aliases);
            let actual = expand_resolved_aliases(&actual, aliases);
            unify(&expected, &actual, subst).map_err(|_| original)
        }
    }
}

/// Keep the representation constructor private to the declaring module.
/// It has its own binders, including phantom parameters absent from the
/// representation. Instantiate it through the ordinary constructor checker.
pub(super) fn opaque_representations(
    module: &crate::terlan_syntax::SyntaxModuleOutput,
    aliases: &HashMap<String, TypeAlias>,
) -> HashMap<String, ConstructorScheme> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| {
            let crate::terlan_syntax::SyntaxDeclarationPayload::Type {
                name,
                params,
                is_opaque: true,
                representation: None,
                ..
            } = &declaration.payload
            else {
                return None;
            };
            let alias = aliases.get(name)?;
            Some((
                name.clone(),
                ConstructorScheme {
                    generic_params: params.clone(),
                    bounds: alias.bounds.clone(),
                    param_names: Vec::new(),
                    fixed_params: vec![expand_type_aliases(&alias.body, aliases)],
                    min_arity: 1,
                    vararg: None,
                    ret: Type::Named {
                        module: None,
                        name: name.clone(),
                        args: alias.params.iter().copied().map(Type::Var).collect(),
                    },
                    coverage_template: None,
                },
            ))
        })
        .collect()
}

/// Only the declaring module has the representation scheme. Project one
/// product at a time so a binding to a nested opaque value stays nominal.
pub(super) fn local_opaque_product(ty: &Type, ctx: &ExprInferContext<'_>) -> Option<Type> {
    let Type::Named { module, name, args } = ty else {
        return None;
    };
    if module
        .as_deref()
        .is_some_and(|owner| owner != ctx.current_module)
    {
        return None;
    }
    let scheme = ctx.opaque_representations.get(name)?;
    let [product @ Type::Tuple(_)] = scheme.fixed_params.as_slice() else {
        return None;
    };
    let params = &ctx.aliases.get(name)?.params;
    if params.len() != args.len() {
        return None;
    }
    let mapping = params.iter().copied().zip(args.iter().cloned()).collect();
    Some(super::substitute_type_vars(product, &mapping))
}

pub(super) fn infer_opaque_constructor(
    name: &str,
    args: &[Type],
    call: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let representation = ctx.opaque_representations.get(name)?;
    let result = infer_constructor_schemes(
        name,
        std::slice::from_ref(representation),
        args,
        call,
        ctx,
        subst,
        errors,
    )?;
    if !representation.generic_params.is_empty() && matches!(result, Type::Named { .. }) {
        super::checked_receiver_calls::record_representation(
            call.span.into(),
            name,
            result.clone(),
            ctx,
        );
    }
    Some(result)
}

/// Derives constructor schemes from an eligible type alias.
///
/// Inputs:
/// - `name`: alias name, optionally qualified.
/// - `aliases`: alias table containing the candidate alias body.
///
/// Output:
/// - Constructor schemes for zero-payload atom aliases and tuple aliases.
/// - `None` for opaque, lowercase, or non-single-shape aliases.
///
/// Transformation:
/// - Expands aliases, extracts constructor payload parameters from the runtime
///   representation, attaches source tuple-field labels when present, and
///   returns a scheme whose return type is the alias body.
pub(crate) fn alias_constructor_schemes(
    name: &str,
    aliases: &HashMap<String, TypeAlias>,
) -> Option<Vec<ConstructorScheme>> {
    let constructor_name = name.rsplit('.').next().unwrap_or(name);
    if !is_constructor_name(constructor_name) {
        return None;
    }

    let alias = aliases.get(name)?;
    if alias.is_opaque {
        return None;
    }

    let body = expand_type_aliases(&alias.body, aliases);
    let fixed_params = alias_constructor_params(&body)?;
    let param_names = if alias.constructor_param_names.len() == fixed_params.len() {
        alias.constructor_param_names.clone()
    } else {
        Vec::new()
    };
    let coverage_template = match &body {
        Type::LiteralAtom(atom) => Some(coverage_pattern(
            SyntaxPatternKind::Atom,
            Some(atom.clone()),
            Vec::new(),
        )),
        Type::Tuple(items) => {
            let Type::LiteralAtom(atom) = items.first()? else {
                return None;
            };
            let mut children = vec![coverage_pattern(
                SyntaxPatternKind::Atom,
                Some(atom.clone()),
                Vec::new(),
            )];
            children.extend((0..fixed_params.len()).map(|index| {
                coverage_pattern(
                    SyntaxPatternKind::Placeholder,
                    Some(format!("$constructor_param:{index}")),
                    Vec::new(),
                )
            }));
            Some(coverage_pattern(SyntaxPatternKind::Tuple, None, children))
        }
        _ => None,
    };
    Some(vec![ConstructorScheme {
        bounds: Vec::new(),
        generic_params: Vec::new(),
        param_names,
        min_arity: fixed_params.len(),
        fixed_params,
        vararg: None,
        ret: body,
        coverage_template,
    }])
}

/// Derives the structural pattern represented by a constructor body.
///
/// Inputs:
/// - `body`: checked constructor source body.
/// - `param_names`: fixed source parameters in declaration order.
/// - `aliases`: visible transparent aliases for canonical atom values.
///
/// Output:
/// - A tuple or atom pattern template whose parameter placeholders can be
///   replaced by constructor-pattern arguments.
///
/// Transformation:
/// - Preserves physical tuple structure, replaces parameter references with
///   indexed placeholders, and canonicalizes constant atom aliases. This lets
///   exhaustiveness use declared constructor identity even when the source
///   constructor name differs from its runtime atom tag.
pub(crate) fn constructor_coverage_template(
    body: &SyntaxExprOutput,
    param_names: &[String],
    aliases: &HashMap<String, TypeAlias>,
) -> Option<SyntaxPatternOutput> {
    match body.kind {
        SyntaxExprKind::Tuple => Some(coverage_pattern(
            SyntaxPatternKind::Tuple,
            None,
            body.children
                .iter()
                .map(|child| constructor_coverage_template(child, param_names, aliases))
                .collect::<Option<Vec<_>>>()?,
        )),
        SyntaxExprKind::Atom => Some(coverage_pattern(
            SyntaxPatternKind::Atom,
            body.text.clone(),
            Vec::new(),
        )),
        SyntaxExprKind::Var => {
            let name = body.text.as_deref()?;
            if let Some(index) = param_names.iter().position(|param| param == name) {
                return Some(coverage_pattern(
                    SyntaxPatternKind::Placeholder,
                    Some(format!("$constructor_param:{index}")),
                    Vec::new(),
                ));
            }
            let alias = aliases.get(name)?;
            match expand_type_aliases(&alias.body, aliases) {
                Type::LiteralAtom(atom) => Some(coverage_pattern(
                    SyntaxPatternKind::Atom,
                    Some(atom),
                    Vec::new(),
                )),
                _ => None,
            }
        }
        _ => None,
    }
}

fn coverage_pattern(
    kind: SyntaxPatternKind,
    text: Option<String>,
    children: Vec<SyntaxPatternOutput>,
) -> SyntaxPatternOutput {
    SyntaxPatternOutput {
        span: None,
        expanded_from: Vec::new(),
        kind,
        arity: children.len(),
        text,
        children,
        fields: Vec::new(),
    }
}

/// Derives callable constructor schemes from an eligible type alias.
///
/// Inputs:
/// - `name`: alias name, optionally qualified.
/// - `aliases`: alias table containing the candidate alias body.
///
/// Output:
/// - Non-nullary alias constructor schemes.
/// - `None` when the alias has no callable payload.
///
/// Transformation:
/// - Reuses alias constructor extraction and removes zero-payload aliases so
///   names such as `None()` remain invalid.
pub(super) fn alias_constructor_call_schemes(
    name: &str,
    aliases: &HashMap<String, TypeAlias>,
) -> Option<Vec<ConstructorScheme>> {
    alias_constructor_schemes(name, aliases).and_then(|schemes| {
        let callable = schemes
            .into_iter()
            .filter(|scheme| !scheme.fixed_params.is_empty() || scheme.vararg.is_some())
            .collect::<Vec<_>>();
        (!callable.is_empty()).then_some(callable)
    })
}

/// Extracts alias constructor parameters from a runtime representation.
///
/// Inputs:
/// - `body`: expanded alias body.
///
/// Output:
/// - Empty parameters for atom literal aliases.
/// - Tuple payload parameters for tagged tuple aliases.
/// - `None` for shapes that do not define constructor syntax.
///
/// Transformation:
/// - Treats `{Atom["tag"], value...}` as constructor-like and removes the tag
///   from the callable parameter list.
fn alias_constructor_params(body: &Type) -> Option<Vec<Type>> {
    match body {
        Type::LiteralAtom(_) => Some(Vec::new()),
        Type::Tuple(items) => match items.first() {
            Some(Type::LiteralAtom(_)) => Some(items.iter().skip(1).cloned().collect()),
            _ => None,
        },
        _ => None,
    }
}
