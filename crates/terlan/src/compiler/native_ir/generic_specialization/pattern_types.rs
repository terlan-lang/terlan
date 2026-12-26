//! Shared lexical type binding for specialization, collections and structured control.

use std::collections::HashMap;

use crate::compiler::native_ir::{
    collection_intrinsic_specialization::{list_element, map_elements, named_field_type},
    standard_abi,
};
use crate::terlan_typeck::{CoreExpr, CorePattern, CoreTupleTypeElem, CoreType};

#[path = "pattern_types/returned_callback.rs"]
mod returned_callback;
pub(in crate::compiler::native_ir) use returned_callback::{
    infer_returned_callback, resolve_returned_callback,
};

#[cfg(test)]
#[path = "pattern_types_test.rs"]
mod tests;

/// A callback may be the only producer of a shared input/output type.
/// In a private trial the still-unsolved input contributes no values to
/// a branch join. This is valid only for a matching return position.
/// Never emit the trial or use a bottom-only result as evidence.
pub(in crate::compiler::native_ir) fn callback_output(
    arg: &CoreExpr,
    domains: &[CoreType],
    result: &CoreType,
    missing: impl Fn(&Option<CoreType>) -> bool,
    infer: impl FnOnce(&mut CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    let CoreExpr::Lam {
        params,
        parameter_types,
        body,
    } = arg
    else {
        return None;
    };
    if params.len() != domains.len() || !domains.contains(result) {
        return None;
    }
    let mut inputs = parameter_types.clone();
    inputs.resize_with(domains.len(), || None);
    let mut changed = false;
    for (ty, domain) in inputs.iter_mut().zip(domains) {
        if domain == result && missing(ty) {
            *ty = Some(CoreType::Never);
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    let mut trial = CoreExpr::Lam {
        params: params.clone(),
        parameter_types: inputs,
        body: body.clone(),
    };
    let CoreType::Arrow { return_type, .. } = infer(&mut trial)? else {
        return None;
    };
    (*return_type != CoreType::Never && !return_type.contains_deferred()).then_some(*return_type)
}

/// Retain a callable only with a complete parameter vector and a known
/// result. Every consumer uses the same arity and missing-evidence rules.
pub(in crate::compiler::native_ir) fn lambda_signature(
    params: &[CorePattern],
    parameter_types: &[Option<CoreType>],
    result: Option<CoreType>,
) -> Option<CoreType> {
    let result = result?;
    if params.len() != parameter_types.len() {
        return None;
    }
    Some(CoreType::Arrow {
        params: parameter_types
            .iter()
            .cloned()
            .collect::<Option<Vec<_>>>()?,
        return_type: Box::new(result),
    })
}

/// Enters a lambda's lexical scope, hiding outer names even when parameter
/// inference is deferred. Known annotations then restore only checked types.
pub(in crate::compiler::native_ir) fn lambda_type_scope(
    params: &[CorePattern],
    parameter_types: &[Option<CoreType>],
    variables: &HashMap<String, CoreType>,
) -> HashMap<String, CoreType> {
    let mut locals = variables.clone();
    for (index, pattern) in params.iter().enumerate() {
        replace_binding_type(
            pattern,
            parameter_types.get(index).and_then(Option::as_ref),
            &mut locals,
        );
    }
    locals
}

pub(in crate::compiler::native_ir) fn bind_pattern_types(
    pattern: &CorePattern,
    ty: &CoreType,
    variables: &mut HashMap<String, CoreType>,
) {
    bind_pattern_types_with_projection(pattern, ty, variables, "", &|_| None);
}

/// Follow only the outer declaration required by a destructuring pattern.
/// Projection enforces visibility at each step. Never descend into payloads
/// here: variables must keep their checked nominal types and generic slots.
fn pattern_head(
    ty: &CoreType,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) -> Option<CoreType> {
    let mut head = project(ty)?;
    let mut active = HashMap::new();
    while let CoreType::Named(name)
    | CoreType::Apply {
        constructor: name, ..
    } = &head
    {
        // A repeated owner is safe only when peeling a strict subterm of
        // the earlier application, as in Id[Id[T]]. Never chase growing
        // substitutions or a cycle through a different identity alias.
        if let Some(previous) = active.get(name) {
            if !matches!(previous, CoreType::Apply { args, .. }
                if args.iter().any(|arg| arg.any_type(|ty| ty == &head)))
            {
                return None;
            }
        }
        let Some(next) = project(&head) else {
            break;
        };
        active.insert(name.clone(), head);
        head = next;
    }
    Some(head)
}

/// Both constructor inference and destructuring must recognize the same
/// checked tag without expanding any of the tuple's payload fields.
pub(in crate::compiler::native_ir) fn literal_tag(
    ty: &CoreType,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) -> bool {
    matches!(ty, CoreType::AtomLiteral(_))
        || matches!(pattern_head(ty, project), Some(CoreType::AtomLiteral(_)))
}

/// A tagged pattern may see the alias of a whole sum or an application of
/// one variant. Only project the outer tag, retaining its payload's owner.
fn tagged_representation(
    ty: &CoreType,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) -> Option<CoreType> {
    let representation = project(ty);
    let CoreType::Union(arms) = representation.as_ref().unwrap_or(ty) else {
        return representation;
    };
    let mut expanded = None;
    for (index, arm) in arms.iter().enumerate() {
        if let Some(body @ (CoreType::Tuple(_) | CoreType::AtomLiteral(_))) = project(arm) {
            expanded.get_or_insert_with(|| arms.clone())[index] = body;
        }
    }
    expanded.map(CoreType::Union).or(representation)
}

/// Select the checked alias before projecting a sum into tagged tuples.
/// A declared atom need not be the snake-case spelling of the constructor.
/// Keep the applied arguments and respect the caller's visibility rules.
fn declared_constructor_payload(
    ty: &CoreType,
    identity: &str,
    module: &str,
    arity: usize,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) -> Option<Vec<CoreTupleTypeElem>> {
    let representation = project(ty);
    let arms = match representation.as_ref().unwrap_or(ty) {
        CoreType::Union(arms) => arms.as_slice(),
        _ => std::slice::from_ref(ty),
    };
    // Alias collection qualifies local names shared with other providers.
    // Compare canonical owners before opening the declaration's layout.
    let expected = identity.rsplit_once('.').unwrap_or((module, identity));
    let mut matched = arms.iter().filter(|arm| {
        let owner = match arm {
            CoreType::Apply { constructor, .. } => constructor,
            CoreType::Named(name) => name,
            _ => return false,
        };
        owner.rsplit_once('.').unwrap_or((module, owner)) == expected
    });
    let selected = matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    let CoreType::Tuple(fields) = project(selected)? else {
        return None;
    };
    if fields.len() != arity + 1 || !literal_tag(tuple_element_type(fields.first()?)?, project) {
        return None;
    }
    Some(fields)
}

/// Destructure each compatible product before merging the variables.
/// This keeps evidence from every arm without inventing field combinations
/// or letting an incompatible sibling contribute one of its fields.
fn bind_product_members<'a>(
    members: impl IntoIterator<Item = &'a CoreType>,
    variables: &mut HashMap<String, CoreType>,
    bind: impl Fn(&CoreType, &mut HashMap<String, CoreType>),
) {
    let mut members = members.into_iter().peekable();
    let Some(first) = members.next() else { return };
    if members.peek().is_none() {
        bind(first, variables);
        return;
    }
    let mut initial = HashMap::new();
    bind(first, &mut initial);
    let remaining = members
        .map(|member| {
            let mut bindings = HashMap::new();
            bind(member, &mut bindings);
            bindings
        })
        .collect::<Vec<_>>();
    for (name, value) in initial {
        let variants = std::iter::once(Some(value)).chain(
            remaining
                .iter()
                .map(|candidate| candidate.get(&name).cloned()),
        );
        if let Some(joined) = super::indexed_union(variants) {
            variables.insert(name, joined);
        }
    }
}

/// Inspect a local representation only at a structural pattern. A variable
/// binding at any depth retains its nominal identity, including alias names.
pub(in crate::compiler::native_ir) fn bind_pattern_types_with_projection(
    pattern: &CorePattern,
    ty: &CoreType,
    variables: &mut HashMap<String, CoreType>,
    module: &str,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) {
    let bind = |pattern: &CorePattern, ty: &CoreType, scope: &mut HashMap<String, CoreType>| {
        bind_pattern_types_with_projection(pattern, ty, scope, module, project);
    };
    let project = &|value: &CoreType| pattern_head(value, project);
    let ty = match ty {
        CoreType::Apply { constructor, args }
            if standard_abi::message(constructor) && args.len() == 1 =>
        {
            &args[0]
        }
        _ => ty,
    };
    if let CorePattern::Constructor {
        name,
        constructor_identity,
        args,
    } = pattern
    {
        let identity = constructor_identity.as_deref().unwrap_or(name);
        if let Some(fields) =
            declared_constructor_payload(ty, identity, module, args.len(), project)
        {
            for (argument, field) in args.iter().zip(fields.iter().skip(1)) {
                if let Some(ty) = tuple_element_type(field) {
                    bind(argument, ty, variables);
                }
            }
            return;
        }
    }
    // A checked application can already identify a tagged payload.
    // Expanding its alias first may replace that evidence with references
    // to other declarations, losing the applied arguments at this depth.
    let representation = match pattern {
        CorePattern::Tuple(items) => {
            applied_tuple_variant(items, ty).or_else(|| tagged_representation(ty, project))
        }
        CorePattern::Constructor {
            name,
            constructor_identity,
            ..
        } if constructor_argument_types(ty, constructor_identity.as_deref().unwrap_or(name))
            .is_none() =>
        {
            tagged_representation(ty, project)
        }
        CorePattern::List(_) | CorePattern::ListCons { .. } if list_variant(ty).is_some() => None,
        CorePattern::List(_)
        | CorePattern::ListCons { .. }
        | CorePattern::Map(_)
        | CorePattern::Record { .. } => project(ty),
        _ => None,
    };
    let ty = representation.as_ref().unwrap_or(ty);
    match pattern {
        CorePattern::Var(name) => {
            variables.insert(name.clone(), ty.clone());
        }
        CorePattern::Alias { alias, pattern } => {
            variables.insert(alias.clone(), ty.clone());
            bind(pattern, ty, variables);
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
                    bind(pattern, argument_type, variables);
                }
            }
        }
        CorePattern::Tuple(patterns) => {
            if let CoreType::Union(members) = ty {
                let compatible = members.iter().filter(|member| {
                    matches!(member, CoreType::Tuple(_))
                        && !super::super::structured_case::type_excludes_pattern(
                            pattern,
                            Some(member),
                        )
                });
                bind_product_members(compatible, variables, |member, scope| {
                    bind(pattern, member, scope);
                });
                return;
            }
            let structural_variant = applied_tuple_variant(patterns, ty);
            let structural_ty = structural_variant.as_ref().unwrap_or(ty);
            if let CoreType::Tuple(elements) = structural_ty {
                for (pattern, element) in patterns.iter().zip(elements) {
                    let ty = match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    };
                    bind(pattern, ty, variables);
                }
            } else if let Some(fields) = iterator_step_fields(structural_ty) {
                for (pattern, field_type) in patterns.iter().zip(fields) {
                    bind(pattern, &field_type, variables);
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
                    bind(item, element, variables);
                }
            } else if let CorePattern::ListCons { head, tail } = pattern {
                bind(head, element, variables);
                bind(tail, list, variables);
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
            if matches!(ty, CoreType::Union(_)) {
                bind_product_members(
                    super::super::structured_case::keyed_members(ty, fields),
                    variables,
                    |member, scope| bind(pattern, member, scope),
                );
                return;
            }
            for field in fields {
                if let Some(field_type) = named_field_type(ty, &field.key)
                    .or_else(|| map_elements(ty).map(|(_, value)| value))
                    .cloned()
                    .or_else(|| iterator_step_field_type(ty, &field.key))
                {
                    bind(&field.value, &field_type, variables);
                }
            }
        }
        CorePattern::Record { name, fields } => {
            // Select the record before projecting its fields. A sibling
            // variant may expose the same keys with different domains.
            let projected;
            let ty = if let CoreType::Union(members) = ty {
                let mut candidates = members.iter().filter(|member| match member {
                    CoreType::Named(identity)
                    | CoreType::Struct { name: identity, .. }
                    | CoreType::Apply {
                        constructor: identity,
                        ..
                    } => identity == name,
                    _ => false,
                });
                let (Some(member), None) = (candidates.next(), candidates.next()) else {
                    return;
                };
                projected = project(member);
                projected.as_ref().unwrap_or(member)
            } else {
                ty
            };
            for field in fields {
                if let Some(field_type) = named_field_type(ty, &field.key)
                    .cloned()
                    .or_else(|| iterator_step_field_type(ty, &field.key))
                {
                    bind(&field.value, &field_type, variables);
                }
            }
        }
        _ => {}
    }
}

