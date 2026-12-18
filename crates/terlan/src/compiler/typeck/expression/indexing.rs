use super::*;

/// Preserve each fixed position's checked type before trying nominal IndexGet.
/// Arrays have a common element type, but heterogeneous tuples need an
/// exact position. A missing projection is never evidence for a result type.
pub(super) fn infer_syntax_index(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let [target, index] = expr.children.as_slice() else {
        errors.push("index read requires a target and an index".to_string());
        return Type::Dynamic;
    };
    let target = infer_syntax_expr(target, locals, ctx, subst, errors);
    let key_expr = index;
    let index = infer_syntax_expr(index, locals, ctx, subst, errors);
    let resolved = expand_type_aliases(&apply_subst(&target, subst), ctx.aliases);
    let key = expand_type_aliases(&apply_subst(&index, subst), ctx.aliases);
    let length = match &resolved {
        Type::Tuple(items) => Some(items.len()),
        Type::Array {
            size: types::ArraySize::Known(n),
            ..
        } => Some(*n),
        _ => None,
    };
    let position = match &key {
        Type::LiteralInt(n) => Some(*n),
        Type::Int
            if length.is_some()
                && matches!(
                    key_expr.kind,
                    SyntaxExprKind::BinaryOp | SyntaxExprKind::UnaryOp
                ) =>
        {
            core_expr_lowering::core_expr_from_syntax(key_expr)
                .as_ref()
                .and_then(core_expr_lowering::constant_index)
        }
        _ => None,
    };
    if let (Some(length), Some(position)) = (length, position) {
        if let Some(slot) = usize::try_from(position).ok().filter(|slot| *slot < length) {
            if let Type::Tuple(items) = &resolved {
                return items[slot].clone();
            }
        } else {
            errors.push(format!(
                "index {position} is out of bounds for {}\nvalid indices: 0..{}",
                pretty_type(&resolved),
                length.saturating_sub(1)
            ));
            return Type::Dynamic;
        }
    }
    let element = match &resolved {
        Type::Array { elem, .. } => Some(elem.as_ref()),
        other => portable_list_element(other),
    };
    if let Some(elem) = element {
        if let Err(message) = unify(&Type::Int, &key, subst) {
            errors.push(message);
        }
        return elem.clone();
    }
    infer_index_get_trait_call(&target, &index, ctx, subst, errors).unwrap_or_else(|| {
        errors.push(format!(
            "no IndexGet.get_at implementation for [{}, {}]",
            pretty_type(&resolved),
            pretty_type(&key)
        ));
        Type::Dynamic
    })
}

/// Infers bracket assignment through `IndexSet`.
///
/// Inputs:
/// - `expr`: syntax-output `IndexAssign` node with collection, index, and value
///   children.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Unit` when a visible `IndexSet.set_at(collection, index, value)`
///   implementation matches.
/// - `Dynamic` when the node shape is malformed or no matching implementation
///   can be found.
///
/// Transformation:
/// - Treats `collection[index] = value` as assignment syntax backed by the
///   same trait system as explicit calls. Successful assignment expressions
///   have `Unit` type; later lowering decides how mutable receiver rebinding is
///   represented for the selected target.
pub(super) fn infer_syntax_index_assign(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    if !matches!(expr.kind, SyntaxExprKind::IndexAssign) || expr.children.len() != 3 {
        errors.push("malformed indexed assignment expression".to_string());
        return Type::Dynamic;
    }

    let collection_type = infer_syntax_expr(&expr.children[0], locals, ctx, subst, errors);
    let index_type = infer_syntax_expr(&expr.children[1], locals, ctx, subst, errors);
    let value_type = infer_syntax_expr(&expr.children[2], locals, ctx, subst, errors);

    match infer_index_set_trait_call(
        &collection_type,
        &index_type,
        &value_type,
        ctx,
        subst,
        errors,
    ) {
        Some(return_type) => {
            if !is_unit_named_type(&return_type) && !is_unit_literal_type(&return_type) {
                errors.push(format!(
                    "IndexSet.set_at must return Unit, found {}",
                    pretty_type(&return_type)
                ));
            }
            Type::Named {
                module: None,
                name: "Unit".to_string(),
                args: Vec::new(),
            }
        }
        None => {
            errors.push(format!(
                "cannot find IndexSet.set_at implementation for [{}, {}, {}]",
                pretty_type(&collection_type),
                pretty_type(&index_type),
                pretty_type(&value_type)
            ));
            Type::Dynamic
        }
    }
}

