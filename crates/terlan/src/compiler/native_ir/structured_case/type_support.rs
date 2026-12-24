//! Type recovery and validation shared by structured-pattern lowering.

#[path = "control_join.rs"]
mod control_join;
pub(in crate::compiler::native_ir) use control_join::canonical_boundary_variant;
pub(in crate::compiler::native_ir) use control_join::ControlResult;
use control_join::{option_control_variant_tree, tagged_some_tuple};

use std::collections::HashMap;

use crate::compiler::native_ir::standard_abi;
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CorePattern, CorePrimitiveIntrinsic, CoreTupleTypeElem, CoreType,
};

use super::super::{
    expression::infer_core_binary_type, NativeConstructorLayouts, NativeExpr, NativeType,
};
pub(super) use super::type_disjoint::type_excludes_pattern;

#[path = "applied_identity.rs"]
mod applied_identity;

pub(super) fn native_core_type(
    ty: &CoreType,
) -> Result<NativeType, crate::compiler::native_ir::NativeIrError> {
    Ok(NativeType::from_core(ty).ok_or_else(|| {
        format!(
            "error[native_ir.structured_pattern_type]: unsupported `{}`",
            ty.contract_text()
        )
    })?)
}

pub(super) fn core_expr_type(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::super::NativeFunctionCoreTypes,
) -> Option<CoreType> {
    core_expr_type_impl(expr, types, functions, None)
}