/// Reset a lexical binding before applying a partial projection. A typed
/// variable always replaces the previous entry in a single insertion.
fn prepare_binding(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    variables: &mut HashMap<String, CoreType>,
) {
    if ty.is_none() || !matches!(pattern, CorePattern::Var(_)) {
        pattern.visit_bindings(|name, _| {
            variables.remove(name);
        });
    }
}

/// Replace the witnesses supplied by one structural pattern, including
/// shadowed names whose new types cannot be inferred yet.
pub(in crate::compiler::native_ir) fn replace_binding_type(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    variables: &mut HashMap<String, CoreType>,
) {
    replace_binding_type_with_projection(pattern, ty, variables, "", &|_| None);
}

/// Clear shadowed names even if only part of the pattern can be projected.
pub(in crate::compiler::native_ir) fn replace_binding_type_with_projection(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    variables: &mut HashMap<String, CoreType>,
    module: &str,
    project: &dyn Fn(&CoreType) -> Option<CoreType>,
) {
    prepare_binding(pattern, ty, variables);
    if let Some(ty) = ty {
        bind_pattern_types_with_projection(pattern, ty, variables, module, project);
    }
}

/// Destructuring may recover only some fields. Hide every outer binding
/// before projection, even when the subject type is unknown.
pub(in crate::compiler::native_ir) fn rebind_pattern(
    pattern: &CorePattern,
    ty: Option<&CoreType>,
    variables: &mut HashMap<String, CoreType>,
    templates: &super::CallableTemplates,
    module: &str,
) {
    prepare_binding(pattern, ty, variables);
    if let Some(ty) = ty {
        bind_pattern_types_with_templates(pattern, ty, variables, templates, module);
    }
}