/// Infers non-array bracket reads through `IndexGet`.
///
/// Inputs:
/// - `target_type`: inferred type of the expression before `[index]`.
/// - `index_type`: inferred type of the bracket index expression.
/// - `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(return_type)` when exactly one visible `IndexGet.get_at` candidate
///   matches `(target_type, index_type)`.
/// - `None` when no visible `IndexGet` trait or impl applies.
///
/// Transformation:
/// - Treats `collection[index]` as a compiler-owned shorthand for an
///   `IndexGet.get_at(collection, index)` trait call. The parser remains
///   collection-agnostic while typechecking uses the same conformance metadata
///   as explicit trait method calls.
fn infer_index_get_trait_call(
    target_type: &Type,
    index_type: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let arg_types = vec![
        apply_subst(target_type, subst),
        apply_subst(index_type, subst),
    ];
    if matches!(arg_types[0], Type::Dynamic) {
        return Some(Type::Dynamic);
    }
    let mut selected = None::<(Type, HashMap<TypeVarId, Type>)>;
    let mut matches = 0usize;

    for ((trait_name, method_name), impls) in ctx.trait_method_calls {
        if method_name != "get_at" || !is_index_get_trait_name(trait_name) {
            continue;
        }
        if trait_name.contains('.')
            && ctx.imported_traits.values().any(|imported| {
                crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
                    == *trait_name
            })
        {
            continue;
        }

        if let Some(return_type) = infer_trait_method_call_from_current_bounds(
            trait_name,
            method_name,
            &arg_types,
            ctx,
            subst,
        ) {
            return Some(return_type);
        }

        for impl_candidate in impls {
            if !trait_method_candidate_matches_call(impl_candidate, &arg_types, ctx, subst) {
                continue;
            }

            let mut trial_subst = subst.clone();
            if let Ok(return_type) = infer_function_with_bounds(
                &impl_candidate.scheme,
                None,
                &arg_types,
                ctx,
                &mut trial_subst,
            ) {
                matches += 1;
                if selected.is_none() {
                    selected = Some((return_type, trial_subst));
                } else {
                    break;
                }
            }
        }

        if matches > 1 {
            break;
        }
    }

    match (matches, selected) {
        (0, _) => None,
        (1, Some((return_type, inferred_subst))) => {
            *subst = inferred_subst;
            Some(return_type)
        }
        _ => {
            errors.push(format!(
                "ambiguous IndexGet.get_at implementation for [{}]",
                arg_types
                    .iter()
                    .map(pretty_type)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            Some(Type::Dynamic)
        }
    }
}

/// Infers bracket assignments through `IndexSet`.
///
/// Inputs:
/// - `collection_type`: inferred type before `[index]`.
/// - `index_type`: inferred bracket index type.
/// - `value_type`: inferred assigned value type.
/// - `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(return_type)` when exactly one visible `IndexSet.set_at` candidate
///   matches `(collection_type, index_type, value_type)`.
/// - `None` when no visible `IndexSet` trait or impl applies.
///
/// Transformation:
/// - Reuses the trait-method call resolver shape from `IndexGet`, but includes
///   the assigned value as the third call argument and filters on the canonical
///   `IndexSet` trait name.
fn infer_index_set_trait_call(
    collection_type: &Type,
    index_type: &Type,
    value_type: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let arg_types = vec![
        apply_subst(collection_type, subst),
        apply_subst(index_type, subst),
        apply_subst(value_type, subst),
    ];
    if matches!(arg_types[0], Type::Dynamic) {
        return Some(Type::Dynamic);
    }
    let mut selected = None::<(Type, HashMap<TypeVarId, Type>)>;
    let mut matches = 0usize;

    for ((trait_name, method_name), impls) in ctx.trait_method_calls {
        if method_name != "set_at" || !is_index_set_trait_name(trait_name) {
            continue;
        }
        if trait_name.contains('.')
            && ctx.imported_traits.values().any(|imported| {
                crate::terlan_hir::public_type_path(&imported.source_module, &imported.source_name)
                    == *trait_name
            })
        {
            continue;
        }

        if let Some(return_type) = infer_trait_method_call_from_current_bounds(
            trait_name,
            method_name,
            &arg_types,
            ctx,
            subst,
        ) {
            return Some(return_type);
        }

        for impl_candidate in impls {
            if !trait_method_candidate_matches_call(impl_candidate, &arg_types, ctx, subst) {
                continue;
            }

            let mut trial_subst = subst.clone();
            if let Ok(return_type) = infer_function_with_bounds(
                &impl_candidate.scheme,
                None,
                &arg_types,
                ctx,
                &mut trial_subst,
            ) {
                matches += 1;
                if selected.is_none() {
                    selected = Some((return_type, trial_subst));
                } else {
                    break;
                }
            }
        }

        if matches > 1 {
            break;
        }
    }

    match (matches, selected) {
        (0, _) => None,
        (1, Some((return_type, inferred_subst))) => {
            *subst = inferred_subst;
            Some(return_type)
        }
        _ => {
            errors.push(format!(
                "ambiguous IndexSet.set_at implementation for [{}]",
                arg_types
                    .iter()
                    .map(pretty_type)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            Some(Type::Dynamic)
        }
    }
}

/// Returns whether a trait name denotes the standard index-read contract.
///
/// Inputs:
/// - `trait_name`: local or qualified trait name from conformance metadata.
///
/// Output:
/// - `true` for `IndexGet` and qualified names ending in `.IndexGet`.
///
/// Transformation:
/// - Keeps bracket syntax independent of import spelling while still requiring
///   the resolved trait to use the canonical `IndexGet` name.
fn is_index_get_trait_name(trait_name: &str) -> bool {
    trait_name == "IndexGet" || trait_name.ends_with(".IndexGet")
}

/// Returns whether a trait name denotes the standard index-write contract.
///
/// Inputs:
/// - `trait_name`: local or qualified trait name from conformance metadata.
///
/// Output:
/// - `true` for `IndexSet` and qualified names ending in `.IndexSet`.
///
/// Transformation:
/// - Keeps assignment syntax independent of import spelling while still
///   requiring the resolved trait to use the canonical `IndexSet` name.
fn is_index_set_trait_name(trait_name: &str) -> bool {
    trait_name == "IndexSet" || trait_name.ends_with(".IndexSet")
}
