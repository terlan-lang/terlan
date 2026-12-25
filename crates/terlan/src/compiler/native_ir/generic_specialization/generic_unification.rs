//! Structural unification and substitution for generic specialization.

use crate::compiler::native_ir::standard_abi;
use std::collections::HashMap;

use super::super::expression::structural_option_payload;
use super::{computed_type_projection, contains_generic_parameter};
use crate::terlan_typeck::{CoreTupleTypeElem, CoreType};

/// Keep nominal mismatches local even for records with large nested layouts.
fn diagnostic_type(ty: &CoreType) -> String {
    match ty {
        CoreType::Struct { name, .. } => format!("Struct({name})"),
        CoreType::Apply { constructor, args } => {
            let arguments = args
                .iter()
                .map(diagnostic_type)
                .collect::<Vec<_>>()
                .join(",");
            format!("Apply({constructor};{arguments})")
        }
        _ => ty.contract_text(),
    }
}

pub(in crate::compiler::native_ir) fn unify(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    substitution: &mut HashMap<String, CoreType>,
) -> Result<(), String> {
    unify_inner(template, concrete, generic_params, substitution, None)
}

type AliasResolver<'a> = &'a dyn Fn(&CoreType) -> Option<CoreType>;

/// Overload inference precedes transparent alias lowering. A checked branch
/// may represent only a subset of the parameter's variants. The later ABI
/// comparison continues to require matching layouts.
pub(in crate::compiler::native_ir) fn unify_with_aliases(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    substitution: &mut HashMap<String, CoreType>,
    resolve: AliasResolver<'_>,
    budget: usize,
) -> Result<(), String> {
    unify_inner(
        template,
        concrete,
        generic_params,
        substitution,
        Some((resolve, budget)),
    )
}