pub(in crate::compiler::native_ir) fn bind_pattern_types_with_templates(
    pattern: &CorePattern,
    ty: &CoreType,
    variables: &mut HashMap<String, CoreType>,
    templates: &super::CallableTemplates,
    module: &str,
) {
    // Expanded aliases use tagged tuples. Keep the module context through
    // each payload so a nested record selects its own union member.
    if let CorePattern::Tuple(items) = pattern {
        let variant = applied_tuple_variant(items, ty);
        if let CoreType::Tuple(fields) = variant.as_ref().unwrap_or(ty) {
            for (item, field) in items.iter().zip(fields) {
                if let Some(payload) = tuple_element_type(field) {
                    bind_pattern_types_with_templates(item, payload, variables, templates, module);
                }
            }
            return;
        }
    }
    if let CorePattern::Constructor {
        name,
        constructor_identity,
        args,
    } = pattern
    {
        if let Some(types) =
            constructor_argument_types(ty, constructor_identity.as_deref().unwrap_or(name))
        {
            for (arg, payload) in args.iter().zip(types) {
                bind_pattern_types_with_templates(arg, payload, variables, templates, module);
            }
            return;
        }
    }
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
    let bind = |ty: &CoreType, scope: &mut HashMap<String, CoreType>| {
        bind_pattern_types_with_projection(pattern, ty, scope, module, &|ty| {
            templates.pattern_layout(ty, module)
        });
    };
    let nominal = templates.nominal_inferred_type(ty.clone(), module);
    if nominal != *ty {
        bind(&nominal, variables);
        return;
    }
    if matches!(
        ty,
        CoreType::Apply { constructor, args }
            if standard_abi::tagged_application(constructor, args.len())
    ) {
        // Keep the checked generic payload application intact. Expanding a
        // Result/Option payload before binding its constructor pattern erases
        // nominal arguments needed by the next receiver or trait dispatch.
        bind(ty, variables);
        return;
    }
    // Structural fields are needed only to destructure a pattern. Whole
    // values, including collection tails, must keep the declaration's ABI.
    if !matches!(pattern, CorePattern::Var(_)) {
        let structural = templates.pattern_type(ty, module);
        bind(&structural, variables);
        if structural == *ty {
            return;
        }
    }
    let binding = templates.binding_type(ty, module);
    bind(&binding, variables);
}

