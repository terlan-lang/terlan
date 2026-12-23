use super::*;

mod comprehension;
use comprehension::{clause_references_later_binding, collect_pattern_bindings};
pub(super) use comprehension::{infer_syntax_let_expr, infer_syntax_list_comprehension};

mod function;
mod joins;
mod let_else;
mod valued_coverage;
pub(super) use function::infer_syntax_fun_expr;
use let_else::infer_syntax_let_else;

/// A diagnostic placeholder is not an explicit Dynamic contract. Give a
/// failed binding a fresh variable for continued checking, just as for a
/// failed pattern. The original error still prevents compilation.
fn binding_input(
    ty: Type,
    diagnosed: bool,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Type {
    if !diagnosed || !matches!(apply_subst(&ty, subst), Type::Dynamic) {
        return ty;
    }
    ctx.reserve_fresh_types(locals.values());
    let recovery = Type::Var(ctx.fresh_start(next_function_type_var(&[], subst)));
    ctx.reserve_fresh_types([&recovery]);
    recovery
}

/// Diagnose a binding at its pattern, keeping unbound names in scope only
/// for error recovery. Speculative pattern checks must never invent bindings.
fn check_binding_pattern(
    pattern: &SyntaxPatternOutput,
    expected: &Type,
    ctx: &ExprInferContext,
    locals: &mut HashMap<String, Type>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    check_syntax_pattern(pattern, expected, ctx.aliases, Some(ctx), locals, subst).map_err(
        |message| {
            // A mismatch can occur before any children are visited. Reserve distinct
            // variables for the missing names so independent errors are still checked.
            let mut names = HashSet::new();
            collect_pattern_bindings(pattern, &mut names);
            let mut names: Vec<_> = names.into_iter().collect();
            names.sort_unstable();
            let floor = next_function_type_var(std::slice::from_ref(expected), subst).max(
                locals
                    .values()
                    .filter_map(max_type_var)
                    .max()
                    .map_or(0, |id| id + 1),
            );
            let mut next = ctx.fresh_start(floor);
            for name in names {
                locals.entry(name).or_insert_with(|| {
                    let variable = Type::Var(next);
                    next += 1;
                    variable
                });
            }
            ctx.reserve_fresh_types(locals.values());
            match pattern.span {
                Some(span) if span.start < span.end => spanned_expression_error(span, message),
                _ => message,
            }
        },
    )
}

/// Infers a case expression.
///
/// Inputs:
/// - `expr`: syntax-output case expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Union of branch body types.
///
/// Transformation:
/// - Infers the scrutinee, type-checks each pattern against it with scoped
///   locals, applies guards, and normalizes branch body types.
pub(super) fn infer_syntax_case_expr(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let Some(scrutinee) = expr.children.first() else {
        errors.push("case expression requires a scrutinee".into());
        return Type::Dynamic;
    };
    let before = errors.len();
    let scrutinee_type = infer_syntax_expr(scrutinee, locals, ctx, subst, errors);
    let scrutinee_type = binding_input(scrutinee_type, errors.len() > before, locals, ctx, subst);
    let match_type = case_match_type(expr, scrutinee_type, ctx, subst);
    check_case_exhaustiveness(expr, &match_type, ctx, errors);
    let branches = expr
        .clauses
        .iter()
        .enumerate()
        .map(|(clause_index, clause)| {
            let CaseScope {
                locals: mut clause_locals,
                subst: mut clause_subst,
                pattern_error,
            } = case_scope(expr, clause_index, &match_type, locals, ctx, subst);
            if let Some(message) = pattern_error {
                errors.push(message);
            }
            if let Some(guard) = clause.guard.as_ref() {
                super::check_clause_guard_purity(
                    guard,
                    "case guard",
                    &clause_locals,
                    ctx,
                    &clause_subst,
                    errors,
                );
                check_clause_guard_type(
                    guard,
                    "case guard",
                    &mut clause_locals,
                    ctx,
                    &mut clause_subst,
                    errors,
                );
            }

            apply_subst_to_locals(&mut clause_locals, &clause_subst);
            let branch_type = infer_syntax_expr_in_context(
                &clause.body,
                expected,
                &clause_locals,
                ctx,
                &mut clause_subst,
                errors,
            );
            super::super::binding_type_observations::record(
                &clause.patterns,
                &clause_locals,
                &clause_subst,
            );
            apply_subst(&branch_type, &clause_subst)
        })
        .collect::<Vec<_>>();

    joins::join(expr, branches, ctx, errors)
}

/// Ordinary inference and purity classification must bind the same pattern
/// against the same remaining variants, including through nested case arms.
pub(super) fn case_match_type(
    expr: &SyntaxExprOutput,
    scrutinee_type: Type,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Type {
    widen_case_scrutinee_type_for_patterns(&scrutinee_type, expr, ctx, subst)
        .unwrap_or(scrutinee_type)
}

pub(super) struct CaseScope {
    pub(super) locals: HashMap<String, Type>,
    pub(super) subst: HashMap<TypeVarId, Type>,
    pub(super) pattern_error: Option<String>,
}

pub(super) fn case_scope(
    expr: &SyntaxExprOutput,
    clause_index: usize,
    match_type: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> CaseScope {
    let clause = &expr.clauses[clause_index];
    let mut clause_locals = locals.clone();
    let mut clause_subst = subst.clone();
    let mut pattern_error = None;
    if let Some(pattern) = clause.patterns.first() {
        let clause_match_type = if matches!(
            pattern.kind,
            SyntaxPatternKind::Var | SyntaxPatternKind::Alias
        ) {
            remaining_case_match_type(&expr.clauses[..clause_index], match_type, ctx.aliases)
        } else {
            match_type.clone()
        };
        pattern_error = check_binding_pattern(
            pattern,
            &clause_match_type,
            ctx,
            &mut clause_locals,
            &mut clause_subst,
        )
        .err();
    }

    CaseScope {
        locals: clause_locals,
        subst: clause_subst,
        pattern_error,
    }
}

/// Removes a fully consumed recursive list variant from a catch-all binding.
///
/// Inputs:
/// - `prior_clauses`: case clauses preceding the catch-all.
/// - `match_type`: complete scrutinee type.
/// - `aliases`: visible aliases used to reveal finite union variants.
///
/// Output:
/// - The normalized union without its list variant when prior clauses cover
///   both list shapes, otherwise the original match type.
///
/// Transformation:
/// - Performs the narrow refinement needed by recursive container aliases.
///   Other union variants remain untouched so constructor and scalar pattern
///   inference retains its established generic-substitution behavior.
fn remaining_case_match_type(
    prior_clauses: &[crate::terlan_syntax::SyntaxClauseOutput],
    match_type: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> Type {
    let expanded = expand_type_aliases(match_type, aliases);
    let mut remaining = as_exhaustive_union_variants(&expanded);
    let patterns = prior_clauses
        .iter()
        .filter(|clause| clause.guard.is_none())
        .filter_map(|clause| clause.patterns.first())
        .collect::<Vec<_>>();

    if !list_variant_is_fully_covered(&patterns) {
        return match_type.clone();
    }

    remaining.retain(|variant| !matches!(variant, Type::List(_)));

    if remaining.is_empty() {
        match_type.clone()
    } else {
        normalize_union(remaining)
    }
}

/// Reports whether prior patterns cover both finite list shapes.
///
/// Inputs:
/// - `patterns`: preceding unguarded case patterns.
///
/// Output:
/// - `true` when one pattern covers `[]` and another covers every non-empty
///   list.
///
/// Transformation:
/// - Distinguishes exact empty-list patterns from irrefutable cons patterns so
///   either shape alone cannot incorrectly eliminate the complete list type.
fn list_variant_is_fully_covered(patterns: &[&SyntaxPatternOutput]) -> bool {
    let covers_empty = patterns.iter().any(|pattern| {
        matches!(pattern.kind, SyntaxPatternKind::List) && pattern.children.is_empty()
    });
    let covers_non_empty = patterns.iter().any(|pattern| {
        matches!(pattern.kind, SyntaxPatternKind::ListCons)
            && pattern.children.len() == 2
            && pattern.children.iter().all(pattern_is_irrefutable)
    });
    covers_empty && covers_non_empty
}

/// Reports whether a syntax pattern accepts every value of its input type.
///
/// Inputs:
/// - `pattern`: pattern nested inside a structural pattern.
///
/// Output:
/// - `true` for binding and wildcard forms that impose no value constraint.
///
/// Transformation:
/// - Classifies only unconstrained leaf patterns as irrefutable; literals and
///   nested structural patterns remain refutable.
fn pattern_is_irrefutable(pattern: &SyntaxPatternOutput) -> bool {
    matches!(
        pattern.kind,
        SyntaxPatternKind::Wildcard
            | SyntaxPatternKind::Ignore
            | SyntaxPatternKind::Placeholder
            | SyntaxPatternKind::Var
    )
}

/// Requires a clause guard expression to infer as Bool.
///
/// Inputs:
/// - `guard`: syntax-output guard expression.
/// - `label`: diagnostic context such as `case guard`.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - None; appends a diagnostic when the guard is not Boolean.
///
/// Transformation:
/// - Infers the guard under already-bound pattern locals and unifies it with
///   `Bool` so clause selection cannot depend on truthy/non-Boolean values.
fn check_clause_guard_type(
    guard: &SyntaxExprOutput,
    label: &str,
    locals: &mut HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) {
    let before = errors.len();
    let guard_type = infer_syntax_expr(guard, locals, ctx, subst, errors);
    if let Err(message) = unify(&Type::Bool, &guard_type, subst) {
        errors.push(format!("{label} {message}"));
    } else if before == errors.len() {
        refine_by_syntax_guard(guard, locals, ctx.aliases, subst);
    }
}

/// Checks whether a case expression covers every finite union variant.
///
/// Inputs:
/// - `expr`: case expression clauses.
/// - `match_type`: type used for pattern validation.
/// - `ctx`: alias environment used to expand union variants.
/// - `errors`: typecheck error sink.
///
/// Output:
/// - No return value; pushes a hard typecheck error for non-exhaustive cases.
///
/// Transformation:
/// - Treats unguarded wildcard/variable patterns as exhaustive, subtracts
///   unguarded covered variants from finite unions, and ignores guarded
///   clauses for coverage because guards can reject at runtime.
fn check_case_exhaustiveness(
    expr: &SyntaxExprOutput,
    match_type: &Type,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
) {
    check_clauses_exhaustiveness(&expr.clauses, match_type, ctx, errors, expr, None);
}

fn check_clauses_exhaustiveness(
    clauses: &[crate::terlan_syntax::SyntaxClauseOutput],
    match_type: &Type,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
    expr: &SyntaxExprOutput,
    binding_index: Option<usize>,
) {
    let mut patterns = clauses
        .iter()
        .filter_map(|clause| {
            clause.patterns.first().map(|pattern| {
                let mut resolved = pattern.clone();
                resolve_coverage_pattern(&mut resolved, ctx);
                (resolved, clause.guard.is_some())
            })
        })
        .collect::<Vec<_>>();
    let finite = valued_coverage::domain(match_type, &mut patterns, ctx);
    let analysis = coverage_observations::analyze_case(
        finite.as_ref().unwrap_or(match_type),
        &patterns,
        ctx.aliases,
    );
    coverage_observations::record(
        if binding_index.is_some() {
            "let_else"
        } else {
            "case"
        },
        expr.span.into(),
        binding_index,
        Some(expr),
        match_type,
        &analysis,
    );
    if let Some((_, message)) = &analysis.error {
        errors.push(message.clone());
        return;
    }
    if analysis.exhaustive == Some(false) {
        if analysis.reason == Some("map_requires_catch_all") {
            errors.push("non-exhaustive case expression: a Map may lack the requested keys; add an unguarded catch-all arm".to_string());
            return;
        }
        if analysis.reason == Some("open_scalar_requires_catch_all") {
            errors.push(
                "non-exhaustive case expression: an open scalar type requires an unguarded catch-all arm (`_ -> ...` or `other -> ...`)".to_string(),
            );
            return;
        }
        errors.push(format!(
            "non-exhaustive case expression\nmissing:\n  {}",
            analysis
                .remaining
                .iter()
                .map(|variant| pretty_case_missing_variant(variant, ctx.aliases))
                .collect::<Vec<_>>()
                .join("\n  ")
        ));
    }
}

/// Renders a missing case variant using source-facing alias names when possible.
fn pretty_case_missing_variant(variant: &Type, aliases: &HashMap<String, TypeAlias>) -> String {
    let expanded_variant = expand_type_aliases(variant, aliases);
    let mut matching_aliases = aliases
        .iter()
        .filter_map(|(name, alias)| {
            if !alias.params.is_empty() {
                return None;
            }
            let expanded_alias = expand_type_aliases(&alias.body, aliases);
            if expanded_alias == expanded_variant {
                Some(name.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    matching_aliases.sort();
    matching_aliases
        .into_iter()
        .next()
        .unwrap_or_else(|| pretty_type(variant))
}

/// Applies inferred type substitutions to local bindings.
///
/// Inputs:
/// - `locals`: local binding table for the current branch.
/// - `subst`: active type-variable substitution map.
///
/// Output:
/// - Mutated local binding table with substituted types.
///
/// Transformation:
/// - Rewrites each local type through the current unification substitution.
fn apply_subst_to_locals(locals: &mut HashMap<String, Type>, subst: &HashMap<TypeVarId, Type>) {
    for value in locals.values_mut() {
        *value = apply_subst(value, subst);
    }
}

/// Widens a concrete constructor scrutinee to a compatible visible union alias.
///
/// Inputs:
/// - `scrutinee_type`: inferred type of the matched expression.
/// - `expr`: case expression containing branch patterns.
/// - `ctx`: active expression inference context with visible aliases and
///   constructor-pattern metadata.
/// - `subst`: active type-variable substitution.
///
/// Output:
/// - A named union-alias type when every branch pattern is valid against that
///   alias and the scrutinee can inhabit one of its variants.
/// - `None` when no visible union alias is a better match or the scrutinee is
///   already a union with established type-variable substitutions.
///
/// Transformation:
/// - Tries visible non-opaque union aliases as supertypes of the scrutinee,
///   infers alias type arguments by unifying the expanded alias body with the
///   concrete non-union scrutinee, then validates all case patterns against the
///   named alias. This lets `case Some(value) { Some(x) -> ...; None -> ... }`
///   typecheck as `Option[T]` without making `Some[T]` itself equal to
///   `Option[T]` in ordinary expression inference. Existing union scrutinees
///   are left unchanged so payload variables such as `Result[A, E]` keep their
///   original `A`/`E` bindings.
fn widen_case_scrutinee_type_for_patterns(
    scrutinee_type: &Type,
    expr: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Type> {
    if !case_has_constructor_pattern(expr) {
        return None;
    }
    if matches!(scrutinee_type, Type::Dynamic | Type::Term | Type::Union(_)) {
        return None;
    }
    if matches!(
        expand_type_aliases(scrutinee_type, ctx.aliases),
        Type::Union(_)
    ) {
        return None;
    }

    // A compatible union elsewhere in the interface graph must not widen an
    // already valid match and invent variants outside the scrutinee's type.
    if case_patterns_accept_type(expr, scrutinee_type, ctx, subst) {
        return None;
    }

    let mut visible_aliases = ctx.aliases.iter().collect::<Vec<_>>();
    visible_aliases.sort_by_key(|(left, _)| *left);

    for (alias_name, alias) in visible_aliases {
        if alias.is_opaque {
            continue;
        }
        let fresh_start = ctx.fresh_start(next_constructor_type_var(
            std::slice::from_ref(scrutinee_type),
            subst,
        ));
        let fresh_params = alias
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| (*param, Type::Var(fresh_start + index as TypeVarId)))
            .collect::<HashMap<_, _>>();
        let fresh_body = substitute_type_vars(&alias.body, &fresh_params);
        let expanded_body = expand_type_aliases(&fresh_body, ctx.aliases);
        if !matches!(expanded_body, Type::Union(_)) {
            continue;
        }
        if !case_patterns_match_alias_variants(expr, &expanded_body, ctx) {
            continue;
        }

        let mut trial_subst = subst.clone();
        if !type_inhabits_union_alias(&expanded_body, scrutinee_type, &mut trial_subst) {
            continue;
        }

        let candidate = Type::Named {
            module: None,
            name: alias_name.clone(),
            args: alias
                .params
                .iter()
                .filter_map(|param| fresh_params.get(param))
                .map(|param| apply_subst(param, &trial_subst))
                .collect(),
        };

        if case_patterns_accept_type(expr, &candidate, ctx, &trial_subst) {
            ctx.reserve_fresh_types([&candidate]);
            return Some(candidate);
        }
    }

    None
}

/// Returns whether a case branch needs constructor union-alias widening.
///
/// Only constructor patterns provide evidence that a concrete constructor
/// scrutinee should be widened to its visible union alias. Lists, tuples, maps,
/// and literals already carry their complete structural type; probing those
/// shapes against an unrelated generic union such as `T0 | T1 | T2` invents
/// phantom variants and false exhaustiveness errors.
fn case_has_constructor_pattern(expr: &SyntaxExprOutput) -> bool {
    expr.clauses.iter().any(|clause| {
        clause
            .patterns
            .first()
            .is_some_and(pattern_contains_constructor)
    })
}

/// Reports whether a pattern or aliased child is a named constructor pattern.
fn pattern_contains_constructor(pattern: &SyntaxPatternOutput) -> bool {
    matches!(pattern.kind, SyntaxPatternKind::Constructor)
        || (matches!(pattern.kind, SyntaxPatternKind::Alias)
            && pattern.children.iter().any(pattern_contains_constructor))
}

/// Rejects union candidates whose structural variants do not represent the
/// constructor patterns written by the case expression.
fn case_patterns_match_alias_variants(
    expr: &SyntaxExprOutput,
    expanded_alias_body: &Type,
    ctx: &ExprInferContext<'_>,
) -> bool {
    let Type::Union(variants) = expanded_alias_body else {
        return false;
    };
    expr.clauses.iter().all(|clause| {
        let Some(pattern) = clause.patterns.first() else {
            return true;
        };
        let mut coverage_pattern = pattern.clone();
        resolve_coverage_pattern(&mut coverage_pattern, ctx);
        !matches!(pattern.kind, SyntaxPatternKind::Constructor)
            || variants.iter().any(|variant| {
                syntax_pattern_subsumes_variant(&coverage_pattern, variant, ctx.aliases)
            })
    })
}

/// Returns whether a concrete type can inhabit an expanded union alias.
///
/// Inputs:
/// - `expanded_alias_body`: expanded candidate alias body.
/// - `scrutinee_type`: inferred concrete scrutinee type.
/// - `subst`: mutable type-variable substitution.
///
/// Output:
/// - `true` when the scrutinee matches one union variant.
/// - `false` for non-unions or incompatible variants.
///
/// Transformation:
/// - Tries each union variant independently and commits only the substitution
///   from the successful variant. This is intentionally narrower than general
///   `unify(Union, T)`, which checks whole-union equality in some paths.
fn type_inhabits_union_alias(
    expanded_alias_body: &Type,
    scrutinee_type: &Type,
    subst: &mut HashMap<TypeVarId, Type>,
) -> bool {
    let Type::Union(variants) = expanded_alias_body else {
        return false;
    };

    for variant in variants {
        let mut trial_subst = subst.clone();
        if let Ok(()) = unify(variant, scrutinee_type, &mut trial_subst) {
            *subst = trial_subst;
            return true;
        }
    }

    false
}

/// Returns whether every branch pattern can match an expected type.
///
/// Inputs:
/// - `expr`: case expression carrying branch patterns.
/// - `expected`: candidate match type.
/// - `ctx`: expression inference context used for constructor-pattern lookup.
/// - `subst`: substitution inferred while selecting the candidate type.
///
/// Output:
/// - `true` when all branch patterns validate against `expected`.
/// - `false` when any branch pattern is incompatible.
///
/// Transformation:
/// - Runs pattern checking in cloned locals/substitution state so candidate
///   alias probing cannot leak bindings or substitutions into the actual case
///   branch inference pass.
fn case_patterns_accept_type(
    expr: &SyntaxExprOutput,
    expected: &Type,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    expr.clauses.iter().all(|clause| {
        let Some(pattern) = clause.patterns.first() else {
            return true;
        };
        let mut locals = HashMap::new();
        let mut trial_subst = subst.clone();
        check_syntax_pattern(
            pattern,
            expected,
            ctx.aliases,
            Some(ctx),
            &mut locals,
            &mut trial_subst,
        )
        .is_ok()
    })
}

/// Infers a try expression.
///
/// Inputs:
/// - `expr`: syntax-output try expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Union of try body, catch body, and after body types.
///
/// Transformation:
/// - Infers the body and each catch/after clause in scoped environments while
///   preserving recoverable diagnostics.
pub(super) fn infer_syntax_try_expr(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let protected_type = expr
        .children
        .first()
        .map(|body| {
            infer_syntax_expr_in_context(
                body,
                expected.filter(|_| expr.clauses.is_empty()),
                locals,
                ctx,
                subst,
                errors,
            )
        })
        .unwrap_or(Type::Dynamic);
    let mut branches = Vec::new();

    if expr.clauses.is_empty() {
        branches.push(protected_type.clone());
    } else {
        branches.extend(expr.clauses.iter().map(|clause| {
            let mut clause_locals = locals.clone();
            let mut clause_subst = subst.clone();
            if let Some(pattern) = clause.patterns.first() {
                if let Err(message) = check_binding_pattern(
                    pattern,
                    &protected_type,
                    ctx,
                    &mut clause_locals,
                    &mut clause_subst,
                ) {
                    errors.push(message);
                }
            }

            if let Some(guard) = clause.guard.as_ref() {
                check_clause_guard_type(
                    guard,
                    "try guard",
                    &mut clause_locals,
                    ctx,
                    &mut clause_subst,
                    errors,
                );
            }

            let branch_type = infer_syntax_expr_in_context(
                &clause.body,
                expected,
                &clause_locals,
                ctx,
                &mut clause_subst,
                errors,
            );
            super::super::binding_type_observations::record(
                &clause.patterns,
                &clause_locals,
                &clause_subst,
            );
            apply_subst(&branch_type, &clause_subst)
        }));
    }

    branches.extend(expr.catch_clauses.iter().map(|clause| {
        let mut clause_locals = locals.clone();
        let mut clause_subst = subst.clone();
        if let Some(pattern) = clause.patterns.first() {
            if let Err(message) = check_binding_pattern(
                pattern,
                &Type::Dynamic,
                ctx,
                &mut clause_locals,
                &mut clause_subst,
            ) {
                errors.push(message);
            }
        }

        if let Some(guard) = clause.guard.as_ref() {
            check_clause_guard_type(
                guard,
                "catch guard",
                &mut clause_locals,
                ctx,
                &mut clause_subst,
                errors,
            );
        }

        let branch_type = infer_syntax_expr_in_context(
            &clause.body,
            expected,
            &clause_locals,
            ctx,
            &mut clause_subst,
            errors,
        );
        super::super::binding_type_observations::record(
            &clause.patterns,
            &clause_locals,
            &clause_subst,
        );
        apply_subst(&branch_type, &clause_subst)
    }));

    if let Some(after) = expr.try_after.as_ref() {
        let _ = infer_syntax_expr(&after.trigger, locals, ctx, subst, errors);
        let _ = infer_syntax_expr(&after.body, locals, ctx, subst, errors);
    }

    joins::join(expr, branches, ctx, errors)
}

/// Infers an if expression.
///
/// Inputs:
/// - `expr`: syntax-output if expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Union of branch body types.
///
/// Transformation:
/// - Requires boolean-like conditions, refines branch locals through guards,
///   and normalizes branch result types.
pub(super) fn infer_syntax_if_expr(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let branches = expr
        .clauses
        .iter()
        .map(|clause| {
            let mut clause_subst = subst.clone();
            let mut clause_locals = std::borrow::Cow::Borrowed(locals);
            if let Some(condition) = clause.guard.as_ref() {
                let before = errors.len();
                let condition_type =
                    infer_syntax_expr(condition, locals, ctx, &mut clause_subst, errors);
                if let Err(message) = unify(&Type::Bool, &condition_type, &mut clause_subst) {
                    errors.push(message);
                } else if before == errors.len() {
                    clause_locals = guard_scope(condition, locals, ctx, &clause_subst);
                }
            }
            let branch_type = infer_syntax_expr_in_context(
                &clause.body,
                expected,
                &clause_locals,
                ctx,
                &mut clause_subst,
                errors,
            );
            apply_subst(&branch_type, &clause_subst)
        })
        .collect::<Vec<_>>();

    joins::join(expr, branches, ctx, errors)
}

/// A mutable command produces its replacement only when its result is
/// forwarded by another command. Conditions, arguments and intermediate
/// statements still see the public Unit result.
impl ExprInferContext<'_> {
    pub(super) fn command_result(
        &self,
        expr: &SyntaxExprOutput,
        mutable: bool,
        receiver: &Type,
        result: Type,
    ) -> Type {
        if mutable
            && (is_unit_named_type(&result) || is_unit_literal_type(&result))
            && self
                .command_body
                .is_some_and(|body| forwards_result(body, expr))
        {
            receiver.clone()
        } else {
            result
        }
    }
}

fn forwards_result(body: &SyntaxExprOutput, value: &SyntaxExprOutput) -> bool {
    if std::ptr::eq(body, value) {
        return true;
    }
    let forwards = |child: &SyntaxExprOutput| forwards_result(child, value);
    match body.kind {
        SyntaxExprKind::Let | SyntaxExprKind::Sequence => {
            body.children.last().is_some_and(forwards)
                || body.clauses.iter().any(|arm| forwards(&arm.body))
        }
        SyntaxExprKind::Case | SyntaxExprKind::If | SyntaxExprKind::Try => {
            (body.kind == SyntaxExprKind::Try
                && body.clauses.is_empty()
                && body.children.first().is_some_and(forwards))
                || body
                    .clauses
                    .iter()
                    .chain(&body.catch_clauses)
                    .any(|arm| forwards(&arm.body))
        }
        _ => false,
    }
}
