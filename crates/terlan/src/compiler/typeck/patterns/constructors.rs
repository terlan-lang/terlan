//! Constructor pattern resolution, structural matching, and instantiation.

use super::{
    alias_constructor_schemes, apply_subst, check_syntax_pattern, expand_type_aliases,
    instantiate_constructor_scheme, next_constructor_type_var, parse_interface_constructor_schemes,
    pretty_type, unify, ConstructorScheme, ExprInferContext, HashMap, SyntaxPatternKind,
    SyntaxPatternOutput, Type, TypeAlias, TypeVarId,
};
use crate::terlan_typeck::type_system::expand_interface_global_aliases;

/// Checks a constructor pattern against a structural constructor shape.
///
/// Inputs:
/// - `pattern`: constructor-style pattern from syntax output.
/// - `expected`: expected scrutinee type.
/// - `aliases`: visible type aliases.
/// - `ctx`: optional expression inference context.
/// - `locals`: branch-local bindings to populate.
/// - `subst`: active type-variable substitutions.
///
/// Output:
/// - `Some(Ok(()))` when the structural shape matches, `Some(Err(_))` for an
///   applicable mismatch, or `None` when this helper cannot handle the shape.
///
/// Transformation:
/// - Matches constructor names to tuple atom heads or literal atoms and checks
///   child patterns against payload positions.
pub(super) fn check_structural_constructor_pattern(
    pattern: &SyntaxPatternOutput,
    expected: &Type,
    aliases: &HashMap<String, TypeAlias>,
    ctx: Option<&ExprInferContext<'_>>,
    locals: &mut HashMap<String, Type>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Result<(), String>> {
    let name = pattern.text.as_deref().unwrap_or_default();
    let atom = constructor_pattern_atom_name(name);
    match expected {
        Type::Union(variants) => {
            let mut last_error = None;
            for variant in variants {
                let mut trial_subst = subst.clone();
                let mut trial_locals = locals.clone();
                match check_structural_constructor_pattern(
                    pattern,
                    variant,
                    aliases,
                    ctx,
                    &mut trial_locals,
                    &mut trial_subst,
                ) {
                    Some(Ok(())) => {
                        *subst = trial_subst;
                        *locals = trial_locals;
                        return Some(Ok(()));
                    }
                    Some(Err(message)) => last_error = Some(message),
                    None => {}
                }
            }
            last_error.map(Err)
        }
        Type::Tuple(items) => {
            let Some(Type::LiteralAtom(head)) = items.first() else {
                return None;
            };
            if head != &atom {
                return None;
            }
            if pattern.children.len() != items.len().saturating_sub(1) {
                let expected_arity = items.len().saturating_sub(1);
                return Some(Err(format!(
                    "constructor {} has arity mismatch: expected {}..{} args, found {}",
                    name,
                    expected_arity,
                    expected_arity,
                    pattern.children.len()
                )));
            }
            for (child, expected_child) in pattern.children.iter().zip(items.iter().skip(1)) {
                if let Err(message) =
                    check_syntax_pattern(child, expected_child, aliases, ctx, locals, subst)
                {
                    return Some(Err(message));
                }
            }
            Some(Ok(()))
        }
        Type::LiteralAtom(head) if head == &atom && pattern.children.is_empty() => Some(Ok(())),
        _ => None,
    }
}

/// Converts a constructor-pattern name to its structural atom head.
///
/// Inputs:
/// - `name`: constructor-pattern identifier such as `Some`.
///
/// Output:
/// - Canonical snake-case atom name used by structural tuple aliases.
///
/// Transformation:
/// - Shares the language's camel-case, acronym, and digit-boundary conversion
///   instead of inventing a different tag spelling during coverage analysis.
pub(super) fn constructor_pattern_atom_name(name: &str) -> String {
    crate::terlan_syntax::type_name_to_atom_payload(name.rsplit('.').next().unwrap_or(name))
}

/// Checks a constructor-style pattern against an expected type.
///
/// Inputs:
/// - `pattern`: constructor pattern.
/// - `expected`: type expected by the matched expression.
/// - `aliases`: aliases available for structural expansion.
/// - `ctx`: expression context used for constructor lookup.
/// - `locals`: mutable binding environment updated by successful bindings.
/// - `subst`: mutable type-variable substitution map.
///
/// Output:
/// - `Some(Ok(()))` when a constructor name is recognized and compatible.
/// - `Some(Err(_))` when the constructor name is recognized but invalid.
/// - `None` when the pattern is not constructor-shaped.
///
/// Transformation:
/// - Resolves local, alias, or imported constructor schemes, checks arity and
///   return compatibility, then recursively validates constructor payload
///   patterns against the selected scheme.
pub(super) fn check_syntax_constructor_pattern(
    pattern: &SyntaxPatternOutput,
    expected: &Type,
    aliases: &HashMap<String, TypeAlias>,
    ctx: Option<&ExprInferContext<'_>>,
    locals: &mut HashMap<String, Type>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Result<(), String>> {
    let name = pattern.text.as_deref().unwrap_or_default();
    if !is_constructor_pattern_name(name) {
        return None;
    }
    let ctx = ctx?;
    if let Some(message) = imported_opaque_constructor_pattern_error(name, ctx) {
        return Some(Err(message));
    }
    let Some(schemes) = constructor_pattern_schemes(name, ctx) else {
        return Some(Err(format!("unknown constructor pattern {}", name)));
    };
    if schemes.is_empty() {
        return Some(Err(format!(
            "constructor {} is construction-only and cannot be used as a pattern",
            name
        )));
    }
    let mut last_error = None;

    for scheme in schemes {
        let local_floor = locals
            .values()
            .filter_map(super::super::max_type_var)
            .max()
            .map_or(0, |id| id + 1);
        let instantiated = instantiate_constructor_scheme(
            &scheme,
            next_constructor_type_var(std::slice::from_ref(expected), subst)
                .max(local_floor)
                .max(ctx.fresh_type_var_floor)
                .max(ctx.next_inference_var.get()),
        );
        ctx.reserve_fresh_types(
            instantiated
                .fixed_params
                .iter()
                .chain(instantiated.vararg.iter())
                .chain(std::iter::once(&instantiated.ret)),
        );
        let mut trial_subst = subst.clone();
        let mut trial_locals = locals.clone();

        let arity_ok = if instantiated.vararg.is_some() {
            pattern.children.len() >= instantiated.min_arity
        } else {
            pattern.children.len() >= instantiated.min_arity
                && pattern.children.len() <= instantiated.fixed_params.len()
        };
        if !arity_ok {
            last_error = Some(format!(
                "constructor {} has arity mismatch: expected {}..{} args, found {}",
                name,
                instantiated.min_arity,
                instantiated.fixed_params.len(),
                pattern.children.len()
            ));
            continue;
        }

        let expanded_expected = expand_type_aliases(expected, aliases);
        let expanded_expected = expand_interface_global_aliases(&expanded_expected, aliases);
        if let Err(message) = unify_constructor_pattern_return(
            &expanded_expected,
            &instantiated.ret,
            &mut trial_subst,
        ) {
            last_error = Some(message);
            continue;
        }

        let mut failed = None;
        for (index, arg) in pattern.children.iter().enumerate() {
            let expected_arg = instantiated
                .fixed_params
                .get(index)
                .or(instantiated.vararg.as_ref())
                .cloned()
                .unwrap_or(Type::Dynamic);
            let expected_arg = apply_subst(&expected_arg, &trial_subst);
            if let Err(message) = check_syntax_pattern(
                arg,
                &expected_arg,
                aliases,
                Some(ctx),
                &mut trial_locals,
                &mut trial_subst,
            ) {
                failed = Some(message);
                break;
            }
        }

        if let Some(message) = failed {
            last_error = Some(message);
            continue;
        }

        *subst = trial_subst;
        *locals = trial_locals;
        return Some(Ok(()));
    }

    Some(Err(last_error.unwrap_or_else(|| {
        format!(
            "no matching constructor {} / {}",
            name,
            pattern.children.len()
        )
    })))
}

/// Unifies a constructor-pattern return with the expected match type.
///
/// Inputs:
/// - `expected`: type expected by the matched expression.
/// - `actual`: constructor return type.
/// - `subst`: mutable type-variable substitution map.
///
/// Output:
/// - `Ok(())` when the constructor can inhabit the expected type.
///
/// Transformation:
/// - Tries each union variant independently when matching union types,
///   otherwise performs ordinary unification.
fn unify_constructor_pattern_return(
    expected: &Type,
    actual: &Type,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    match expected {
        Type::Union(variants) => {
            let mut last_error = None;
            for variant in variants {
                let mut trial = subst.clone();
                match unify_constructor_pattern_return(variant, actual, &mut trial) {
                    Ok(()) => {
                        *subst = trial;
                        return Ok(());
                    }
                    Err(message) => last_error = Some(message),
                }
            }
            Err(last_error.unwrap_or_else(|| {
                format!(
                    "expected {} found {}",
                    pretty_type(expected),
                    pretty_type(actual)
                )
            }))
        }
        _ => unify(actual, expected, subst),
    }
}

/// Resolves constructor schemes available to a pattern name.
///
/// Inputs:
/// - `name`: constructor-pattern name.
/// - `ctx`: expression inference context with local and imported constructors.
///
/// Output:
/// - Matching constructor schemes when the name resolves.
///
/// Transformation:
/// - Looks for explicit constructors, alias-generated constructors, and
///   imported interface constructors in that order.
fn constructor_pattern_schemes(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<Vec<ConstructorScheme>> {
    if let Some(schemes) = ctx.constructors.get(name) {
        return Some(pattern_capable_constructor_schemes(schemes));
    }

    if let Some(schemes) = alias_constructor_schemes(name, ctx.aliases) {
        return Some(schemes);
    }

    let imported = ctx.constructor_aliases.get(name)?;
    let interface = ctx.interface_map.get(imported.module.as_deref()?)?;
    parse_interface_constructor_schemes(
        interface
            .constructors
            .get(&imported.name)
            .map(Vec::as_slice),
        interface,
        ctx.aliases,
    )
    .map(|schemes| pattern_capable_constructor_schemes(&schemes))
}

/// Retains only fixed, total constructors whose bodies can be inverted safely.
fn pattern_capable_constructor_schemes(schemes: &[ConstructorScheme]) -> Vec<ConstructorScheme> {
    schemes
        .iter()
        .filter_map(|scheme| {
            (scheme.coverage_template.is_some()
                && scheme.vararg.is_none()
                && !is_checked_constructor_return(&scheme.ret))
            .then(|| {
                let mut pattern_scheme = scheme.clone();
                pattern_scheme.min_arity = pattern_scheme.fixed_params.len();
                pattern_scheme
            })
        })
        .collect()
}

/// Checked construction results expose `Some`/`None` or `Ok`/`Err`, not a new pattern.
fn is_checked_constructor_return(ty: &Type) -> bool {
    let Type::Union(variants) = ty else {
        return false;
    };
    let has_atom = |expected: &str| {
        variants
            .iter()
            .any(|variant| matches!(variant, Type::LiteralAtom(atom) if atom == expected))
    };
    let has_unary_tuple = |expected: &str| {
        variants.iter().any(|variant| {
            matches!(
                variant,
                Type::Tuple(items)
                    if items.len() == 2
                        && matches!(items.first(), Some(Type::LiteralAtom(atom)) if atom == expected)
            )
        })
    };
    variants.len() == 2
        && ((has_atom("none") && has_unary_tuple("some"))
            || (has_unary_tuple("ok") && has_unary_tuple("error")))
}

/// Expands an explicit constructor pattern into its physical coverage shape.
pub(super) fn explicit_constructor_coverage_pattern(
    name: &str,
    args: &[SyntaxPatternOutput],
    ctx: &ExprInferContext<'_>,
) -> Option<SyntaxPatternOutput> {
    let schemes = constructor_pattern_schemes(name, ctx)?;
    let matching = schemes
        .into_iter()
        .filter(|scheme| scheme.vararg.is_none() && scheme.fixed_params.len() == args.len())
        .collect::<Vec<_>>();
    let first = instantiate_coverage_template(matching.first()?.coverage_template.as_ref()?, args)?;
    for scheme in matching.iter().skip(1) {
        let candidate = instantiate_coverage_template(scheme.coverage_template.as_ref()?, args)?;
        if candidate != first {
            return None;
        }
    }
    Some(first)
}

fn instantiate_coverage_template(
    template: &SyntaxPatternOutput,
    args: &[SyntaxPatternOutput],
) -> Option<SyntaxPatternOutput> {
    if template.kind == SyntaxPatternKind::Placeholder {
        let index = template
            .text
            .as_deref()?
            .strip_prefix("$constructor_param:")?
            .parse::<usize>()
            .ok()?;
        return args.get(index).cloned();
    }
    let mut instantiated = template.clone();
    instantiated.children = template
        .children
        .iter()
        .map(|child| instantiate_coverage_template(child, args))
        .collect::<Option<Vec<_>>>()?;
    instantiated.arity = instantiated.children.len();
    Some(instantiated)
}

/// Returns the opaque-import error for an imported constructor pattern.
///
/// Inputs:
/// - `name`: constructor-pattern name.
/// - `ctx`: expression inference context with imported constructor aliases.
///
/// Output:
/// - Error message when the imported type is opaque outside its module.
///
/// Transformation:
/// - Resolves the constructor alias to its interface and rejects constructor
///   matching when the provider marks the type opaque.
fn imported_opaque_constructor_pattern_error(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<String> {
    let imported = ctx.constructor_aliases.get(name)?;
    let interface = ctx.interface_map.get(imported.module.as_deref()?)?;
    let module = imported
        .module
        .as_deref()
        .filter(|module| *module != ctx.current_module)?;
    interface.opaque_types.contains(&imported.name).then(|| {
        format!(
            "cannot match opaque type {}.{} as constructor pattern outside defining module",
            module, imported.name
        )
    })
}

/// Returns whether a name is syntactically constructor-pattern shaped.
///
/// Inputs:
/// - `name`: candidate pattern name.
///
/// Output:
/// - `true` when the name starts with an uppercase ASCII character.
///
/// Transformation:
/// - Applies Terlan's constructor-pattern naming convention.
fn is_constructor_pattern_name(name: &str) -> bool {
    matches!(name.chars().next(), Some(ch) if ch.is_ascii_uppercase())
}