fn core_expr_type_impl(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::super::NativeFunctionCoreTypes,
    constructors: Option<&NativeConstructorLayouts>,
) -> Option<CoreType> {
    let inferred = match expr {
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) => Some(CoreType::atom_value(value)),
        CoreExpr::Var(name) => types
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        CoreExpr::Call { function, args, .. } => functions
            .get(&(function.clone(), args.len()))
            .map(|core_type| core_type.as_ref().clone()),
        CoreExpr::FunctionCall { callee, args } => {
            let CoreType::Arrow {
                params,
                return_type,
            } = core_expr_type_impl(callee, types, functions, constructors)?
            else {
                return None;
            };
            (params.len() == args.len()).then(|| return_type.as_ref().clone())
        }
        CoreExpr::ConstructorCall { .. } | CoreExpr::Tuple(_) => product_type(expr, |child| {
            core_expr_type_impl(child, types, functions, constructors)
        }),
        CoreExpr::Map(fields) => {
            super::super::aggregate_types::infer_record_literal(fields, |value| {
                core_expr_type_impl(value, types, functions, constructors)
            })
        }
        // A checked prepend keeps the tail's list schema. Preserve its
        // element type across a continuation, including tuple fields.
        CoreExpr::ListCons { tail, .. } => {
            let list = core_expr_type_impl(tail, types, functions, constructors)?;
            list_variant_type(Some(&list)).ok().cloned()
        }
        CoreExpr::Array(items) => {
            let CoreType::List(element) =
                super::super::expression::homogeneous_list_type(items, |item| {
                    core_expr_type_impl(item, types, functions, constructors)
                })?
            else {
                return None;
            };
            Some(super::super::collections::array_type(items.len(), *element))
        }
        CoreExpr::List(items) => super::super::expression::homogeneous_list_type(items, |item| {
            core_expr_type_impl(item, types, functions, constructors)
        }),
        CoreExpr::RecordConstruct { name, .. } => constructors
            .and_then(|layouts| {
                super::super::constructors::record_construct_result_core_type(expr, layouts)
            })
            .or_else(|| Some(CoreType::Named(name.clone()))),
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base = core_expr_type_impl(base, types, functions, constructors)?;
            if matches!(base, CoreType::Named(_) | CoreType::Apply { .. }) {
                return nominal_field_type(&base, field, constructors?)
                    .map(normalize_inferred_type);
            }
            super::super::collection_intrinsic_specialization::named_field_type(&base, field)
                .cloned()
        }
        CoreExpr::Index { base, index } => {
            let base = core_expr_type_impl(base, types, functions, constructors)?;
            super::super::collections::projection_type(&base, index).cloned()
        }
        CoreExpr::Cast { expr, target_type }
            if matches!(target_type, CoreType::Dynamic)
                || matches!(target_type, CoreType::Named(name) if name == "Dynamic") =>
        {
            core_expr_type_impl(expr, types, functions, constructors)
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(
                    CorePrimitiveIntrinsic::ListConcat
                        | CorePrimitiveIntrinsic::ListSubtract
                        | CorePrimitiveIntrinsic::ListPush
                        | CorePrimitiveIntrinsic::ListClear
                )
            ) =>
        {
            call.args
                .first()
                .and_then(|operand| core_expr_type_impl(operand, types, functions, constructors))
        }
        CoreExpr::Intrinsic(call) => Some(call.return_type.clone()),
        CoreExpr::UnaryOp { operator, operand } => match operator.as_str() {
            "not" | "!" => Some(CoreType::Bool),
            "-" => core_expr_type_impl(operand, types, functions, constructors),
            _ => None,
        },
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => match operator.as_str() {
            "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => Some(CoreType::Bool),
            "div" | "rem" => Some(CoreType::Int),
            "+" | "-" | "*" | "/" => {
                let left = core_expr_type_impl(left, types, functions, constructors)?;
                let right = core_expr_type_impl(right, types, functions, constructors)?;
                infer_core_binary_type(operator, Some(left.clone()), Some(right)).or(Some(left))
            }
            _ => None,
        },
        CoreExpr::Let { bindings, body } => {
            let mut lexical = types.clone();
            for binding in bindings {
                let CorePattern::Var(name) = &binding.pattern else {
                    return None;
                };
                let inferred =
                    core_expr_type_impl(&binding.value, &lexical, functions, constructors);
                lexical.remove(name);
                if let Some(ty) = inferred {
                    lexical.insert(name.clone(), ty);
                }
            }
            core_expr_type_impl(body, &lexical, functions, constructors)
        }
        CoreExpr::If { clauses } => {
            let mut result = ControlResult::default();
            for clause in clauses {
                result.include(&clause.body, || {
                    core_expr_type_impl(&clause.body, types, functions, constructors)
                })?;
            }
            result.finish()
        }
        CoreExpr::Case { scrutinee, clauses } => {
            case_result_type(scrutinee, clauses, types, functions, constructors)
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            ..
        } => {
            // Only the protected value (or its selected arm) and the handler
            // produce results. Cleanup is evaluated for its effects.
            let protected = core_expr_type_impl(body, types, functions, constructors);
            let mut result = ControlResult::default();
            if of_clauses.is_empty() {
                result.include(body, || protected)?;
            } else {
                join_clauses(
                    &mut result,
                    protected,
                    of_clauses,
                    types,
                    functions,
                    constructors,
                )?;
            }
            join_clauses(
                &mut result,
                Some(CoreType::FAILURE_STATUS.clone()),
                catch_clauses,
                types,
                functions,
                constructors,
            )?;
            result.finish()
        }
        _ => None,
    };
    inferred.map(normalize_inferred_type)
}

/// Recovers fields projected from recursive nominal struct anchors. Alias
/// expansion deliberately retains those anchors to keep recursive Core types
/// finite; constructor metadata owns the corresponding one-layer declaration.
pub(super) fn core_expr_type_with_constructors(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::super::NativeFunctionCoreTypes,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    core_expr_type_impl(expr, types, functions, Some(constructors))
}

/// Resolve a retained nominal anchor at the projection itself, including
/// projections nested in a case scrutinee or a clause body.
fn nominal_field_type(
    base: &CoreType,
    field: &str,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    let canonical = super::super::expression::managed_semantic_contract(base);
    constructors
        .values()
        .filter_map(|layout| layout.result_core_type.as_ref())
        .find_map(|candidate| {
            let CoreType::Struct { fields, .. } = candidate else {
                return None;
            };
            (super::super::expression::managed_semantic_contract(candidate) == canonical)
                .then(|| fields.iter().find(|candidate| candidate.name == field))
                .flatten()
                .map(|candidate| candidate.ty.clone())
        })
}

