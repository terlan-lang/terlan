//! Shared lexical type binding for specialization, collections and structured control.

use std::collections::HashMap;

use crate::compiler::native_ir::{
    collection_intrinsic_specialization::{list_element, named_field_type},
    standard_abi,
};
use crate::terlan_typeck::{CorePattern, CoreTupleTypeElem, CoreType};

#[cfg(test)]
#[path = "pattern_types_test.rs"]
mod tests;

/// Enters a lambda's lexical scope, hiding outer names even when parameter
/// inference is deferred. Known annotations then restore only checked types.
pub(in crate::compiler::native_ir) fn lambda_type_scope(
    params: &[CorePattern],
    parameter_types: &[Option<CoreType>],
    variables: &HashMap<String, CoreType>,
) -> HashMap<String, CoreType> {
    let mut locals = variables.clone();
    for (index, pattern) in params.iter().enumerate() {
        for name in super::super::expression::free_variable_analysis::pattern_bound_names(pattern) {
            locals.remove(&name);
        }
        if let Some(Some(ty)) = parameter_types.get(index) {
            bind_pattern_types(pattern, ty, &mut locals);
        }
    }
    locals
}

pub(in crate::compiler::native_ir) fn bind_pattern_types(
    pattern: &CorePattern,
    ty: &CoreType,
    variables: &mut HashMap<String, CoreType>,
) {
    let ty = match ty {
        CoreType::Apply { constructor, args }
            if standard_abi::message(constructor) && args.len() == 1 =>
        {
            &args[0]
        }
        _ => ty,
    };
    match pattern {
        CorePattern::Var(name) => {
            variables.insert(name.clone(), ty.clone());
        }
        CorePattern::Alias { alias, pattern } => {
            variables.insert(alias.clone(), ty.clone());
            bind_pattern_types(pattern, ty, variables);
        }
        CorePattern::Constructor {
            name,
            constructor_identity,
            args,
        } => {
            if let Some(argument_types) =
                constructor_argument_types(ty, constructor_identity.as_deref().unwrap_or(name))
            {
                for (pattern, argument_type) in args.iter().zip(argument_types) {
                    bind_pattern_types(pattern, argument_type, variables);
                }
            }
        }
        CorePattern::Tuple(patterns) => {
            let structural_variant = structural_tuple_variant(patterns, ty);
            let structural_ty = structural_variant.as_ref().unwrap_or(ty);
            if let CoreType::Tuple(elements) = structural_ty {
                for (pattern, element) in patterns.iter().zip(elements) {
                    let ty = match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    };
                    bind_pattern_types(pattern, ty, variables);
                }
            } else if let Some(fields) = iterator_step_fields(structural_ty) {
                for (pattern, field_type) in patterns.iter().zip(fields) {
                    bind_pattern_types(pattern, &field_type, variables);
                }
            }
        }
        CorePattern::List(_) | CorePattern::ListCons { .. } => {
            let Some(list) = list_variant(ty) else { return };
            let Some(element) = list_element(list) else {
                return;
            };
            if let CorePattern::List(items) = pattern {
                for item in items {
                    bind_pattern_types(item, element, variables);
                }
            } else if let CorePattern::ListCons { head, tail } = pattern {
                bind_pattern_types(head, element, variables);
                bind_pattern_types(tail, list, variables);
            }
        }
        CorePattern::BinaryLayout { fields, .. } => {
            for field in fields {
                if field.name == "_" {
                    continue;
                }
                let field_type = match field.descriptor {
                    crate::terlan_typeck::CoreBinaryPatternDescriptor::Bytes(_)
                    | crate::terlan_typeck::CoreBinaryPatternDescriptor::Rest => {
                        CoreType::Named("Bytes".to_string())
                    }
                    crate::terlan_typeck::CoreBinaryPatternDescriptor::Bits(_) => {
                        CoreType::Named("BitString".to_string())
                    }
                    crate::terlan_typeck::CoreBinaryPatternDescriptor::UInt(_)
                    | crate::terlan_typeck::CoreBinaryPatternDescriptor::IntBits(_)
                    | crate::terlan_typeck::CoreBinaryPatternDescriptor::Utf8
                    | crate::terlan_typeck::CoreBinaryPatternDescriptor::Utf16
                    | crate::terlan_typeck::CoreBinaryPatternDescriptor::Utf32 => CoreType::Int,
                };
                variables.insert(field.name.clone(), field_type);
            }
        }
        CorePattern::Map(fields) => {
            for field in fields {
                if let Some(field_type) = named_field_type(ty, &field.key)
                    .cloned()
                    .or_else(|| iterator_step_field_type(ty, &field.key))
                {
                    bind_pattern_types(&field.value, &field_type, variables);
                }
            }
        }
        CorePattern::Record { fields, .. } => {
            for field in fields {
                if let Some(field_type) = named_field_type(ty, &field.key)
                    .cloned()
                    .or_else(|| iterator_step_field_type(ty, &field.key))
                {
                    bind_pattern_types(&field.value, &field_type, variables);
                }
            }
        }
        _ => {}
    }
}

