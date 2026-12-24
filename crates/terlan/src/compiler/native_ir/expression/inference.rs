use super::*;
use crate::terlan_typeck::{CoreIntrinsicId, CorePrimitiveIntrinsic, CoreType};

/// Recovers the checked result of a primitive CoreIR binary expression.
///
/// CoreIR does not retain a result type on binary nodes. Late receiver
/// resolution still needs the promoted type when a method is invoked directly
/// on arithmetic, for example `(count * 1.0).exp()`. Keep that promotion in one
/// place so generic specialization and application receiver resolution cannot
/// disagree merely because the Float operand is on the right.
pub(in crate::compiler::native_ir) fn infer_core_binary_type(
    operator: &str,
    left: Option<CoreType>,
    right: Option<CoreType>,
) -> Option<CoreType> {
    let scalar = |ty| match ty {
        CoreType::IntLiteral(_) => CoreType::Int,
        other => other,
    };
    let left = scalar(left?);
    let right = scalar(right?);
    match operator {
        "+" | "-" | "*" | "/"
            if matches!(&left, CoreType::Int | CoreType::Float | CoreType::Number)
                && matches!(&right, CoreType::Int | CoreType::Float | CoreType::Number) =>
        {
            Some(if left == CoreType::Float || right == CoreType::Float {
                CoreType::Float
            } else if left == CoreType::Number || right == CoreType::Number {
                CoreType::Number
            } else {
                CoreType::Int
            })
        }
        "+" if left == CoreType::String && right == CoreType::String => Some(CoreType::String),
        "div" | "rem" | "&" | "^" | "|" | "<<" | ">>"
            if left == CoreType::Int && right == CoreType::Int =>
        {
            Some(CoreType::Int)
        }
        "==" | "!=" | "<" | "<=" | ">" | ">=" | "and" | "or" => Some(CoreType::Bool),
        _ => None,
    }
}

pub(in crate::compiler::native_ir) fn infer_native_type(
    expr: &CoreExpr,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
) -> Option<NativeType> {
    infer_native_type_impl(expr, variables, functions, None)
}