fn applied_tuple_variant(patterns: &[CorePattern], ty: &CoreType) -> Option<CoreType> {
    let mut tag = patterns.first()?;
    while let CorePattern::Alias { pattern, .. } = tag {
        tag = pattern;
    }
    let CorePattern::Atom(expected) = tag else {
        return None;
    };
    super::super::collection_values::applied_variant_payload(ty, expected)
        .map(|value| tagged_tuple(expected, value.clone()))
}

fn tagged_tuple(atom: &str, value: CoreType) -> CoreType {
    CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom.to_string())),
        CoreTupleTypeElem::Type(value),
    ])
}

/// Resolves a unary constructor payload from generic or expanded alias types.
pub(in crate::compiler::native_ir) fn constructor_payload_type<'a>(
    ty: &'a CoreType,
    name: &str,
) -> Option<&'a CoreType> {
    let expected_tag = match name.rsplit('.').next()? {
        "Some" => "some",
        "Ok" => "ok",
        "Err" => "error",
        _ => return None,
    };
    // Before storage selection a branch can still be the constructor's
    // own application. Resolve it the same way alone and inside a union.
    let variants = match ty {
        CoreType::Union(variants) => variants.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut payloads = variants.iter().filter_map(|variant| {
        if let CoreType::Apply { constructor, args } = variant {
            if constructor == name
                && matches!(
                    name,
                    "std.core.Option.Some" | "std.core.Result.Ok" | "std.core.Result.Err"
                )
            {
                let [payload] = args.as_slice() else {
                    return None;
                };
                return Some(payload);
            }
            return super::super::collection_values::applied_variant_payload(variant, expected_tag);
        }
        let CoreType::Tuple(elements) = variant else {
            return None;
        };
        let tag = tuple_element_type(elements.first()?)?;
        let payload = tuple_element_type(elements.get(1)?)?;
        matches!(tag, CoreType::AtomLiteral(actual) if actual == expected_tag).then_some(payload)
    });
    let selected = payloads.next()?;
    payloads
        .all(|payload| payload == selected)
        .then_some(selected)
}

/// Resolves all payload fields carried by one tagged constructor pattern.
pub(in crate::compiler::native_ir) fn constructor_argument_types<'a>(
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
