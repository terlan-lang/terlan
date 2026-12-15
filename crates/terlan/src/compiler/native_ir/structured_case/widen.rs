//! Rebuild closed tagged values when a control join introduces additional arms.

use super::tagged_union::tagged_union_variant;
use super::{tuple_element_type, CoreExpr, CorePattern, CoreTupleTypeElem, CoreType};
use crate::terlan_typeck::CoreCaseClause;

/// Explicitly imported standard Results can keep their application spelling
/// even when a sibling branch returns a transparent constructor.
pub(super) fn expand_result(ty: &CoreType) -> Option<CoreType> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    if !matches!(
        constructor.as_str(),
        "Result" | "std.core.Result" | "std.core.Result.Result"
    ) {
        return None;
    }
    let [ok, error] = args.as_slice() else {
        return None;
    };
    let variant = |tag: &str, name: &str, ty: &CoreType| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.to_owned())),
            CoreTupleTypeElem::Field {
                name: name.to_owned(),
                ty: ty.clone(),
            },
        ])
    };
    Some(CoreType::Union(vec![
        variant("ok", "value", ok),
        variant("error", "reason", error),
    ]))
}

/// The wider union owns a different layout and may number its variants
/// differently. Match the original once, then construct the selected arm
/// under the destination identity. Never relabel a stored managed value.
pub(in crate::compiler::native_ir) fn widen_control_value(
    value: &CoreExpr,
    source: &CoreType,
    target: &CoreType,
) -> Option<CoreExpr> {
    let CoreType::Union(dest) = target else {
        return None;
    };
    let expanded = expand_result(source);
    let CoreType::Union(variants) = expanded.as_ref().unwrap_or(source) else {
        return None;
    };
    if variants.is_empty()
        || variants.len() >= dest.len()
        || !dest.iter().all(super::type_support::is_tagged_variant)
    {
        return None;
    }
    let mut clauses = Vec::with_capacity(variants.len());
    let mut tags = std::collections::HashSet::new();
    for variant in variants {
        let (tag, fields) = tagged_union_variant(variant)?;
        if !tags.insert(tag) {
            return None;
        }
        let name = super::super::collection_values::tagged_variant_name(tag)?;
        if tag != "error" && crate::terlan_syntax::type_name_to_atom_payload(&name) != tag {
            return None;
        }
        let mut matching = dest
            .iter()
            .filter_map(tagged_union_variant)
            .filter(|(candidate, _)| *candidate == tag);
        let (_, payloads) = matching.next()?;
        if matching.next().is_some()
            || payloads.len() != fields.len()
            || !fields
                .iter()
                .zip(payloads)
                .all(|(a, b)| tuple_element_type(a) == tuple_element_type(b))
        {
            return None;
        }
        let vars = (0..fields.len())
            .map(|i| format!("$native_join_field_{i}"))
            .collect::<Vec<_>>();
        clauses.push(CoreCaseClause {
            binding_success: false,
            pattern: CorePattern::Constructor {
                name: name.clone(),
                constructor_identity: None,
                args: vars.iter().cloned().map(CorePattern::Var).collect(),
            },
            guard: None,
            body: CoreExpr::ConstructorCall {
                constructor: name,
                constructor_identity: None,
                type_args: Vec::new(),
                args: vars.into_iter().map(CoreExpr::Var).collect(),
            },
        });
    }
    Some(CoreExpr::Case {
        scrutinee: Box::new(value.clone()),
        clauses,
    })
}