fn unify_inner(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    substitution: &mut HashMap<String, CoreType>,
    expansion: Option<(AliasResolver<'_>, usize)>,
) -> Result<(), String> {
    require_resolved(template)?;
    require_resolved(concrete)?;
    unify_resolved(template, concrete, generic_params, substitution, expansion)
}

fn require_resolved(ty: &CoreType) -> Result<(), String> {
    if ty.contains_deferred() {
        return Err("unresolved intrinsic result cannot determine a generic argument".into());
    }
    Ok(())
}

/// Descent through the original types preserves the root check. Recheck
/// external evidence at alias and substitution boundaries before using it.
fn unify_resolved(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    substitution: &mut HashMap<String, CoreType>,
    expansion: Option<(AliasResolver<'_>, usize)>,
) -> Result<(), String> {
    let recurse = |left: &CoreType,
                   right: &CoreType,
                   params: &[String],
                   bindings: &mut HashMap<String, CoreType>| {
        unify_resolved(left, right, params, bindings, expansion)
    };
    // Before storage resolution, a checked callback parameter may still
    // be Callable while its value is already an arrow, even inside a tuple.
    // Keep both rows when comparing two declared Callable applications.
    match (template, concrete) {
        (CoreType::Apply { constructor, args }, CoreType::Arrow { .. }) => {
            if let Some(arrow) = super::super::standard_abi::callable_arrow(constructor, args) {
                return recurse(&arrow, concrete, generic_params, substitution);
            }
        }
        (CoreType::Arrow { .. }, CoreType::Apply { constructor, args }) => {
            if let Some(arrow) = super::super::standard_abi::callable_arrow(constructor, args) {
                return recurse(template, &arrow, generic_params, substitution);
            }
        }
        _ => {}
    }
    // Imported standard String identities and the primitive have the same
    // representation. Normalize before recording generic substitutions so
    // later arguments cannot disagree solely because they crossed an interface.
    if matches!(template, CoreType::Named(name) if CoreType::is_qualified_string_name(name)) {
        return recurse(&CoreType::String, concrete, generic_params, substitution);
    }
    if matches!(concrete, CoreType::Named(name) if CoreType::is_qualified_string_name(name)) {
        return recurse(template, &CoreType::String, generic_params, substitution);
    }
    // State-first inference can see the standard Unit representation before
    // it sees a value argument. Bind the same witness in either order.
    if matches!(concrete, CoreType::AtomLiteral(atom) if atom == "unit")
        || matches!(concrete, CoreType::Named(name) if matches!(name.as_str(), "Unit" | "std.core.Unit"))
    {
        return recurse(template, &CoreType::unit(), generic_params, substitution);
    }
    if matches!(template, CoreType::AtomLiteral(atom) if atom == "unit") {
        return recurse(&CoreType::unit(), concrete, generic_params, substitution);
    }
    if matches!(template, CoreType::String | CoreType::Binary)
        && (concrete.js_string_literal().is_some()
            || matches!(concrete, CoreType::Named(name)
                if crate::support::js_binding_registry::has_string_identity(canonical_nominal_name(name))))
    {
        return Ok(());
    }
    if let CoreType::Named(name) = template {
        if generic_params.iter().any(|parameter| parameter == name) {
            if concrete == template {
                return Ok(());
            }
            let previous = substitution.get(name);
            if let Some(previous) = previous {
                if previous == concrete {
                    return Ok(());
                }
                require_resolved(previous)?;
                if let Some(shared) =
                    super::super::dynamic_return::shared_open_join(previous, concrete)
                {
                    substitution.insert(name.clone(), shared);
                    return Ok(());
                }
            }
            return match previous {
                // An explicit open source argument and its proven storage
                // representation identify the same specialization.
                Some(previous) if super::super::dynamic_return::matches_open_storage(previous, concrete) => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
                Some(previous) if super::super::dynamic_return::matches_open_storage(concrete, previous) => Ok(()),
                Some(CoreType::Never) => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
                Some(previous)
                    if is_bottom_list_argument(previous) && super::super::standard_abi::list_element(concrete).is_some() =>
                {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
                Some(previous)
                    if is_bottom_list_argument(concrete) && super::super::standard_abi::list_element(previous).is_some() =>
                {
                    Ok(())
                }
                Some(_) if concrete == &CoreType::Never => Ok(()),
                Some(previous) if accepts_resolved_type(previous, concrete) => Ok(()),
                Some(previous) if accepts_resolved_type(concrete, previous) => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
                // Both directions already failed, so a second equivalence
                // check cannot recover a match.
                Some(previous) if !accepts_js_callable(previous, concrete) => Err(format!(
                    "error[native_ir.generic_unification]: `{name}` has incompatible concrete types `{}` and `{}`",
                    diagnostic_type(previous),
                    diagnostic_type(concrete)
                )),
                Some(_) => Ok(()),
                None => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
            };
        }
    }
    if let (Some((expected, result)), Some((actual, concrete_result))) = (
        js_variadic_signature(template),
        js_variadic_signature(concrete),
    ) {
        if crate::terlan_typeck::type_system::js_variadic_accepts_never_arguments(expected, actual)
        {
            return recurse(result, concrete_result, generic_params, substitution);
        }
    }
    if let Some(operands) = js_intersection_operands(template) {
        if js_intersection_operands(concrete).is_none() {
            for operand in operands {
                let expected = substitute(operand, generic_params, substitution);
                if !matches!(&expected, CoreType::Named(name) if canonical_nominal_name(name) == "std.js.Unknown")
                {
                    recurse(operand, concrete, generic_params, substitution)?;
                }
            }
            return Ok(());
        }
    }
    if let CoreType::Apply { constructor, args } = template {
        if generic_params.contains(constructor) {
            // Mirror checked F[T] inference. A unary F matched against Pair[K, V]
            // retains Pair[K] as its constructor and binds T to V.
            let application = match concrete {
                CoreType::Apply { constructor, args } => {
                    Some((constructor.as_str(), args.as_slice()))
                }
                CoreType::List(item) => {
                    Some(("std.collections.List", std::slice::from_ref(item.as_ref())))
                }
                _ => None,
            };
            if let Some((owner, actual)) = application {
                let Some(split) = actual.len().checked_sub(args.len()) else {
                    return Err(format!("error[native_ir.generic_unification]: constructor `{owner}` has too few arguments for `{constructor}`"));
                };
                let head = if split == 0 {
                    CoreType::Named(owner.to_owned())
                } else {
                    CoreType::Apply {
                        constructor: owner.to_owned(),
                        args: actual[..split].to_vec(),
                    }
                };
                let mut trial = substitution.clone();
                recurse(
                    &CoreType::Named(constructor.clone()),
                    &head,
                    generic_params,
                    &mut trial,
                )?;
                for (left, right) in args.iter().zip(&actual[split..]) {
                    recurse(left, right, generic_params, &mut trial)?;
                }
                *substitution = trial;
                return Ok(());
            }
        }
        if computed_type_projection(constructor).is_some() {
            // Explicit type arguments can resolve a projection whose result
            // cannot itself be used to infer those same arguments.
            let expected = substitute(template, generic_params, substitution);
            require_resolved(&expected)?;
            if !matches!(&expected, CoreType::Apply { constructor: name, .. } if name == constructor)
            {
                if constructor == crate::support::js_binding_registry::RECORD_WRITE_INDEX
                    && write_value_is_assignable(&expected, concrete)
                {
                    return Ok(());
                }
                return recurse(&expected, concrete, generic_params, substitution);
            }
        }
    }
    if js_intersection_operands(template).is_none() {
        if let Some(operands) = js_intersection_operands(concrete) {
            let mut pending = operands.iter().collect::<Vec<_>>();
            let mut matched = None;
            while let Some(operand) = pending.pop() {
                if let Some(nested) = js_intersection_operands(operand) {
                    pending.extend(nested);
                    continue;
                }
                let mut trial = substitution.clone();
                if recurse(template, operand, generic_params, &mut trial).is_ok() {
                    if matched.as_ref().is_some_and(|previous| previous != &trial) {
                        return Err(format!(
                            "error[native_ir.generic_unification]: intersection operands infer different type arguments for `{}`",
                            template.contract_text(),
                        ));
                    }
                    matched = Some(trial);
                }
            }
            if let Some(matched) = matched {
                *substitution = matched;
                return Ok(());
            }
        }
    }
    // A provider head and an imported field may expose opposite sides of
    // the same transparent alias. Unify their payloads in the original
    // direction so only the template supplies generic binders.
    if let (Some(left), Some(right)) = (
        option_payload(template),
        structural_option_payload(concrete),
    ) {
        return recurse(left, right, generic_params, substitution);
    }
    if let (Some(left), Some(right)) = (
        structural_option_payload(template),
        option_payload(concrete),
    ) {
        return recurse(left, right, generic_params, substitution);
    }
    if let (Some(payload), Some(variant)) = (option_payload(template), option_variant(concrete)) {
        return match variant {
            OptionVariant::Present(value) => recurse(payload, value, generic_params, substitution),
            OptionVariant::Absent => Ok(()),
        };
    }
    match (template, concrete) {
        (_, CoreType::Never) => Ok(()),
        _ if super::accepts_literal(template, concrete) => Ok(()),
        (CoreType::Atom | CoreType::String | CoreType::Binary, CoreType::Union(arms)) => {
            for arm in arms {
                recurse(template, arm, generic_params, substitution)?;
            }
            Ok(())
        }
        (
            CoreType::Apply {
                constructor: a,
                args: x,
            },
            CoreType::Apply {
                constructor: b,
                args: y,
            },
        ) if same_constructor(a, b) && x.len() == y.len() => {
            for (left, right) in x.iter().zip(y) {
                recurse(left, right, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::Apply { constructor, args }, concrete)
            if erased_message_payload(constructor, args).is_some() =>
        {
            recurse(
                erased_message_payload(constructor, args).expect("checked message payload"),
                concrete,
                generic_params,
                substitution,
            )
        }
        (concrete, CoreType::Apply { constructor, args })
            if erased_message_payload(constructor, args).is_some() =>
        {
            recurse(
                concrete,
                erased_message_payload(constructor, args).expect("checked message payload"),
                generic_params,
                substitution,
            )
        }
        (CoreType::Apply { .. }, CoreType::Arrow { return_type, .. })
            if js_variadic_result(template).is_some() =>
        {
            recurse(
                js_variadic_result(template).expect("checked JavaScript function"),
                return_type,
                generic_params,
                substitution,
            )
        }
        (CoreType::List(left), CoreType::List(right)) => {
            recurse(left, right, generic_params, substitution)
        }
        (CoreType::Apply { constructor, args }, CoreType::List(element))
            if crate::compiler::native_ir::standard_abi::list(constructor) && args.len() == 1 =>
        {
            recurse(&args[0], element, generic_params, substitution)
        }
        (CoreType::List(element), CoreType::Apply { constructor, args })
            if crate::compiler::native_ir::standard_abi::list(constructor) && args.len() == 1 =>
        {
            recurse(element, &args[0], generic_params, substitution)
        }
        (
            CoreType::Arrow {
                params: left_params,
                return_type: left_return,
            },
            CoreType::Arrow {
                params: right_params,
                return_type: right_return,
            },
        ) if left_params.len() == right_params.len() => {
            for (left, right) in left_params.iter().zip(right_params) {
                recurse(left, right, generic_params, substitution)?;
            }
            recurse(left_return, right_return, generic_params, substitution)
        }
        (CoreType::Tuple(left), CoreType::Tuple(right)) if left.len() == right.len() => {
            for (left, right) in left.iter().zip(right) {
                let left = match left {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                let right = match right {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                recurse(left, right, generic_params, substitution)?;
            }
            Ok(())
        }
        // A callback can return only some of the declared failure atoms.
        // They share the atom ABI, even when nested in a constructor payload.
        // A boxed union still needs its own layout and discriminants.
        (CoreType::Union(domain), CoreType::Union(subset))
            if !subset.is_empty()
                && domain
                    .iter()
                    .all(|arm| matches!(arm, CoreType::AtomLiteral(_)))
                && subset.iter().all(|arm| domain.contains(arm)) =>
        {
            Ok(())
        }
        (CoreType::Union(left), CoreType::Union(right))
            if left.len() == right.len()
                || (expansion.is_some() && !right.is_empty() && right.len() < left.len()) =>
        {
            if left == right {
                return Ok(());
            }
            if left.len() == right.len()
                && !contains_generic_parameter(template, generic_params)
                && !contains_generic_parameter(concrete, generic_params)
                && equivalent_union_arms(left, right)
            {
                return Ok(());
            }
            let mut trial = substitution.clone();
            if left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| recurse(left, right, generic_params, &mut trial).is_ok())
            {
                *substitution = trial;
                return Ok(());
            }
            let mut trial = substitution.clone();
            for arm in right {
                recurse(template, arm, generic_params, &mut trial)?;
            }
            *substitution = trial;
            Ok(())
        }
        (CoreType::Union(variants), concrete) => {
            let mut best = None;
            for (index, variant) in variants.iter().enumerate() {
                let mut trial = substitution.clone();
                if recurse(variant, concrete, generic_params, &mut trial).is_ok() {
                    let added = trial.len().saturating_sub(substitution.len());
                    if best.as_ref().is_none_or(|(best_added, best_index, _)| {
                        (added, index) < (*best_added, *best_index)
                    }) {
                        best = Some((added, index, trial));
                    }
                }
            }
            let Some((_, _, selected)) = best else {
                return Err(format!(
                    "error[native_ir.generic_unification]: `{}` does not contain `{}`",
                    template.contract_text(),
                    concrete.contract_text()
                ));
            };
            *substitution = selected;
            Ok(())
        }
        (CoreType::Map(left), CoreType::Map(right)) if left.len() == right.len() => {
            // Imported structural records can declare the same fields in a
            // different order. Keep the common ordered case allocation-free.
            let mut by_key = left
                .iter()
                .zip(right)
                .any(|(a, b)| a.key != b.key)
                .then(|| {
                    right
                        .iter()
                        .map(|field| (field.key.as_str(), field))
                        .collect::<HashMap<_, _>>()
                });
            for (left, positional) in left.iter().zip(right) {
                let right = match &mut by_key {
                    None => positional,
                    Some(fields) => fields.remove(left.key.as_str()).ok_or_else(|| {
                        format!(
                            "error[native_ir.generic_unification]: missing map field `{}`",
                            left.key
                        )
                    })?,
                };
                if left.operator != right.operator {
                    return Err(format!(
                        "error[native_ir.generic_unification]: map field `{}` expects `{}`, got `{}`",
                        left.key, left.operator, right.operator
                    ));
                }
                recurse(&left.value, &right.value, generic_params, substitution)?;
            }
            Ok(())
        }
        (
            CoreType::Struct {
                name: left_name,
                fields: left,
            },
            CoreType::Struct {
                name: right_name,
                fields: right,
            },
        ) if canonical_nominal_name(left_name) == canonical_nominal_name(right_name)
            && left.len() == right.len() =>
        {
            for (left, right) in left.iter().zip(right.iter()) {
                if left.name != right.name || left.is_private != right.is_private {
                    return Err(format!(
                        "error[native_ir.generic_unification]: struct field `{}` does not match `{}`",
                        left.name, right.name
                    ));
                }
                recurse(&left.ty, &right.ty, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::Struct { name, .. }, CoreType::Named(concrete))
        | (CoreType::Named(concrete), CoreType::Struct { name, .. })
            if canonical_nominal_name(name) == canonical_nominal_name(concrete) =>
        {
            Ok(())
        }
        (CoreType::Named(left), CoreType::Named(right))
            if canonical_nominal_name(left) == canonical_nominal_name(right)
                || (CoreType::is_unit_name(left) && CoreType::is_unit_name(right)) =>
        {
            Ok(())
        }
        _ if template == concrete => Ok(()),
        _ => {
            // Defer expansion until after matching binders and equal heads.
            // This preserves the declared identity of a payload while exposing
            // only the union or tag needed at this point in the comparison.
            if let Some((resolve, remaining)) = expansion {
                if let Some(budget) = remaining.checked_sub(1) {
                    let next = Some((resolve, budget));
                    if let Some(body) = resolve(template) {
                        require_resolved(&body)?;
                        return unify_resolved(&body, concrete, generic_params, substitution, next);
                    }
                    if let Some(body) = resolve(concrete) {
                        require_resolved(&body)?;
                        return unify_resolved(template, &body, generic_params, substitution, next);
                    }
                }
            }
            Err(format!(
                "error[native_ir.generic_unification]: `{}` does not match `{}`",
                diagnostic_type(template),
                diagnostic_type(concrete)
            ))
        }
    }
}

pub(super) fn option_payload(ty: &CoreType) -> Option<&CoreType> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    let [value] = args.as_slice() else {
        return None;
    };
    standard_abi::option(constructor).then_some(value)
}

pub(super) enum OptionVariant<'a> {
    Present(&'a CoreType),
    Absent,
}

/// A present value has one payload. An absent value cannot infer one.
pub(super) fn option_variant(ty: &CoreType) -> Option<OptionVariant<'_>> {
    match ty {
        CoreType::AtomLiteral(tag) if tag == "none" => Some(OptionVariant::Absent),
        CoreType::Apply { constructor, args }
            if matches!(constructor.as_str(), "Some" | "std.core.Option.Some")
                && args.len() == 1 =>
        {
            Some(OptionVariant::Present(&args[0]))
        }
        CoreType::Tuple(elements) => {
            let [CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag)), value] = elements.as_slice()
            else {
                return None;
            };
            if tag != "some" {
                return None;
            }
            match value {
                CoreTupleTypeElem::Type(ty) => Some(OptionVariant::Present(ty)),
                CoreTupleTypeElem::Field { name, ty } if name == "value" => {
                    Some(OptionVariant::Present(ty))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn accepts_resolved_type(expected: &CoreType, actual: &CoreType) -> bool {
    unify_resolved(expected, actual, &[], &mut HashMap::new(), None).is_ok()
}

fn is_bottom_list_argument(ty: &CoreType) -> bool {
    super::super::standard_abi::list_element(ty) == Some(&CoreType::Never)
}

/// The checked write is structural. A value may carry the fields required by
/// multiple possible keys without having the same layout as any single field.
fn write_value_is_assignable(expected: &CoreType, actual: &CoreType) -> bool {
    use crate::support::record_property_projection::ProjectionField;
    if let Some(operands) = js_intersection_operands(expected) {
        return operands
            .iter()
            .all(|operand| write_value_is_assignable(operand, actual));
    }
    match (expected, actual) {
        (_, CoreType::Never) => true,
        (_, CoreType::Union(arms)) => arms
            .iter()
            .all(|arm| write_value_is_assignable(expected, arm)),
        (CoreType::Union(arms), _) => arms
            .iter()
            .any(|arm| write_value_is_assignable(arm, actual)),
        (CoreType::Map(fields), _) => fields.iter().all(|field| {
            let unquoted = serde_json::from_str::<String>(&field.key).ok();
            let key = unquoted.as_deref().unwrap_or(&field.key);
            let required = field.operator == ":";
            match super::templates::projection_field(actual, Some(key)) {
                Some(ProjectionField::Named {
                    value,
                    required: present,
                }) => (!required || present) && write_value_is_assignable(&field.value, &value),
                Some(ProjectionField::Index(value)) => {
                    !required && write_value_is_assignable(&field.value, &value)
                }
                Some(ProjectionField::EmptyRecord | ProjectionField::Missing) => !required,
                None => false,
            }
        }),
        _ => unify(expected, actual, &[], &mut HashMap::new()).is_ok(),
    }
}

fn erased_message_payload<'a>(constructor: &str, args: &'a [CoreType]) -> Option<&'a CoreType> {
    let [payload] = args else {
        return None;
    };
    matches!(constructor, "std.vm.Message.Message" | "std.vm.Message").then_some(payload)
}

fn js_variadic_result(ty: &CoreType) -> Option<&CoreType> {
    let (domain, result) = js_variadic_signature(ty)?;
    matches!(domain, "AnyArguments" | "NeverArguments").then_some(result)
}

fn js_intersection_operands(ty: &CoreType) -> Option<&[CoreType; 2]> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    if canonical_nominal_name(constructor) != "std.js.Intersection" {
        return None;
    }
    args.as_slice().try_into().ok()
}

fn js_variadic_signature(ty: &CoreType) -> Option<(&str, &CoreType)> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    let [CoreType::Named(domain), result] = args.as_slice() else {
        return None;
    };
    if canonical_nominal_name(constructor) != "std.js.Callable.VariadicFunction" {
        return None;
    }
    Some((
        canonical_nominal_name(domain).strip_prefix("std.js.Callable.")?,
        result,
    ))
}

fn accepts_js_callable(expected: &CoreType, actual: &CoreType) -> bool {
    let CoreType::Arrow { return_type, .. } = actual else {
        return false;
    };
    if let CoreType::Union(arms) = expected {
        return arms.iter().any(|arm| accepts_js_callable(arm, actual));
    }
    js_variadic_result(expected)
        .is_some_and(|result| unify(result, return_type, &[], &mut HashMap::new()).is_ok())
}

/// Normalizes a default nominal whose internal Core spelling repeats the
/// module leaf (`pkg.State.State`) while its public type path is `pkg.State`.
fn canonical_nominal_name(name: &str) -> &str {
    if super::super::standard_abi::bytes(name) {
        return "std.vm.Bytes";
    }
    let Some((owner, leaf)) = name.rsplit_once('.') else {
        return name;
    };
    if owner.rsplit('.').next() == Some(leaf) {
        owner
    } else {
        name
    }
}

/// A short name can still occur in a provider's own templates. Two known
/// providers must agree, including for the fixed prefix of a partial application.
fn same_constructor(left: &str, right: &str) -> bool {
    if left.contains('.') && right.contains('.') {
        canonical_nominal_name(left) == canonical_nominal_name(right)
    } else {
        left.rsplit('.').next() == right.rsplit('.').next()
    }
}

/// Reuses ordinary unification equivalence for repeated generic witnesses.
/// In particular, a recursive type's nominal anchor and its one-layer struct
/// view are the same concrete type even though their CoreIR trees differ.
fn equivalent_concrete_types(left: &CoreType, right: &CoreType) -> bool {
    if left == right {
        return true;
    }
    let mut left_to_right = HashMap::new();
    let mut right_to_left = HashMap::new();
    unify(left, right, &[], &mut left_to_right).is_ok()
        && unify(right, left, &[], &mut right_to_left).is_ok()
}

fn equivalent_union_arms(left: &[CoreType], right: &[CoreType]) -> bool {
    let mut unmatched = right.iter().collect::<Vec<_>>();
    for arm in left {
        let Some(index) = unmatched
            .iter()
            .position(|candidate| equivalent_concrete_types(arm, candidate))
        else {
            return false;
        };
        unmatched.swap_remove(index);
    }
    unmatched.is_empty()
}

/// Uses the declaration's argument type when a checked value occupies only
/// part of a known union. The specialization and the call then share its ABI.
pub(super) fn contextual_union_argument(
    expected: CoreType,
    actual: CoreType,
    generic_params: &[String],
) -> CoreType {
    let CoreType::Union(_) = &expected else {
        return actual;
    };
    if expected == actual || contains_generic_parameter(&expected, generic_params) {
        return actual;
    }
    // A selected constructor carries only one arm. Project the complete
    // declared union onto the same checked storage before comparing arms,
    // preserving the other alternatives and their labels.
    let mut projected = expected;
    if actual.any_type(super::super::dynamic_return::is_open_storage) {
        super::super::dynamic_return::prepare_nested_record_storage(&mut projected, |_, _| {});
    }
    let CoreType::Union(expected_arms) = &projected else {
        return actual;
    };
    let actual_arms = match &actual {
        CoreType::Union(arms) => arms.as_slice(),
        _ => std::slice::from_ref(&actual),
    };
    if actual_arms.iter().all(|actual| {
        expected_arms
            .iter()
            .any(|expected| equivalent_concrete_types(expected, actual))
    }) {
        projected
    } else {
        actual
    }
}

pub(in crate::compiler::native_ir) fn substitute(
    ty: &CoreType,
    generic_params: &[String],
    values: &HashMap<String, CoreType>,
) -> CoreType {
    match ty {
        CoreType::Named(name) if generic_params.iter().any(|parameter| parameter == name) => {
            values.get(name).cloned().unwrap_or_else(|| ty.clone())
        }
        CoreType::Apply { constructor, args } => {
            let args = args
                .iter()
                .map(|ty| substitute(ty, generic_params, values))
                .collect::<Vec<_>>();
            if generic_params.contains(constructor) {
                match values.get(constructor) {
                    Some(CoreType::Named(name))
                        if super::super::standard_abi::list(name) && args.len() == 1 =>
                    {
                        return CoreType::List(Box::new(args[0].clone()));
                    }
                    Some(CoreType::Named(name)) => {
                        return CoreType::Apply {
                            constructor: name.clone(),
                            args,
                        }
                    }
                    Some(CoreType::Apply {
                        constructor,
                        args: prefix,
                    }) => {
                        let mut applied = prefix.clone();
                        applied.extend(args);
                        return CoreType::Apply {
                            constructor: constructor.clone(),
                            args: applied,
                        };
                    }
                    _ => {}
                }
            }
            let projection = computed_type_projection(constructor).filter(|_| {
                !args
                    .iter()
                    .any(|arg| contains_generic_parameter(arg, generic_params))
            });
            if let Some(projected) = projection.and_then(|project| project(&args)) {
                return projected;
            }
            CoreType::Apply {
                constructor: constructor.clone(),
                args,
            }
        }
        _ => ty.map_children(|child| substitute(child, generic_params, values)),
    }
}

#[cfg(test)]
#[path = "generic_unification_inline_test.rs"]
mod tests;