pub(in crate::compiler::native_ir) fn bind_pattern_types_with_templates(
    pattern: &CorePattern,
    ty: &CoreType,
    variables: &mut HashMap<String, CoreType>,
    templates: &super::CallableTemplates,
    module: &str,
) {
    if let CorePattern::Record { name, fields } = pattern {
        let structural = templates.pattern_type(ty, module);
        let candidates = match &structural {
            CoreType::Union(items) => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let qualify = |name: &str| {
            if name.contains('.') {
                name.to_owned()
            } else {
                format!("{module}.{name}")
            }
        };
        let identity = qualify(name);
        let candidates = candidates
            .iter()
            .filter(|candidate| {
                let name = match candidate {
                    CoreType::Named(name) | CoreType::Struct { name, .. } => name,
                    CoreType::Apply { constructor, .. } => constructor,
                    _ => return false,
                };
                qualify(name) == identity
            })
            .collect::<Vec<_>>();
        for field in fields {
            let mut types = Vec::new();
            for candidate in &candidates {
                if let Some(ty) = templates.field_type(candidate, &field.key, module) {
                    if !types.contains(&ty) {
                        types.push(ty);
                    }
                }
            }
            let ty = match types.len() {
                0 => continue,
                1 => types.pop().unwrap(),
                _ => CoreType::Union(types),
            };
            bind_pattern_types_with_templates(&field.value, &ty, variables, templates, module);
        }
        return;
    }
    let nominal = templates.nominal_inferred_type(ty.clone(), module);
    if nominal != *ty {
        bind_pattern_types(pattern, &nominal, variables);
        return;
    }
    if matches!(
        ty,
        CoreType::Apply { constructor, .. }
            if matches!(constructor.rsplit('.').next(), Some("Option" | "Result"))
    ) {
        // Keep the checked generic payload application intact. Expanding a
        // Result/Option payload before binding its constructor pattern erases
        // nominal arguments needed by the next receiver or trait dispatch.
        bind_pattern_types(pattern, ty, variables);
        return;
    }
    let structural = templates.pattern_type(ty, module);
    // Destructure the layout, but retain the original nominal application
    // wherever a pattern binds a whole record. A phantom parameter may
    // occur in no field, so reconstructing it from storage is impossible.
    if matches!(pattern, CorePattern::Var(_)) && applied_record(ty, &structural, module) {
        bind_pattern_types(pattern, ty, variables);
        return;
    }
    bind_pattern_types(pattern, &structural, variables);
    if structural != *ty && !matches!(pattern, CorePattern::Var(_)) {
        let mut declared = HashMap::new();
        bind_pattern_types(pattern, ty, &mut declared);
        for (name, application) in declared {
            if let Some(storage) = variables.get_mut(&name) {
                if applied_record(&application, storage, module) {
                    *storage = application;
                }
            }
        }
    }
}

fn applied_record(ty: &CoreType, storage: &CoreType, module: &str) -> bool {
    let (CoreType::Apply { constructor, .. }, CoreType::Struct { name, .. }) = (ty, storage) else {
        return false;
    };
    constructor == name
        || (!constructor.contains('.') && name == &format!("{module}.{constructor}"))
        || (!name.contains('.') && constructor == &format!("{module}.{name}"))
}

pub(in crate::compiler::native_ir) fn structural_tuple_variant(
    patterns: &[CorePattern],
    ty: &CoreType,
) -> Option<CoreType> {
    let mut tag = patterns.first()?;
    while let CorePattern::Alias { pattern, .. } = tag {
        tag = pattern;
    }
    let CorePattern::Atom(expected) = tag else {
        return None;
    };
    if let CoreType::Apply { constructor, args } = ty {
        match (
            constructor.rsplit('.').next(),
            expected.as_str(),
            args.as_slice(),
        ) {
            (Some("Option"), "some", [value]) => {
                return Some(tagged_tuple("some", value.clone()));
            }
            (Some("Result"), "ok", [value, _]) => {
                return Some(tagged_tuple("ok", value.clone()));
            }
            (Some("Result"), "error", [_, reason]) => {
                return Some(tagged_tuple("error", reason.clone()));
            }
            _ => {}
        }
    }
    let CoreType::Union(variants) = ty else {
        return None;
    };
    variants
        .iter()
        .find(|variant| {
            let CoreType::Tuple(elements) = variant else {
                return false;
            };
            matches!(
                elements.first(),
                Some(
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral(actual))
                        | CoreTupleTypeElem::Field {
                            ty: CoreType::AtomLiteral(actual),
                            ..
                        }
                ) if actual == expected
            )
        })
        .cloned()
}

