//! Select the checked member before projecting any payload of a boxed union.

use super::super::{
    collection_intrinsic_specialization::map_elements, generic_specialization::indexed_union,
    union_values,
};
use super::*;
use crate::terlan_typeck::CoreMapPatternField;

/// Resolve all required keys on one member. Field positions may differ
/// even when two alternatives bind the same name to the same type.
pub(in crate::compiler::native_ir) fn keyed_members<'a>(
    union: &'a CoreType,
    fields: &[CoreMapPatternField],
) -> Vec<&'a CoreType> {
    let CoreType::Union(members) = union else {
        return vec![];
    };
    members
        .iter()
        .filter(|ty| accepts_keys(ty, fields))
        .collect()
}

fn accepts_keys(ty: &CoreType, fields: &[CoreMapPatternField]) -> bool {
    match ty {
        CoreType::Map(entries) => fields.iter().all(|field| {
            entries
                .iter()
                .any(|entry| entry.key == field.key && accepts_value(&entry.value, &field.value))
        }),
        _ => map_elements(ty).is_some_and(|(key, value)| {
            fields.iter().all(|field| {
                (matches!(key, CoreType::String)
                    || (matches!(key, CoreType::Int) && field.key.parse::<i64>().is_ok()))
                    && accepts_value(value, &field.value)
            })
        }),
    }
}

fn accepts_value(ty: &CoreType, pattern: &CorePattern) -> bool {
    if let CoreType::Union(members) = ty {
        return members.iter().any(|member| accepts_value(member, pattern));
    }
    match pattern {
        CorePattern::Alias { pattern, .. } => accepts_value(ty, pattern),
        CorePattern::Map(fields) => accepts_keys(ty, fields),
        CorePattern::List(_) | CorePattern::ListCons { .. } => {
            super::super::generic_specialization::list_variant(ty).is_some()
        }
        _ if type_excludes_pattern(pattern, Some(ty)) => false,
        _ => literal_kind(pattern)
            .is_none_or(|kind| native_core_type(ty).is_ok_and(|native| native == kind)),
    }
}

pub(super) fn member_plan(
    pattern: &CorePattern,
    value: &NativeExpr,
    value_type: NativeType,
    union: &CoreType,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<Option<PatternPlan>, String> {
    let members = match pattern {
        CorePattern::Map(fields) => keyed_members(union, fields),
        CorePattern::List(_) | CorePattern::ListCons { .. } => {
            vec![list_variant_type(Some(union))?]
        }
        _ if literal_kind(pattern).is_some() => Vec::new(),
        _ => return Ok(None),
    };
    project_members(
        pattern,
        value,
        value_type,
        union,
        &members,
        constructors,
        depth,
    )
    .map(Some)
}

/// Retain the source discriminants while selecting a subset of a boxed union.
pub(super) fn project_members(
    pattern: &CorePattern,
    value: &NativeExpr,
    value_type: NativeType,
    union: &CoreType,
    members: &[&CoreType],
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let semantic = managed_semantic(value_type)?;
    let mut plans = Vec::new();
    for (kind, layout) in union_values::layouts(union)? {
        let member = members
            .iter()
            .copied()
            .find(|ty| native_core_type(ty).ok() == Some(kind));
        if member.is_none() && literal_kind(pattern) != Some(kind) {
            continue;
        }
        let discriminant = layout.discriminant().ok_or_else(|| {
            "error[native_ir.union_layout]: boxed member has no discriminant".to_string()
        })?;
        let selected = NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_managed_variant_is_operation(semantic, discriminant)),
            args: vec![value.clone()],
        };
        let payload = project(value.clone(), semantic, 0, kind)?;
        let mut plan = pattern_plan(pattern, payload, kind, member, constructors, depth)?;
        plan.predicate = bool_and(selected, plan.predicate);
        plans.push(plan);
    }
    if plans.is_empty() && matches!(pattern, CorePattern::Map(_)) {
        return Err("error[native_ir.map_pattern_type]: no checked keyed member".into());
    }
    join(plans)
}

/// A binding is read only after its complete alternative matched. A shared
/// key may occupy different offsets or carry different native payloads.
fn join(mut plans: Vec<PatternPlan>) -> Result<PatternPlan, String> {
    match plans.len() {
        0 => {
            return Ok(PatternPlan {
                predicate: NativeExpr::Bool(false),
                bindings: vec![],
            })
        }
        1 => return Ok(plans.pop().unwrap()),
        _ => {}
    }
    let mut bindings = Vec::new();
    for (index, first) in plans[0].bindings.iter().enumerate() {
        let joined = indexed_union(plans.iter().map(|plan| {
            let binding = plan.bindings.get(index)?;
            (binding.name == first.name)
                .then(|| binding.core_ty.clone())
                .flatten()
        }))
        .ok_or("error[native_ir.union_binding]: missing checked pattern binding")?;
        let ty = native_core_type(&joined)?;
        let mut clauses = Vec::with_capacity(plans.len());
        for plan in &plans {
            let binding = &plan.bindings[index];
            let mut field = binding.value.clone();
            if binding.ty != ty {
                field = union_values::box_member(&joined, binding.ty, field)?;
            }
            clauses.push((plan.predicate.clone(), field));
        }
        bindings.push(PatternBinding {
            name: first.name.clone(),
            value: NativeExpr::If { clauses },
            ty,
            core_ty: Some(joined),
        });
    }
    let predicate = plans
        .into_iter()
        .map(|plan| plan.predicate)
        .reduce(bool_or)
        .unwrap();
    Ok(PatternPlan {
        predicate,
        bindings,
    })
}