/// Recovers a case result while adding the variables introduced by each
/// checked clause pattern to that clause's lexical type environment.
fn case_result_type(
    scrutinee: &CoreExpr,
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    types: &HashMap<String, CoreType>,
    functions: &super::super::NativeFunctionCoreTypes,
    constructors: Option<&NativeConstructorLayouts>,
) -> Option<CoreType> {
    let scrutinee_type = core_expr_type_impl(scrutinee, types, functions, constructors);
    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
        eprintln!(
            "[native-aot case-type] scrutinee={} type={} variables={:?}",
            scrutinee.contract_text(),
            scrutinee_type
                .as_ref()
                .map_or_else(|| "unknown".to_string(), CoreType::contract_text),
            types.keys().collect::<Vec<_>>(),
        );
    }
    let mut result = ControlResult::default();
    join_clauses(
        &mut result,
        scrutinee_type,
        clauses,
        types,
        functions,
        constructors,
    )?;
    result.finish()
}

fn join_clauses(
    result: &mut ControlResult,
    scrutinee_type: Option<CoreType>,
    clauses: &[crate::terlan_typeck::CoreCaseClause],
    types: &HashMap<String, CoreType>,
    functions: &super::super::NativeFunctionCoreTypes,
    constructors: Option<&NativeConstructorLayouts>,
) -> Option<()> {
    let mut list_coverage = super::list_coverage::ListCoverage::default();
    for clause in clauses {
        result.include(&clause.body, || {
            let mut lexical = types.clone();
            let bound = list_coverage
                .residual(&clause.pattern, scrutinee_type.as_ref())
                .or_else(|| scrutinee_type.clone());
            super::rebind_pattern(&mut lexical, &clause.pattern, bound);
            let clause_type = core_expr_type_impl(&clause.body, &lexical, functions, constructors);
            if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
                eprintln!(
                    "[native-aot case-type] pattern={} body={} type={clause_type:?} variables={:?}",
                    clause.pattern.contract_text(),
                    clause.body.contract_text(),
                    lexical.keys().collect::<Vec<_>>(),
                );
            }
            clause_type
        })?;
        list_coverage.record(&clause.pattern, clause.guard.is_some());
    }
    Some(())
}

/// Bind structural variables using the checked scrutinee type.
pub(in crate::compiler::native_ir) use super::super::generic_specialization::bind_pattern_types;

/// Retain constructor tags both before closure lifting and after lowering
/// has exposed the positional tuple. Payloads use the caller's lexical scope.
pub(in crate::compiler::native_ir) fn product_type(
    expr: &CoreExpr,
    infer: impl Fn(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    let (tag, values) = match expr {
        CoreExpr::ConstructorCall {
            constructor, args, ..
        } => (Some(tagged_constructor_atom(constructor)?), args.as_slice()),
        CoreExpr::Tuple(items) => match items.split_first() {
            Some((CoreExpr::Atom(tag), rest)) => (Some(tag.clone()), rest),
            _ => (None, items.as_slice()),
        },
        _ => return None,
    };
    let mut elements = Vec::with_capacity(values.len() + usize::from(tag.is_some()));
    if let Some(tag) = tag {
        elements.push(CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag)));
    }
    for value in values {
        elements.push(CoreTupleTypeElem::Type(infer(value)?));
    }
    Some(CoreType::Tuple(elements))
}

/// Returns the runtime tag carried by a transparent standard constructor.
fn tagged_constructor_atom(constructor: &str) -> Option<String> {
    match constructor.rsplit('.').next()? {
        "Some" => Some("some".to_string()),
        "Ok" => Some("ok".to_string()),
        "Err" => Some("error".to_string()),
        _ => None,
    }
}