pub(in crate::compiler::native_ir) fn infer_native_type_with_constructors(
    expr: &CoreExpr,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Option<NativeType> {
    infer_native_type_impl(expr, variables, functions, Some(constructors))
}

/// Infers a lowering type while preserving managed-projection diagnostics.
pub(in crate::compiler::native_ir) fn infer_native_type_for_lowering(
    expr: &CoreExpr,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Option<NativeType>, String> {
    match expr {
        CoreExpr::FieldAccess { base, field } => {
            let Some(base) =
                infer_native_type_for_lowering(base, variables, functions, constructors)?
            else {
                return Ok(None);
            };
            managed_field_projection(base, None, field, constructors).map(|(_, ty)| Some(ty))
        }
        CoreExpr::RecordAccess { base, name, field } => {
            let Some(base) =
                infer_native_type_for_lowering(base, variables, functions, constructors)?
            else {
                return Ok(None);
            };
            managed_field_projection(base, Some(name), field, constructors).map(|(_, ty)| Some(ty))
        }
        CoreExpr::RecordUpdate { base, name, .. } => {
            let Some(base) =
                infer_native_type_for_lowering(base, variables, functions, constructors)?
            else {
                return Ok(None);
            };
            record_update_result_type(name, base, constructors).map(Some)
        }
        _ => Ok(infer_native_type_with_constructors(
            expr,
            variables,
            functions,
            constructors,
        )),
    }
}

/// Shared recursive native-type inference implementation.
pub(super) fn infer_native_type_impl(
    expr: &CoreExpr,
    variables: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), NativeType>,
    constructors: Option<&NativeConstructorLayouts>,
) -> Option<NativeType> {
    if let Some(ty) = super::super::template_values::managed_template_operation_type(expr) {
        return Some(ty);
    }
    match expr {
        CoreExpr::Atom(value) | CoreExpr::Var(value) if value == "Unit" => Some(NativeType::Unit),
        CoreExpr::Int(_) => Some(NativeType::Int),
        CoreExpr::Float(_) => Some(NativeType::Float),
        CoreExpr::Intrinsic(call)
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(
                    CorePrimitiveIntrinsic::ListConcat
                        | CorePrimitiveIntrinsic::ListSubtract
                        | CorePrimitiveIntrinsic::ListIterator
                        | CorePrimitiveIntrinsic::ListPush
                        | CorePrimitiveIntrinsic::ListClear
                )
            ) =>
        {
            call.args.first().and_then(|operand| {
                // These list operations preserve the receiver's concrete
                // element type. Their registry signature is necessarily
                // polymorphic (`List[Dynamic]`), but a continuation capture
                // must use the call-site specialization or it will reject the
                // typed list produced by the operation when the actor resumes.
                infer_native_type_impl(operand, variables, functions, constructors)
            })
        }
        CoreExpr::Intrinsic(call) => intrinsics::infer_intrinsic_type(call),
        CoreExpr::Binary(_) => Some(NativeType::StringRef),
        CoreExpr::Atom(value) | CoreExpr::Var(value)
            if matches!(value.as_str(), "true" | "false") =>
        {
            Some(NativeType::Bool)
        }
        CoreExpr::Atom(_) => Some(NativeType::Atom),
        CoreExpr::List(_) => {
            let ty = literal_collection_type(expr).or_else(|| {
                collection_literal_types::inferred_collection_literal_type(
                    expr,
                    |item| infer_native_type_impl(item, variables, functions, constructors),
                    |item| {
                        constructors.and_then(|layouts| {
                            constructor_result_core_type(item, layouts).or_else(|| {
                                infer_native_type_impl(item, variables, functions, constructors)
                                    .and_then(|native| {
                                        super::super::constructors::result_core_type_for_native(
                                            native, layouts,
                                        )
                                    })
                            })
                        })
                    },
                )
            })?;
            NativeType::from_core(&ty)
        }
        CoreExpr::ListCons { tail, .. } => {
            let ty = infer_native_type_impl(tail, variables, functions, constructors)?;
            matches!(ty, NativeType::ManagedRef(_)).then_some(ty)
        }
        CoreExpr::Var(name) => variables.get(name).copied(),
        CoreExpr::Call { function, args, .. }
            if matches!(
                function.as_str(),
                "std.core.Option.with_default" | "std.core.Result.with_default"
            ) && args.len() == 2 =>
        {
            // Both helpers return their second argument's generic value type.
            // Application-wide callable metadata cannot retain a concrete
            // NativeType for a polymorphic return, but the checked default at
            // each call site always supplies that specialization.
            infer_native_type_impl(&args[1], variables, functions, constructors)
        }
        CoreExpr::Call { function, args, .. } => {
            functions.get(&(function.clone(), args.len())).copied()
        }
        CoreExpr::ConstructorCall { .. } => {
            constructors.and_then(|layouts| constructor_result_type(expr, layouts))
        }
        CoreExpr::RecordConstruct { .. } => {
            constructors.and_then(|layouts| record_construct_result_type(expr, layouts))
        }
        CoreExpr::RecordUpdate { base, name, .. } => {
            let base = infer_native_type_impl(base, variables, functions, constructors)?;
            record_update_result_type(name, base, constructors?).ok()
        }
        CoreExpr::FieldAccess { base, field } => {
            let base = infer_native_type_impl(base, variables, functions, constructors)?;
            managed_field_projection(base, None, field, constructors?)
                .ok()
                .map(|(_, ty)| ty)
        }
        CoreExpr::RecordAccess { base, name, field } => {
            let base = infer_native_type_impl(base, variables, functions, constructors)?;
            managed_field_projection(base, Some(name), field, constructors?)
                .ok()
                .map(|(_, ty)| ty)
        }
        CoreExpr::UnaryOp { operator, operand } => match operator.as_str() {
            "-" => match infer_native_type_impl(operand, variables, functions, constructors) {
                Some(ty @ (NativeType::Int | NativeType::Float)) => Some(ty),
                _ => None,
            },
            "not" | "!" => (infer_native_type_impl(operand, variables, functions, constructors)
                == Some(NativeType::Bool))
            .then_some(NativeType::Bool),
            "~" => (infer_native_type_impl(operand, variables, functions, constructors)
                == Some(NativeType::Int))
            .then_some(NativeType::Int),
            _ => None,
        },
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => {
            let left_type = infer_native_type_impl(left, variables, functions, constructors);
            let right_type = infer_native_type_impl(right, variables, functions, constructors);
            if matches!(operator.as_str(), "==" | "!=")
                && ((is_empty_list(left) && matches!(right_type, Some(NativeType::ManagedRef(_))))
                    || (is_empty_list(right)
                        && matches!(left_type, Some(NativeType::ManagedRef(_))))
                    || matches!(
                        (left_type, right_type),
                        (Some(NativeType::ManagedRef(_)), Some(NativeType::Atom))
                            | (Some(NativeType::Atom), Some(NativeType::ManagedRef(_)))
                    ))
            {
                return Some(NativeType::Bool);
            }
            let left = left_type?;
            let right = right_type?;
            match operator.as_str() {
                "+" | "-" | "*" | "/"
                    if matches!(left, NativeType::Int | NativeType::Float)
                        && matches!(right, NativeType::Int | NativeType::Float) =>
                {
                    Some(if left == NativeType::Float || right == NativeType::Float {
                        NativeType::Float
                    } else {
                        NativeType::Int
                    })
                }
                "+" if left == NativeType::StringRef && right == NativeType::StringRef => {
                    Some(NativeType::StringRef)
                }
                "div" | "rem" if left == NativeType::Int && right == NativeType::Int => {
                    Some(NativeType::Int)
                }
                "&" | "^" | "|" | "<<" | ">>"
                    if left == NativeType::Int && right == NativeType::Int =>
                {
                    Some(NativeType::Int)
                }
                "==" | "!="
                    if super::equality::common_box(left, right).is_some()
                        || left == right
                            && (scalar_types::native_word_equality(left)
                                || managed_equality_semantic(left).is_some()) =>
                {
                    Some(NativeType::Bool)
                }
                "==" | "!=" | "<" | "<=" | ">" | ">="
                    if matches!(left, NativeType::Int | NativeType::Float)
                        && matches!(right, NativeType::Int | NativeType::Float) =>
                {
                    Some(NativeType::Bool)
                }
                "and" | "or" if left == NativeType::Bool && right == NativeType::Bool => {
                    Some(NativeType::Bool)
                }
                _ => None,
            }
        }
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let CorePattern::Var(name) = &binding.pattern else {
                    return None;
                };
                let ty = infer_native_type_impl(&binding.value, &locals, functions, constructors)?;
                locals.insert(name.clone(), ty);
            }
            infer_native_type_impl(body, &locals, functions, constructors)
        }
        CoreExpr::If { clauses } => {
            let mut types = clauses.iter().map(|clause| {
                infer_native_type_impl(&clause.body, variables, functions, constructors)
            });
            types
                .next()
                .flatten()
                .filter(|first| types.all(|ty| ty == Some(*first)))
        }
        CoreExpr::Case { clauses, .. } => {
            let mut types = clauses.iter().map(|clause| {
                infer_native_type_impl(&clause.body, variables, functions, constructors)
            });
            let direct = types
                .next()
                .flatten()
                .filter(|first| types.all(|ty| ty == Some(*first)));
            direct.or_else(|| {
                let constructors = constructors?;
                let core_variables = core_types_from_native(variables, constructors);
                let core_functions = core_types_from_native(functions, constructors)
                    .into_iter()
                    .map(|(identity, core_type)| (identity, std::sync::Arc::new(core_type)))
                    .collect();
                let core_type = super::super::structured_case::core_expr_type_with_constructors(
                    expr,
                    &core_variables,
                    &core_functions,
                    constructors,
                )?;
                NativeType::from_core_with_constructors(&core_type, constructors)
            })
        }
        CoreExpr::Cast { expr, target_type } => {
            let canonical_target = constructors.map_or_else(
                || target_type.clone(),
                |constructors| {
                    super::super::structured_case::canonical_control_type(
                        target_type.clone(),
                        constructors,
                    )
                },
            );
            let target_type = &canonical_target;
            if super::super::union_values::is_boxed(target_type) {
                return NativeType::from_core(target_type);
            }
            let target = NativeType::from_core(target_type);
            if let (Some(target), Some(constructors)) = (target, constructors) {
                match super::super::constructors::zero_field_managed_variant_layout(
                    expr,
                    target,
                    constructors,
                ) {
                    Ok(Some(_)) => return Some(target),
                    Err(_) => return None,
                    Ok(None) => {}
                }
            }
            // Option's nullary value can use a collection layout without an
            // entry in the application constructor inventory. Match lowering's
            // typed None handling instead of requiring an atom-to-atom cast.
            if matches!(expr.as_ref(), CoreExpr::Atom(_))
                && super::super::collection_values::is_none_option_value(expr, target_type)
            {
                return target;
            }
            if matches!(expr.as_ref(), CoreExpr::RecordConstruct { .. }) {
                return super::super::native_type_with_constructors(
                    Some(target_type),
                    &target_type.contract_text(),
                    constructors?,
                );
            }
            if matches!(expr.as_ref(), CoreExpr::Binary(_))
                && matches!(target_type, CoreType::Binary | CoreType::String)
            {
                return NativeType::from_core(target_type);
            }
            if matches!(
                expr.as_ref(),
                CoreExpr::List(_) | CoreExpr::Tuple(_) | CoreExpr::Map(_)
            ) {
                return NativeType::from_core(target_type);
            }
            if matches!(expr.as_ref(), CoreExpr::ConstructorCall { .. }) {
                return NativeType::from_core(target_type);
            }
            if let CoreType::Union(variants) = target_type {
                if super::super::collection_values::projected_tuple(
                    variants,
                    expr,
                    target,
                    constructors,
                    |producer| infer_native_type_impl(producer, variables, functions, constructors),
                )
                .is_some()
                {
                    return target;
                }
            }
            let source = infer_native_type_impl(expr, variables, functions, constructors)?;
            let target = target?;
            let erased = crate::runtime::native_image::managed::managed_erased_value_semantic_id()
                .ok()
                .map(NativeType::ManagedRef);
            (source == target || Some(source) == erased || Some(target) == erased).then_some(target)
        }
        _ => None,
    }
}

