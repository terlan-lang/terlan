use super::*;

/// Infers a list comprehension expression.
///
/// Inputs:
/// - `expr`: syntax-output list comprehension.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - List type containing the inferred yielded element type.
///
/// Transformation:
/// - Infers the source iterable, binds generator pattern locals, checks the
///   optional guard, and infers the yielded expression in item scope.
pub(crate) fn infer_syntax_list_comprehension(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let mut item_locals = locals.clone();
    let mut item_subst = subst.clone();
    for (index, (pattern, source)) in expr
        .patterns
        .iter()
        .zip(expr.children.iter().skip(1))
        .enumerate()
    {
        let mut later_bindings = HashSet::new();
        for later_pattern in expr.patterns.iter().skip(index + 1) {
            collect_pattern_bindings(later_pattern, &mut later_bindings);
        }
        if let Some(name) = expression_references_later_binding(source, &later_bindings) {
            errors.push(format!(
                "list comprehension source references later generator binding `{name}`"
            ));
        }
        let before = errors.len();
        let source_type = infer_syntax_expr(source, &item_locals, ctx, &mut item_subst, errors);
        let element_type = comprehension_element_type(
            source,
            &apply_subst(&source_type, &item_subst),
            ctx,
            errors,
        );
        let element_type = binding_input(
            element_type,
            errors.len() > before,
            &item_locals,
            ctx,
            &item_subst,
        );
        if let Err(message) = check_binding_pattern(
            pattern,
            &element_type,
            ctx,
            &mut item_locals,
            &mut item_subst,
        ) {
            errors.push(message);
        }
    }
    let mut lift_constructor: Option<Type> = None;
    for guard in expr.children.iter().skip(expr.patterns.len() + 1) {
        let before = errors.len();
        let guard_type = infer_syntax_expr(guard, &item_locals, ctx, &mut item_subst, errors);
        let mut bool_subst = item_subst.clone();
        if unify(&Type::Bool, &guard_type, &mut bool_subst).is_ok() {
            super::check_clause_guard_purity(
                guard,
                "list comprehension filter",
                &item_locals,
                ctx,
                &item_subst,
                errors,
            );
            item_subst = bool_subst;
            if before == errors.len() {
                refine_by_syntax_guard(guard, &mut item_locals, ctx.aliases, &item_subst);
            }
        } else if is_completed_comprehension_guard_result(&guard_type, ctx.aliases) {
            super::check_clause_guard_purity(
                guard,
                "list comprehension filter",
                &item_locals,
                ctx,
                &item_subst,
                errors,
            );
        } else {
            match comprehension_guard_lift_constructor(&guard_type, ctx) {
                Ok(constructor) => {
                    if let Some(existing) = &lift_constructor {
                        if existing != &constructor {
                            errors.push(format!(
                                "list comprehension guards declare conflicting lift containers `{}` and `{}`",
                                pretty_type(existing),
                                pretty_type(&constructor)
                            ));
                        }
                    } else {
                        lift_constructor = Some(constructor);
                    }
                }
                Err(message) => errors.push(message),
            }
        }
    }
    let Some(item) = expr.children.first() else {
        errors.push("list comprehension requires a yielded value".into());
        return Type::Dynamic;
    };
    let item_type = infer_syntax_expr(item, &item_locals, ctx, &mut item_subst, errors);

    super::super::super::binding_type_observations::record(
        &expr.patterns,
        &item_locals,
        &item_subst,
    );
    let list_type = Type::List(Box::new(apply_subst(&item_type, &item_subst)));
    let Some(constructor) = lift_constructor else {
        return list_type;
    };
    let Some(result) = apply_comprehension_lift_constructor(&constructor, list_type) else {
        errors.push(format!(
            "list comprehension GuardResult declares unregistered lift container `{}`",
            pretty_type(&constructor)
        ));
        return Type::Dynamic;
    };
    crate::terlan_typeck::checked_receiver_calls::record_lift(expr, constructor, ctx);
    result
}

/// Resolves the unique `GuardResult[Result, Container]` implementation.
fn comprehension_guard_lift_constructor(
    guard_type: &Type,
    ctx: &ExprInferContext<'_>,
) -> Result<Type, String> {
    let mut matches = Vec::new();
    for (name, candidates) in ctx.trait_bound_impl_type_args {
        let owner = trait_identity(name, ctx);
        if owner.rsplit('.').next() != Some("GuardResult") {
            continue;
        }
        for args in candidates {
            let Some((container, _)) = project_item(args, guard_type, ctx) else {
                continue;
            };
            let candidate = (owner.clone(), container);
            if !matches.contains(&candidate) {
                matches.push(candidate);
            }
        }
    }
    match matches.as_slice() {
        [(_, container)] => Ok(container.clone()),
        [] => Err(format!(
            "list comprehension filter type `{}` does not implement GuardResult",
            pretty_type(guard_type)
        )),
        _ => Err(format!(
            "list comprehension filter type `{}` has ambiguous GuardResult lift containers",
            pretty_type(guard_type)
        )),
    }
}

