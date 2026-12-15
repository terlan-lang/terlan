//! Materializes propagated tagged values in their checked result layout.

use super::{CallableTemplates, CoreExpr, CorePattern, CoreTupleTypeElem, CoreType};
use crate::terlan_typeck::CoreCaseClause;

/// A propagated error can retain its payload while its enclosing sum changes
/// identity (for example Result[Int, E] to Result[Bool, E]). Rebuild compatible
/// structural variants using their fields, without calling source constructors
/// again or allowing incompatible payloads to acquire a new representation.
pub(super) fn specialize_fallback(
    clauses: &mut Vec<CoreCaseClause>,
    source: &CoreType,
    expected: &CoreType,
    templates: &CallableTemplates,
    module: &str,
) {
    let Some(last) = clauses.last() else { return };
    let CorePattern::Var(name) = &last.pattern else {
        return;
    };
    if super::super::case_lowering::is_literal_pattern_name(name) {
        return;
    }
    if last.guard.is_some() || !matches!(&last.body, CoreExpr::Var(value) if value == name) {
        return;
    }
    let source = templates.pattern_type(source, module);
    let expected = templates.pattern_type(expected, module);
    if clauses[..clauses.len() - 1]
        .iter()
        .any(|clause| clause.guard.is_none() && irrefutable(&clause.pattern, &source))
    {
        clauses.pop();
        return;
    }
    if source == expected {
        return;
    }
    let CoreType::Union(variants) = &source else {
        return;
    };
    let mut replacements = Vec::new();
    for (index, variant) in variants.iter().enumerate() {
        if !super::super::structured_case::control_type_covers(&expected, variant) {
            continue;
        }
        let Some((pattern, body)) = rebuild(variant, index) else {
            return;
        };
        replacements.push(CoreCaseClause {
            binding_success: false,
            pattern,
            guard: None,
            body,
        });
    }
    if replacements.is_empty() {
        return;
    }
    clauses.pop();
    clauses.extend(replacements);
}

fn irrefutable(pattern: &CorePattern, ty: &CoreType) -> bool {
    match (pattern, ty) {
        (CorePattern::Wildcard, _) => true,
        (CorePattern::Var(name), _) => !super::super::case_lowering::is_literal_pattern_name(name),
        (CorePattern::Alias { pattern, .. }, _) => irrefutable(pattern, ty),
        (CorePattern::Atom(value), CoreType::AtomLiteral(expected)) => value == expected,
        (CorePattern::Tuple(patterns), CoreType::Tuple(elements)) => {
            patterns.len() == elements.len()
                && patterns.iter().zip(elements).all(|(pattern, element)| {
                    let ty = match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    };
                    irrefutable(pattern, ty)
                })
        }
        (
            CorePattern::Constructor {
                name,
                constructor_identity,
                args,
            },
            CoreType::Tuple(_),
        ) => super::pattern_types::constructor_argument_types(
            ty,
            constructor_identity.as_deref().unwrap_or(name),
        )
        .is_some_and(|fields| {
            args.len() == fields.len()
                && args
                    .iter()
                    .zip(fields)
                    .all(|(pattern, ty)| irrefutable(pattern, ty))
        }),
        _ => false,
    }
}

fn rebuild(variant: &CoreType, ordinal: usize) -> Option<(CorePattern, CoreExpr)> {
    if let CoreType::AtomLiteral(atom) = variant {
        return Some((
            CorePattern::Atom(atom.clone()),
            CoreExpr::Atom(atom.clone()),
        ));
    }
    let CoreType::Tuple(elements) = variant else {
        return None;
    };
    let (head, fields) = elements.split_first()?;
    let head = match head {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    };
    let CoreType::AtomLiteral(tag) = head else {
        return None;
    };
    let mut patterns = vec![CorePattern::Atom(tag.clone())];
    let mut values = vec![CoreExpr::Atom(tag.clone())];
    for index in 0..fields.len() {
        let name = format!("$native_propagated_{ordinal}_{index}");
        patterns.push(CorePattern::Var(name.clone()));
        values.push(CoreExpr::Var(name));
    }
    Some((CorePattern::Tuple(patterns), CoreExpr::Tuple(values)))
}