/// Reconstructs checked joins while retaining constructor variants and labels.
pub(in crate::compiler::native_ir) fn merge_control_types(
    expected: CoreType,
    found: CoreType,
) -> Option<CoreType> {
    if expected == found || control_join::same_struct_layout(&expected, &found) {
        return Some(expected);
    }
    // A pattern can project a shared slot into the result of a case.
    // The local fallback may still carry a narrower scalar witness for
    // the same domain. Use the same join here and inside products.
    if let Some(shared) =
        crate::compiler::native_ir::dynamic_return::shared_open_join(&expected, &found)
    {
        return Some(shared);
    }
    if matches!(expected, CoreType::Int | CoreType::IntLiteral(_))
        && matches!(found, CoreType::Int | CoreType::IntLiteral(_))
    {
        return Some(CoreType::Int);
    }
    if expected == CoreType::Never {
        return Some(found);
    }
    if found == CoreType::Never {
        return Some(expected);
    }
    // A branch can construct Err(error) while another returns a Result
    // whose error payload already includes that concrete member. Preserve
    // the declared box so the constructor lowerer wraps the member once.
    if contains_boxed_member(&expected, &found) {
        return Some(expected);
    }
    if contains_boxed_member(&found, &expected) {
        return Some(found);
    }
    // A constructor can retain the nominal spelling of a payload while
    // a completed call carries its expanded layout. Joining the same owner
    // must keep the concrete layout and a single constructor discriminant.
    if expands_nominal(&expected, &found) {
        return Some(expected);
    }
    if expands_nominal(&found, &expected) {
        return Some(found);
    }
    if let Some(application) = applied_identity::merge_application(&expected, &found) {
        return Some(application);
    }
    if let (CoreType::List(left), CoreType::List(right)) = (&expected, &found) {
        // A whole list has already committed to its element representation.
        if super::super::dynamic_return::shared_open_join(left, right).is_some() {
            return None;
        }
        return merge_control_types((**left).clone(), (**right).clone())
            .map(|element| CoreType::List(Box::new(element)));
    }
    if let (CoreType::Tuple(left), CoreType::Tuple(right)) = (&expected, &found) {
        if control_join::join_tuple_fields(left, right) {
            let elements = left
                .iter()
                .cloned()
                .zip(right.iter().cloned())
                .map(|(left, right)| control_join::merge_control_tuple_elements(left, right))
                .collect::<Option<Vec<_>>>()?;
            return Some(CoreType::Tuple(elements));
        }
    }
    if matches!(found, CoreType::AtomLiteral(_) | CoreType::Union(_)) {
        if let Some(expanded) = super::widen::expand_result(&expected) {
            return merge_control_types(expanded, found);
        }
    }
    if matches!(expected, CoreType::AtomLiteral(_) | CoreType::Union(_)) {
        if let Some(expanded) = super::widen::expand_result(&found) {
            return merge_control_types(expected, expanded);
        }
    }
    // Constructor expressions recover positional payloads, while checked
    // signatures retain payload labels. Prefer the covering signature's
    // layout instead of manufacturing duplicate variants with different IDs.
    if union_covers(&found, &expected)
        && (!union_covers(&expected, &found) || payload_labels(&found) > payload_labels(&expected))
    {
        return Some(found);
    }
    if union_covers(&expected, &found) {
        return Some(expected);
    }
    // Alias expansion keeps Unit as a native singleton. Join all singleton
    // alternatives before deciding whether the sum needs a boxed layout.
    if singleton_domain(&expected) && singleton_domain(&found) {
        return Some(CoreType::Union(canonical_alias_union(vec![
            expected, found,
        ])));
    }
    if is_unit(&expected) || is_unit(&found) {
        let union = CoreType::Union(vec![expected, found]);
        return super::super::union_values::is_boxed(&union).then_some(union);
    }
    let mut variants = match expected {
        CoreType::Union(variants) if variants.iter().all(is_tagged_variant) => variants,
        variant if is_tagged_variant(&variant) => vec![variant],
        _ => return None,
    };
    let additions = match found {
        CoreType::Union(variants) if variants.iter().all(is_tagged_variant) => variants,
        variant if is_tagged_variant(&variant) => vec![variant],
        _ => return None,
    };
    for variant in additions {
        control_join::add_variant(&mut variants, variant);
    }
    Some(CoreType::Union(canonical_atom_union(variants)))
}

/// Restores the checked structural-union spelling retained by constructor layouts.
///
/// Control joins infer variants from executable tuples and atoms, which do not
/// retain declaration order or payload labels. Those details participate in a
/// managed semantic identity, so nested products must recover the canonical
/// checked union before NativeIR assigns their ABI type.
pub(in crate::compiler::native_ir) fn canonical_control_type(
    ty: CoreType,
    constructors: &NativeConstructorLayouts,
) -> CoreType {
    canonical_control_type_at_boundary(ty, constructors, true)
}