/// Recovers checked CoreIR types for native values whose source identities are
/// retained by scalar kinds or managed constructor layouts.
pub(in crate::compiler::native_ir) fn core_types_from_native<K>(
    values: &HashMap<K, NativeType>,
    constructors: &NativeConstructorLayouts,
) -> HashMap<K, CoreType>
where
    K: Clone + Eq + std::hash::Hash,
{
    values
        .iter()
        .filter_map(|(name, ty)| {
            core_type_from_native(*ty, constructors).map(|core| (name.clone(), core))
        })
        .collect()
}

/// Maps one compact native kind back to the checked type needed for lexical
/// case-pattern inference.
fn core_type_from_native(
    ty: NativeType,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    match ty {
        NativeType::Unit => Some(CoreType::unit()),
        NativeType::Int => Some(CoreType::Int),
        NativeType::Float => Some(CoreType::Float),
        NativeType::Bool => Some(CoreType::Bool),
        NativeType::Atom => Some(CoreType::Atom),
        NativeType::StringRef => Some(CoreType::String),
        NativeType::BytesRef => Some(CoreType::Named("Bytes".into())),
        NativeType::BinaryRef => Some(CoreType::Named("BitString".into())),
        NativeType::ManagedRef(_) => {
            super::super::constructors::result_core_type_for_native(ty, constructors)
        }
    }
}