fn tagged_tuple(atom: &str, value: CoreType) -> CoreType {
    CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom.to_string())),
        CoreTupleTypeElem::Type(value),
    ])
}

fn applied_element<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    match ty {
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some(name) && args.len() == 1 =>
        {
            Some(&args[0])
        }
        _ => None,
    }
}

/// Returns one payload from a two-parameter `Result` application.
fn applied_result_element(ty: &CoreType, index: usize) -> Option<&CoreType> {
    match ty {
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("Result") && args.len() == 2 =>
        {
            args.get(index)
        }
        _ => None,
    }
}

/// Resolves a unary constructor payload from generic or expanded alias types.
pub(super) fn constructor_payload_type<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    let constructor = name.rsplit('.').next()?;
    let applied = match constructor {
        "Some" => applied_element(ty, "Option"),
        "Ok" => applied_result_element(ty, 0),
        "Err" => applied_result_element(ty, 1),
        _ => None,
    };
    applied.or_else(|| {
        let expected_tag = match constructor {
            "Some" => "some",
            "Ok" => "ok",
            "Err" => "error",
            _ => return None,
        };
        let CoreType::Union(variants) = ty else {
            return None;
        };
        variants.iter().find_map(|variant| {
            let CoreType::Tuple(elements) = variant else {
                return None;
            };
            let tag = tuple_element_type(elements.first()?)?;
            let payload = tuple_element_type(elements.get(1)?)?;
            matches!(tag, CoreType::AtomLiteral(actual) if actual == expected_tag)
                .then_some(payload)
        })
    })
}

/// Resolves all payload fields carried by one tagged constructor pattern.
pub(super) fn constructor_argument_types<'a>(
    ty: &'a CoreType,
    name: &str,
) -> Option<Vec<&'a CoreType>> {
    if let Some(payload) = constructor_payload_type(ty, name) {
        return Some(vec![payload]);
    }
    let expected_tag = constructor_tag(name.rsplit('.').next()?);
    let variants = match ty {
        CoreType::Union(variants) => variants.as_slice(),
        other => std::slice::from_ref(other),
    };
    let arguments = |variant: &'a CoreType, expected: &str, allow_prefix: bool| {
        let CoreType::Tuple(elements) = variant else {
            return None;
        };
        let tag = tuple_element_type(elements.first()?)?;
        let CoreType::AtomLiteral(actual) = tag else {
            return None;
        };
        if actual != expected
            && !(allow_prefix
                && actual
                    .strip_suffix(expected)
                    .is_some_and(|prefix| prefix.ends_with('_')))
        {
            return None;
        }
        elements
            .iter()
            .skip(1)
            .map(tuple_element_type)
            .collect::<Option<Vec<_>>>()
    };
    if let Some(exact) = variants
        .iter()
        .find_map(|variant| arguments(variant, &expected_tag, false))
    {
        return Some(exact);
    }
    let mut prefixed = variants
        .iter()
        .filter_map(|variant| arguments(variant, &expected_tag, true));
    let selected = prefixed.next()?;
    prefixed.next().is_none().then_some(selected)
}

fn constructor_tag(name: &str) -> String {
    crate::terlan_syntax::type_name_to_atom_payload(name)
}

/// Returns the type carried by one positional or named tuple element.
fn tuple_element_type(element: &CoreTupleTypeElem) -> Option<&CoreType> {
    Some(match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    })
}

/// A list pattern may select a unique list member of a wider union.
pub(in crate::compiler::native_ir) fn list_variant(ty: &CoreType) -> Option<&CoreType> {
    if let CoreType::Union(variants) = ty {
        let mut lists = variants.iter().filter(|v| list_element(v).is_some());
        let list = lists.next()?;
        return lists.next().is_none().then_some(list);
    }
    list_element(ty).map(|_| ty)
}

fn iterator_step_fields(ty: &CoreType) -> Option<[CoreType; 2]> {
    Some([
        iterator_step_field_type(ty, "value")?,
        iterator_step_field_type(ty, "next")?,
    ])
}

fn iterator_step_field_type(ty: &CoreType, name: &str) -> Option<CoreType> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    if constructor.rsplit('.').next() != Some("Step") || args.len() != 1 {
        return None;
    }
    match name {
        "value" => Some(args[0].clone()),
        "next" => Some(CoreType::Apply {
            constructor: "Iterator".to_string(),
            args: vec![args[0].clone()],
        }),
        _ => None,
    }
}