/// Canonicalizes one matched value without widening an exact union variant.
///
/// Control results may infer `Some[T]` from one arm and must recover the
/// enclosing `Option[T]`. A scrutinee annotated as `Some[T]`, however, already
/// has an exact ABI identity. Widening that parameter before matching changes
/// its managed semantic type and manufactures an invalid representation cast.
pub(in crate::compiler::native_ir) fn canonical_scrutinee_type(
    ty: CoreType,
    constructors: &NativeConstructorLayouts,
) -> CoreType {
    canonical_control_type_at_boundary(ty, constructors, false)
}

fn canonical_control_type_at_boundary(
    ty: CoreType,
    constructors: &NativeConstructorLayouts,
    widen: bool,
) -> CoreType {
    let ty = match ty {
        CoreType::List(element) => {
            // A list's element layout is fixed when the list is constructed.
            // A different function using Option must not turn a list of
            // exact Some tuples into a list of unions. An actual union
            // still needs its declared labels and discriminant order.
            let restore_union = matches!(element.as_ref(), CoreType::Union(_));
            CoreType::List(Box::new(canonical_control_type_at_boundary(
                *element,
                constructors,
                restore_union,
            )))
        }
        CoreType::Tuple(elements) => CoreType::Tuple(
            elements
                .into_iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => CoreTupleTypeElem::Type(
                        canonical_control_type_at_boundary(ty, constructors, true),
                    ),
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name,
                        ty: canonical_control_type_at_boundary(ty, constructors, true),
                    },
                })
                .collect(),
        ),
        CoreType::Union(variants) => {
            let flatten_option_variants = variants.iter().all(option_control_variant_tree);
            let mut flattened = Vec::new();
            for variant in variants {
                let variant = canonical_control_type_at_boundary(variant, constructors, false);
                match variant {
                    CoreType::Union(nested) if flatten_option_variants => flattened.extend(nested),
                    variant => flattened.push(variant),
                }
            }
            let mut unique = Vec::<CoreType>::new();
            for variant in flattened {
                if let Some(position) = unique
                    .iter()
                    .position(|existing| control_types_equivalent(existing, &variant))
                {
                    if payload_labels(&variant) > payload_labels(&unique[position]) {
                        unique[position] = variant;
                    }
                } else {
                    unique.push(variant);
                }
            }
            // Branch order can put Some first when the other branch
            // itself returns an Option. Both the matcher and the native
            // Option ABI reserve discriminant zero for None. Keep every
            // other tagged union in its own declaration order.
            if matches!(unique.as_slice(), [some @ CoreType::Tuple(fields), CoreType::AtomLiteral(none)]
                if fields.len() == 2 && tagged_some_tuple(some) && none == "none")
            {
                unique.swap(0, 1);
            }
            CoreType::Union(canonical_atom_union(unique))
        }
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor,
            args: args
                .into_iter()
                .map(|argument| canonical_control_type_at_boundary(argument, constructors, true))
                .collect(),
        },
        other => other,
    };
    if !widen || !matches!(ty, CoreType::Union(_) | CoreType::Tuple(_)) {
        return ty;
    }
    // A boxed union's member order is part of its registered semantic
    // identity. Another call may use the same arms in the opposite order.
    // Only constructor-backed sums need declaration-site tag restoration.
    if super::super::union_values::is_boxed(&ty) {
        return ty;
    }
    constructors
        .values()
        .filter_map(|layout| layout.result_core_type.as_ref())
        .filter(|candidate| match &ty {
            CoreType::Union(_) => {
                matches!(candidate, CoreType::Union(_)) && control_types_equivalent(&ty, candidate)
            }
            CoreType::Tuple(_) => {
                option_element_type(Some(candidate)).is_some()
                    && control_type_covers(candidate, &ty)
            }
            _ => false,
        })
        .max_by(|left, right| {
            payload_labels(left)
                .cmp(&payload_labels(right))
                .then_with(|| right.contract_text().cmp(&left.contract_text()))
        })
        .cloned()
        .unwrap_or(ty)
}