/// Applies a declared unary lift container to the completed list result.
fn apply_comprehension_lift_constructor(constructor: &Type, result: Type) -> Option<Type> {
    match constructor {
        Type::Named { module, name, args } if args.is_empty() => Some(Type::Named {
            module: module.clone(),
            name: name.clone(),
            args: vec![result],
        }),
        Type::Var(constructor) => Some(Type::Apply {
            constructor: *constructor,
            args: vec![result],
        }),
        _ => None,
    }
}

/// Returns whether a filter result is the completed core GuardResult shape.
fn is_completed_comprehension_guard_result(
    guard_type: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> bool {
    matches!(
        expand_type_aliases(guard_type, aliases),
        Type::Tuple(items)
            if matches!(items.as_slice(), [Type::LiteralAtom(tag), Type::Bool] if tag == COMPLETED_GUARD_RESULT_TAG)
    )
}

/// Adds every name introduced by a pattern to the binding set.
pub(super) fn collect_pattern_bindings(
    pattern: &SyntaxPatternOutput,
    bindings: &mut HashSet<String>,
) {
    if matches!(
        pattern.kind,
        SyntaxPatternKind::Var | SyntaxPatternKind::Alias | SyntaxPatternKind::StringCapture
    ) {
        if let Some(name) = &pattern.text {
            bindings.insert(name.clone());
        }
    }
    for child in &pattern.children {
        collect_pattern_bindings(child, bindings);
    }
    for field in &pattern.fields {
        collect_pattern_bindings(&field.value, bindings);
    }
}

/// Finds a generator binding referenced before its declaration.
fn expression_references_later_binding(
    expr: &SyntaxExprOutput,
    later_bindings: &HashSet<String>,
) -> Option<String> {
    expression_references_later_binding_with_bound(expr, later_bindings, &HashSet::new())
}

/// Finds forward references while respecting bindings introduced by nested forms.
fn expression_references_later_binding_with_bound(
    expr: &SyntaxExprOutput,
    later_bindings: &HashSet<String>,
    bound: &HashSet<String>,
) -> Option<String> {
    if expr.kind == SyntaxExprKind::Let {
        let mut let_bound = bound.clone();
        for (index, (pattern, value)) in expr.patterns.iter().zip(&expr.children).enumerate() {
            if let Some(name) =
                expression_references_later_binding_with_bound(value, later_bindings, &let_bound)
            {
                return Some(name);
            }
            collect_pattern_bindings(pattern, &mut let_bound);
            if let Some(name) = expr
                .let_guards
                .get(index)
                .and_then(Option::as_deref)
                .and_then(|guard| {
                    expression_references_later_binding_with_bound(
                        guard,
                        later_bindings,
                        &let_bound,
                    )
                })
            {
                return Some(name);
            }
        }
        return expr
            .clauses
            .iter()
            .find_map(|clause| clause_references_later_binding(clause, later_bindings, bound))
            .or_else(|| {
                expr.children.get(expr.patterns.len()).and_then(|body| {
                    expression_references_later_binding_with_bound(body, later_bindings, &let_bound)
                })
            });
    }
    if expr.kind == SyntaxExprKind::ListComprehension {
        let mut comprehension_bound = bound.clone();
        for (pattern, source) in expr.patterns.iter().zip(expr.children.iter().skip(1)) {
            if let Some(name) = expression_references_later_binding_with_bound(
                source,
                later_bindings,
                &comprehension_bound,
            ) {
                return Some(name);
            }
            collect_pattern_bindings(pattern, &mut comprehension_bound);
        }
        return expr
            .children
            .get(expr.patterns.len() + 1)
            .and_then(|guard| {
                expression_references_later_binding_with_bound(
                    guard,
                    later_bindings,
                    &comprehension_bound,
                )
            })
            .or_else(|| {
                expr.children.first().and_then(|yielded| {
                    expression_references_later_binding_with_bound(
                        yielded,
                        later_bindings,
                        &comprehension_bound,
                    )
                })
            });
    }
    if expr.kind == SyntaxExprKind::Var {
        if let Some(name) = expr
            .text
            .as_ref()
            .filter(|name| later_bindings.contains(*name) && !bound.contains(*name))
        {
            return Some(name.clone());
        }
    }
    expr.children
        .iter()
        .find_map(|child| {
            expression_references_later_binding_with_bound(child, later_bindings, bound)
        })
        .or_else(|| {
            expr.let_guards.iter().find_map(|guard| {
                guard.as_deref().and_then(|guard| {
                    expression_references_later_binding_with_bound(guard, later_bindings, bound)
                })
            })
        })
        .or_else(|| {
            expr.fields.iter().find_map(|field| {
                expression_references_later_binding_with_bound(&field.value, later_bindings, bound)
            })
        })
        .or_else(|| {
            expr.clauses
                .iter()
                .find_map(|clause| clause_references_later_binding(clause, later_bindings, bound))
        })
        .or_else(|| {
            expr.catch_clauses
                .iter()
                .find_map(|clause| clause_references_later_binding(clause, later_bindings, bound))
        })
        .or_else(|| {
            expr.try_after.as_ref().and_then(|after| {
                expression_references_later_binding_with_bound(
                    &after.trigger,
                    later_bindings,
                    bound,
                )
                .or_else(|| {
                    expression_references_later_binding_with_bound(
                        &after.body,
                        later_bindings,
                        bound,
                    )
                })
            })
        })
}

/// Finds forward references in one guarded clause with pattern-local bindings.
pub(super) fn clause_references_later_binding(
    clause: &crate::terlan_syntax::SyntaxClauseOutput,
    later_bindings: &HashSet<String>,
    bound: &HashSet<String>,
) -> Option<String> {
    let mut clause_bound = bound.clone();
    for pattern in &clause.patterns {
        collect_pattern_bindings(pattern, &mut clause_bound);
    }
    clause
        .guard
        .as_deref()
        .and_then(|guard| {
            expression_references_later_binding_with_bound(guard, later_bindings, &clause_bound)
        })
        .or_else(|| {
            expression_references_later_binding_with_bound(
                &clause.body,
                later_bindings,
                &clause_bound,
            )
        })
}

/// Resolves the item type yielded by one list-comprehension source.
fn comprehension_element_type(
    source: &SyntaxExprOutput,
    source_type: &Type,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
) -> Type {
    let expanded = expand_type_aliases(source_type, ctx.aliases);
    if let Some(element) = crate::compiler::typeck::type_system::portable_list_element(&expanded) {
        return element.clone();
    }
    if matches!(&expanded, Type::Named {module: Some(module),name,args}
        if module == "std.range.Range" && name == "Range" && args.is_empty())
    {
        return Type::Int;
    }
    let reject = |errors: &mut Vec<String>, message: String| {
        errors.push(spanned_expression_error(source.span.into(), message));
        Type::Dynamic
    };
    let result = iterable_item(&expanded, ctx);
    let (owner, item) = match result {
        Ok(Some(found)) => found,
        Err(message) => return reject(errors, message),
        Ok(None) => {
            return reject(
                errors,
                format!(
                    "list comprehension source must be List or Iterable, found {}",
                    pretty_type(&expanded)
                ),
            )
        }
    };
    // A generic source has no collection opcode yet. Lower its declared
    // iterator through the same trait dispatch as an explicit receiver.
    let builtin = matches!(&expanded, Type::Named {module,name,..}
        if matches!((module.as_deref(), name.as_str()),
            (None | Some("std.collections" | "std.collections.Set"), "Set")
            | (None | Some("std.collections" | "std.collections.Map"), "Map")));
    if !builtin && owner == "std.collections.Iterable" {
        crate::terlan_typeck::checked_receiver_calls::record_iterator(source, item.clone(), ctx);
    }
    item
}

/// A bound belongs to its exact receiver. Implementation binders instead
/// belong to the provider and must be fresh before matching its owner.
fn iterable_item(source: &Type, ctx: &ExprInferContext) -> Result<Option<(String, Type)>, String> {
    let selected = unique_bound_method(
        "iterator",
        ctx.current_bounds,
        ctx,
        &HashMap::new(),
        |bound| {
            let owner = trait_identity(&bound.trait_name, ctx);
            let [receiver, item] = bound.trait_args.as_slice() else {
                return None;
            };
            (owner.rsplit('.').next() == Some("Iterable")
                && expand_type_aliases(receiver, ctx.aliases) == *source)
                .then(|| (owner, item.clone()))
        },
    )?;
    if let Some((_, result)) = selected {
        return Ok(Some(result));
    }
    if matches!(source, Type::Var(_) | Type::Dynamic | Type::Term) {
        return Ok(None);
    }
    let mut matched = None;
    for (name, candidates) in ctx.trait_bound_impl_type_args {
        let owner = trait_identity(name, ctx);
        if owner.rsplit('.').next() != Some("Iterable") {
            continue;
        }
        for args in candidates {
            let Some((item, matched_source)) = project_item(args, source, ctx) else {
                continue;
            };
            // Iteration must follow from the source itself. Never infer a
            // collection type merely because it has an iterator.
            if matched_source != *source {
                continue;
            }
            let candidate = (owner.clone(), item);
            if matched.as_ref().is_some_and(|prior| prior != &candidate) {
                return Err(format!(
                    "ambiguous Iterable.iterator implementation for {}",
                    pretty_type(source)
                ));
            }
            matched = Some(candidate);
        }
    }
    Ok(matched)
}

/// Match a fresh provider without narrowing declared parameters. A guard
/// may constrain a fresh result (for example the output of Effect.fail),
/// while an iterator must additionally preserve its entire input type.
fn project_item(args: &[Type], source: &Type, ctx: &ExprInferContext) -> Option<(Type, Type)> {
    let [receiver, item] = args else {
        return None;
    };
    let first = ctx.fresh_start(next_function_type_var(
        std::slice::from_ref(source),
        &HashMap::new(),
    ));
    let mut next = first;
    let mut remap = HashMap::new();
    let receiver = remap_type_var_id(receiver, &mut next, &mut remap);
    let item = remap_type_var_id(item, &mut next, &mut remap);
    let mut subst = HashMap::new();
    if unify(&receiver, source, &mut subst).is_err() {
        subst.clear();
        unify(
            &expand_type_aliases(&receiver, ctx.aliases),
            &expand_type_aliases(source, ctx.aliases),
            &mut subst,
        )
        .ok()?;
    }
    check_parameter_independence(ctx.rigid_type_parameters, &subst).ok()?;
    let item = apply_subst(&item, &subst);
    max_type_var(&item)
        .is_none_or(|id| id < first)
        .then(|| (item, apply_subst(source, &subst)))
}

/// Infers a syntax-output let expression.
///
/// Inputs:
/// - `expr`: syntax-output let node with binding patterns in `patterns`,
///   binding values in `children`, and a required final body child.
/// - `locals`: local type environment visible before the let expression.
/// - `ctx`, `subst`, `errors`: inference context, substitution state, and
///   diagnostics accumulator.
///
/// Output:
/// - Inferred explicit body type.
///
/// Transformation:
/// - Infers binding values left-to-right, type-checks each pattern against its
///   value, and extends a scoped local environment after each binding. The
///   caller's `locals` map is not mutated.
pub(crate) fn infer_syntax_let_expr(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    if expr.patterns.is_empty() || expr.children.len() != expr.patterns.len() + 1 {
        errors.push("malformed let expression".to_string());
        return Type::Dynamic;
    }

    let mut scoped = locals.clone();
    let mut binding_types = Vec::with_capacity(expr.patterns.len());
    for (index, (pattern, value)) in expr.patterns.iter().zip(expr.children.iter()).enumerate() {
        let before = errors.len();
        let value_type = infer_syntax_expr(value, &scoped, ctx, subst, errors);
        let value_type = binding_input(value_type, errors.len() > before, &scoped, ctx, subst);
        let binding_type = apply_subst(&value_type, subst);
        binding_types.push(binding_type.clone());
        if let Err(message) = check_binding_pattern(pattern, &binding_type, ctx, &mut scoped, subst)
        {
            errors.push(message);
        }
        if let Some(guard) = expr.let_guards.get(index).and_then(Option::as_deref) {
            check_clause_guard_purity(guard, "let success guard", &scoped, ctx, subst, errors);
            check_clause_guard_type(guard, "let success guard", &mut scoped, ctx, subst, errors);
            apply_subst_to_locals(&mut scoped, subst);
        }
    }

    let success_type = infer_syntax_expr_in_context(
        &expr.children[expr.patterns.len()],
        expected,
        &scoped,
        ctx,
        subst,
        errors,
    );
    super::super::super::binding_type_observations::record(&expr.patterns, &scoped, subst);
    if expr.clauses.is_empty() {
        return success_type;
    }
    if expr.patterns.iter().enumerate().all(|(index, pattern)| {
        pattern.kind == SyntaxPatternKind::Wildcard
            && expr
                .let_guards
                .get(index)
                .and_then(Option::as_deref)
                .is_none()
    }) {
        // `_ <- value; body` is exhaustive sequencing. Its synthesized
        // propagation branch is unreachable and must not widen the body type.
        return success_type;
    }

    infer_syntax_let_else(
        expr,
        locals,
        ctx,
        subst,
        errors,
        (success_type, binding_types),
        expected,
    )
}