/// Checks directional coverage, including `Option[T]` covering `Some[T]`.
pub(in crate::compiler::native_ir) fn control_type_covers(
    cover: &CoreType,
    inferred: &CoreType,
) -> bool {
    if control_types_equivalent(cover, inferred) {
        return true;
    }
    match (cover, inferred) {
        (CoreType::Union(variants), CoreType::Union(inferred_variants)) => {
            inferred_variants.iter().all(|inferred| {
                variants
                    .iter()
                    .any(|cover| control_type_covers(cover, inferred))
            })
        }
        (CoreType::Union(variants), inferred) => variants
            .iter()
            .any(|cover| control_type_covers(cover, inferred)),
        (CoreType::Tuple(cover), CoreType::Tuple(inferred)) => {
            cover.len() == inferred.len()
                && cover.iter().zip(inferred).all(|(cover, inferred)| {
                    control_type_covers(tuple_element_type(cover), tuple_element_type(inferred))
                })
        }
        // A checked empty list contributes no element constraints. Keep
        // coverage directional so it cannot erase a populated arm's type.
        (CoreType::List(cover), CoreType::List(inferred)) => {
            **inferred == CoreType::Never || control_type_covers(cover, inferred)
        }
        (
            CoreType::Apply {
                constructor: cover_constructor,
                args: cover_args,
            },
            CoreType::Apply {
                constructor: inferred_constructor,
                args: inferred_args,
            },
        ) => {
            cover_constructor == inferred_constructor
                && cover_args.len() == inferred_args.len()
                && cover_args
                    .iter()
                    .zip(inferred_args)
                    .all(|(cover, inferred)| control_type_covers(cover, inferred))
        }
        (cover, inferred) if option_element_type(Some(cover)).is_some() => {
            let element = option_element_type(Some(cover))
                .expect("option coverage guard established the element type");
            match inferred {
                CoreType::AtomLiteral(atom) => atom == "none",
                CoreType::Tuple(elements) => {
                    matches!(elements.as_slice(), [tag, value]
                        if matches!(tuple_element_type(tag), CoreType::AtomLiteral(atom) if atom == "some")
                            && control_type_covers(element, tuple_element_type(value)))
                }
                CoreType::Union(variants) => variants
                    .iter()
                    .all(|variant| control_type_covers(cover, variant)),
                _ => false,
            }
        }
        _ => false,
    }
}

pub(in crate::compiler::native_ir) fn control_types_equivalent(
    left: &CoreType,
    right: &CoreType,
) -> bool {
    match (left, right) {
        (CoreType::Tuple(left), CoreType::Tuple(right)) => {
            left.len() == right.len()
                && left.iter().zip(right).all(|(left, right)| {
                    control_types_equivalent(tuple_element_type(left), tuple_element_type(right))
                })
        }
        (CoreType::Union(left), CoreType::Union(right)) => {
            left.len() == right.len()
                && left.iter().all(|left| {
                    right
                        .iter()
                        .any(|right| control_types_equivalent(left, right))
                })
        }
        (CoreType::List(left), CoreType::List(right)) => control_types_equivalent(left, right),
        (CoreType::Named(left), CoreType::Struct { name: right, .. })
        | (CoreType::Struct { name: left, .. }, CoreType::Named(right)) => left == right,
        _ => left == right,
    }
}

/// Expand transparent alternatives within a single representation family.
/// Tagged sums embedded in a boxed union retain their own discriminants.
/// A closed scalar alias instead contributes the same payload kinds as the
/// equivalent inline declaration. Never descend into product fields.
pub(in crate::compiler::native_ir) fn canonical_alias_union(
    variants: Vec<CoreType>,
) -> Vec<CoreType> {
    if !variants.iter().any(|ty| matches!(ty, CoreType::Union(_))) {
        return canonical_atom_union(variants);
    }
    let all_members = |accept: fn(&CoreType) -> bool| {
        variants.iter().all(|ty| match ty {
            CoreType::Union(inner) => inner.iter().all(accept),
            ty => accept(ty),
        })
    };
    let tagged = |ty: &CoreType| is_tagged_variant(ty) || matches!(ty, CoreType::Struct { .. });
    let boxed = |ty: &CoreType| {
        matches!(
            ty,
            CoreType::Struct { .. }
                | CoreType::Int
                | CoreType::Float
                | CoreType::Bool
                | CoreType::String
                | CoreType::Binary
        )
    };
    if !all_members(tagged) && !all_members(boxed) && !all_members(singleton) {
        return canonical_atom_union(variants);
    }

    let mut flattened = Vec::with_capacity(variants.len());
    for ty in variants {
        match ty {
            CoreType::Union(inner) => flattened.extend(inner),
            other => flattened.push(other),
        }
    }
    // Keep first occurrence order for the constructor discriminants.
    let mut seen = std::collections::HashSet::new();
    flattened.retain(|member| seen.insert(member.contract_text()));
    canonical_atom_union(flattened)
}

fn is_unit(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Named(name) if CoreType::is_unit_name(name))
}

fn singleton(ty: &CoreType) -> bool {
    matches!(ty, CoreType::AtomLiteral(_)) || is_unit(ty)
}

fn singleton_domain(ty: &CoreType) -> bool {
    singleton(ty) || matches!(ty, CoreType::Union(variants) if variants.iter().all(singleton))
}

/// Give closed singleton domains one order. Unit has a native sentinel,
/// but contributes no payload that would require preserving field order.
pub(in crate::compiler::native_ir) fn canonical_atom_union(
    mut variants: Vec<CoreType>,
) -> Vec<CoreType> {
    if variants.iter().all(singleton) {
        variants.sort_by_cached_key(CoreType::contract_text);
        variants.dedup();
    }
    variants
}

fn expands_nominal(layout: &CoreType, nominal: &CoreType) -> bool {
    matches!((layout, nominal), (CoreType::Struct { name, .. }, CoreType::Named(owner)) if name == owner)
}

fn contains_boxed_member(layout: &CoreType, value: &CoreType) -> bool {
    matches!(layout, CoreType::Union(members) if members.contains(value))
        && super::super::union_values::is_boxed(layout)
}

fn union_covers(cover: &CoreType, candidate: &CoreType) -> bool {
    let CoreType::Union(variants) = cover else {
        return false;
    };
    if variants.is_empty() || !variants.iter().all(is_tagged_variant) {
        return false;
    }
    let covered = |candidate: &CoreType| {
        variants.iter().any(|variant| match (variant, candidate) {
            (CoreType::Tuple(left), CoreType::Tuple(right)) => {
                left.len() == right.len()
                    && left.iter().zip(right).all(|(left, right)| {
                        let (layout, value) = (tuple_element_type(left), tuple_element_type(right));
                        // Prefer the existing tagged layout, including its
                        // discriminant order, even if the narrow arm came first.
                        layout == value
                            || expands_nominal(layout, value)
                            || contains_boxed_member(layout, value)
                    })
            }
            _ => variant == candidate,
        })
    };
    match candidate {
        CoreType::Union(candidates) => candidates.iter().all(covered),
        candidate => covered(candidate),
    }
}

fn payload_labels(ty: &CoreType) -> usize {
    match ty {
        CoreType::Union(variants) => variants.iter().map(payload_labels).sum(),
        CoreType::Tuple(elements) => elements
            .iter()
            .filter(|element| matches!(element, CoreTupleTypeElem::Field { .. }))
            .count(),
        _ => 0,
    }
}

/// Reports whether a type is one transparent constructor variant.
pub(in crate::compiler::native_ir) fn is_tagged_variant(ty: &CoreType) -> bool {
    variant_key(ty).is_some()
}

// Bare atoms and payload constructors have different ABI discriminants
// even when the first tuple element has the same spelling as the atom.
fn variant_key(ty: &CoreType) -> Option<(&str, bool)> {
    match ty {
        CoreType::AtomLiteral(atom) => Some((atom, false)),
        CoreType::Tuple(elements) => match tuple_element_type(elements.first()?) {
            CoreType::AtomLiteral(atom) => Some((atom, true)),
            _ => None,
        },
        _ => None,
    }
}

pub(in crate::compiler::native_ir) fn compatible_tagged_branches(branches: &[&CoreType]) -> bool {
    let mut checked = std::collections::HashMap::new();
    branches.iter().all(|&ty| {
        let variants = match ty {
            CoreType::Union(items) => items.as_slice(),
            item => std::slice::from_ref(item),
        };
        variants.iter().all(|variant| {
            let Some(key) = variant_key(variant) else {
                return false;
            };
            let existing = checked.entry(key).or_insert(variant);
            control_types_equivalent(existing, variant)
        })
    })
}

fn normalize_inferred_type(ty: CoreType) -> CoreType {
    let ty = match ty {
        CoreType::Apply {
            constructor,
            mut args,
        } if standard_abi::message(&constructor) && args.len() == 1 => args.remove(0),
        other => other,
    };
    // Source Unit expressions retain their native sentinel spelling, while
    // transparent aliases and intrinsic signatures carry the lowercase atom.
    // Both denote one zero-width result, never two variants of an atom union.
    match ty {
        CoreType::AtomLiteral(name) if matches!(name.as_str(), "Unit" | "unit") => CoreType::unit(),
        other => other,
    }
}

pub(super) fn tuple_element_type(element: &CoreTupleTypeElem) -> &CoreType {
    match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

pub(super) fn list_element_type(
    core_type: Option<&CoreType>,
) -> Result<&CoreType, crate::compiler::native_ir::NativeIrError> {
    match list_variant_type(core_type)? {
        CoreType::List(element) => Ok(element),
        CoreType::Apply { args, .. } => Ok(&args[0]),
        _ => unreachable!("list variant validation returned a non-list type"),
    }
}

/// Selects the unique concrete list member of a structural union.
pub(super) fn list_variant_type(
    core_type: Option<&CoreType>,
) -> Result<&CoreType, crate::compiler::native_ir::NativeIrError> {
    if let Some(list) = core_type.and_then(super::super::generic_specialization::list_variant) {
        return Ok(list);
    }
    if matches!(core_type, Some(CoreType::Union(_))) {
        return Err("error[native_ir.list_pattern_type]: structural union must contain exactly one List variant".into());
    }
    Err(format!(
        "error[native_ir.list_pattern_type]: concrete List type is unavailable from {core_type:?}"
    )
    .into())
}

pub(super) fn option_element_type(core_type: Option<&CoreType>) -> Option<&CoreType> {
    match core_type {
        Some(CoreType::Apply { constructor, args })
            if constructor.rsplit('.').next() == Some("Option") && args.len() == 1 =>
        {
            Some(&args[0])
        }
        Some(ty @ CoreType::Union(_)) => super::super::expression::structural_option_payload(ty),
        _ => None,
    }
}

pub(super) fn map_types(
    core_type: Option<&CoreType>,
) -> Result<(&CoreType, &CoreType), crate::compiler::native_ir::NativeIrError> {
    core_type.and_then(crate::compiler::native_ir::collection_intrinsic_specialization::map_elements)
        .ok_or_else(|| format!("error[native_ir.map_pattern_type]: concrete Map type is unavailable from {core_type:?}").into())
}

pub(super) fn struct_field_type<'a>(
    core_type: Option<&'a CoreType>,
    name: &str,
) -> Option<&'a CoreType> {
    let Some(CoreType::Struct { fields, .. }) = core_type else {
        return None;
    };
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.ty)
}

pub(super) fn map_key(
    key: &str,
    ty: &CoreType,
) -> Result<NativeExpr, crate::compiler::native_ir::NativeIrError> {
    match ty {
        CoreType::String => {
            let encoded = crate::runtime::native_image::managed::encode_string_literal(key)
                .map_err(|error| format!("error[native_ir.map_pattern_key]: {error}"))?;
            Ok(NativeExpr::ManagedLiteral {
                encoded: encoded.into(),
            })
        }
        CoreType::Int => Ok(key
            .parse::<i64>()
            .map(NativeExpr::Int)
            .map_err(|error| format!("error[native_ir.map_pattern_key]: {error}"))?),
        _ => Err((format!(
            "error[native_ir.map_pattern_key]: unsupported key type `{}`",
            ty.contract_text()
        ))
        .into()),
    }
}
