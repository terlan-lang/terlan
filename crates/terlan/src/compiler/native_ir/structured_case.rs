//! Direct NativeIR lowering for checked structured case patterns.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_aggregate_field_operation, encode_aggregate_scalar_field_operation,
    encode_list_first_operation, encode_list_is_empty_operation, encode_list_rest_operation,
    encode_managed_type_is_operation, encode_managed_variant_is_operation,
    encode_map_contains_operation, encode_map_get_operation, encode_string_equal_operation,
};
use crate::terlan_typeck::{CoreExpr, CorePattern, CoreTupleTypeElem, CoreType};

use super::constructors::managed_field_projection;
use super::{NativeBinaryOperator, NativeConstructorLayouts, NativeExpr, NativeType};

mod atom;
#[path = "structured_case/binary.rs"]
mod binary;
mod boundary;
#[cfg(test)]
mod boundary_test;
mod boxed;
mod constructor;
mod list_coverage;
pub(super) use boxed::keyed_members;
#[path = "structured_case/lowering.rs"]
mod lowering;
mod plain;
mod record;
mod string;
#[path = "structured_case/suspending.rs"]
mod suspending;
mod tagged_union;
pub(super) use tagged_union::tagged_union_variant;
mod type_disjoint;
pub(super) use type_disjoint::type_excludes_pattern;
mod widen;
pub(super) use widen::widen_control_value;
#[path = "structured_case/type_support.rs"]
mod type_support;
#[cfg(test)]
#[path = "structured_case/type_support_test.rs"]
mod type_support_test;
use binary::binary_plan;
use constructor::{constructor_plan, option_constructor_plan};
pub(super) use lowering::{
    contains_case, extend_core_bindings, lower_lexical_expr, lower_lexical_expr_as,
    lower_scoped_case, lower_structured_case, structured_result_type, CaseOwner,
    StructuredCaseEnvironment,
};
pub(super) use suspending::lower_suspending_case;
use tagged_union::{
    tagged_union_by_atom, tagged_union_constructor, tagged_union_constructor_plan,
    TaggedUnionPattern,
};
pub(super) use type_support::{
    canonical_alias_union, canonical_atom_union, canonical_boundary_variant,
    canonical_control_type, canonical_scrutinee_type, compatible_tagged_branches,
    control_type_covers, control_types_equivalent, is_tagged_variant, merge_control_types,
    option_element_type, product_type, ControlResult,
};
use type_support::{
    list_element_type, list_variant_type, map_key, map_types, native_core_type, struct_field_type,
    tuple_element_type,
};

const MAX_STRUCTURED_PATTERN_DEPTH: usize = 64;
const MAX_STRUCTURED_PATTERN_BINDINGS: usize = 128;

pub(super) fn core_expr_type(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::NativeFunctionCoreTypes,
) -> Option<CoreType> {
    core_expr_type_with_lookup(expr, types, &mut |key| {
        functions.get(&key).map(|ty| ty.as_ref().clone())
    })
}

/// Resolve calls as inference actually visits them. A deferred return can
/// then subscribe to a missing callee without scanning unrelated expressions.
pub(super) fn core_expr_type_with_lookup(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    lookup: &mut dyn FnMut(super::LocalFunctionIdentity) -> Option<CoreType>,
) -> Option<CoreType> {
    type_support::core_expr_type_impl(expr, types, lookup, None)
}

pub(super) fn core_expr_type_with_constructors(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::NativeFunctionCoreTypes,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    type_support::core_expr_type_impl(
        expr,
        types,
        &mut |key| functions.get(&key).map(|ty| ty.as_ref().clone()),
        Some(constructors),
    )
}

/// Keep the checked control result and its native identity together. A join
/// inferred from positional arms can omit nested payload labels or follow
/// source arm order instead of the declared union layout.
pub(super) fn control_binding_type(
    expr: &CoreExpr,
    types: &HashMap<String, CoreType>,
    functions: &super::NativeFunctionCoreTypes,
    constructors: &NativeConstructorLayouts,
) -> Option<(CoreType, NativeType)> {
    let inferred = core_expr_type_with_constructors(expr, types, functions, constructors)?;
    let core = canonical_control_type(inferred, constructors);
    let native = NativeType::from_core_with_constructors(&core, constructors)?;
    Some((core, native))
}

fn contextualize_managed_control_result<'a>(
    expr: &'a CoreExpr,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
) -> std::borrow::Cow<'a, CoreExpr> {
    use std::borrow::Cow;
    core_type
        .filter(|core_type| {
            // Scalar case patterns become a Let around an If. Even when
            // every arm builds the same product, its terminal literals need
            // the checked layout. Preserve the exact scrutinee type here.
            (matches!(core_type, CoreType::Union(_))
                || matches!(
                    expr,
                    CoreExpr::Let { .. } | CoreExpr::If { .. } | CoreExpr::Case { .. }
                ))
                && matches!(
                    NativeType::from_core_with_constructors(core_type, constructors),
                    Some(NativeType::ManagedRef(_))
                )
        })
        .map_or(Cow::Borrowed(expr), |core_type| {
            Cow::Owned(super::case_lowering::contextualize_control_result(
                expr.clone(),
                core_type,
            ))
        })
}

#[derive(Clone)]
pub(super) struct PatternBinding {
    pub(super) name: String,
    pub(super) value: NativeExpr,
    pub(super) ty: NativeType,
    pub(super) core_ty: Option<CoreType>,
}

pub(super) struct PatternPlan {
    pub(super) predicate: NativeExpr,
    pub(super) bindings: Vec<PatternBinding>,
}

/// Constructor identity and nested patterns selected by one source pattern.
struct ConstructorPattern<'a> {
    name: &'a str,
    identity: Option<&'a str>,
    fields: &'a [CorePattern],
}

/// Native and checked source representations of one matched value.
struct PatternSubject<'a> {
    value: NativeExpr,
    native_type: NativeType,
    core_type: Option<&'a CoreType>,
}

fn literal_kind(pattern: &CorePattern) -> Option<NativeType> {
    match pattern {
        CorePattern::Int(_) => Some(NativeType::Int),
        CorePattern::Float(_) => Some(NativeType::Float),
        CorePattern::String(_) => Some(NativeType::StringRef),
        CorePattern::Var(name) | CorePattern::Atom(name)
            if matches!(name.as_str(), "true" | "false") =>
        {
            Some(NativeType::Bool)
        }
        pattern if super::case_lowering::unit_pattern(pattern) => Some(NativeType::Unit),
        CorePattern::Atom(_) => Some(NativeType::Atom),
        _ => None,
    }
}

pub(super) fn pattern_plan(
    pattern: &CorePattern,
    value: NativeExpr,
    value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    if depth > MAX_STRUCTURED_PATTERN_DEPTH {
        return Err(format!(
            "error[native_ir.structured_pattern_depth]: pattern exceeds {MAX_STRUCTURED_PATTERN_DEPTH} layers"
        ));
    }
    // Unfold one recursive edge only when the pattern inspects its payload.
    // Whole-value bindings keep the original nominal contract.
    let core_type = match pattern {
        CorePattern::Var(_) | CorePattern::Alias { .. } | CorePattern::Wildcard => core_type,
        _ => core_type.map(|ty| constructors.payload_type(ty)),
    };
    if let (NativeType::ManagedRef(_), Some(union @ CoreType::Union(_))) = (value_type, core_type) {
        if super::union_values::is_boxed(union) {
            if let Some(plan) =
                boxed::member_plan(pattern, &value, value_type, union, constructors, depth)?
            {
                return Ok(plan);
            }
        }
    }
    match pattern {
        CorePattern::Wildcard => Ok(always()),
        pattern if super::case_lowering::unit_pattern(pattern) => {
            if value_type == NativeType::Unit {
                return Ok(equality(value, NativeExpr::Unit, value_type));
            }
            atom::atom_plan("unit", value, value_type, core_type, constructors, depth)
                .map_err(String::from)
        }
        CorePattern::Var(name) | CorePattern::Atom(name)
            if matches!(name.as_str(), "true" | "false") =>
        {
            Ok(equality(
                value,
                NativeExpr::Bool(name == "true"),
                value_type,
            ))
        }
        CorePattern::Atom(name) => {
            atom::atom_plan(name, value, value_type, core_type, constructors, depth)
                .map_err(String::from)
        }
        CorePattern::Var(name) => Ok(PatternPlan {
            predicate: NativeExpr::Bool(true),
            bindings: vec![PatternBinding {
                name: name.clone(),
                value,
                ty: value_type,
                core_ty: core_type.cloned(),
            }],
        }),
        CorePattern::Int(expected) => {
            Ok(equality(value, NativeExpr::Int(*expected), NativeType::Int))
        }
        CorePattern::Float(expected) => {
            let expected = expected.parse::<f64>().map_err(|error| {
                format!("error[native_ir.structured_float]: invalid float pattern: {error}")
            })?;
            Ok(equality(
                value,
                NativeExpr::Float(expected.to_bits()),
                NativeType::Float,
            ))
        }
        CorePattern::String(expected) => {
            let encoded = crate::runtime::native_image::managed::encode_string_literal(expected)
                .map_err(|error| format!("error[native_ir.structured_string]: {error}"))?;
            Ok(PatternPlan {
                predicate: NativeExpr::ManagedOperation {
                    encoded: Arc::from(encode_string_equal_operation()),
                    args: vec![
                        value,
                        NativeExpr::ManagedLiteral {
                            encoded: encoded.into(),
                        },
                    ],
                },
                bindings: vec![],
            })
        }
        CorePattern::Alias { alias, pattern } => {
            let mut plan = pattern_plan(
                pattern,
                value.clone(),
                value_type,
                core_type,
                constructors,
                depth + 1,
            )?;
            plan.bindings.insert(
                0,
                PatternBinding {
                    name: alias.clone(),
                    value,
                    ty: value_type,
                    core_ty: core_type.cloned(),
                },
            );
            Ok(plan)
        }
        CorePattern::Constructor {
            name,
            constructor_identity,
            args,
        } => constructor_plan(
            ConstructorPattern {
                name,
                identity: constructor_identity.as_deref(),
                fields: args,
            },
            PatternSubject {
                value,
                native_type: value_type,
                core_type,
            },
            constructors,
            depth,
        ),
        CorePattern::Record { name, fields } => {
            if let Some(plan) = record::union_record_plan(
                name,
                fields,
                PatternSubject {
                    value: value.clone(),
                    native_type: value_type,
                    core_type,
                },
                constructors,
                depth,
            )? {
                return Ok(plan);
            }
            let NativeType::ManagedRef(semantic) = value_type else {
                return Err("error[native_ir.record_pattern_type]: record is not managed".into());
            };
            let mut plans = vec![PatternPlan {
                predicate: NativeExpr::ManagedOperation {
                    encoded: Arc::from(encode_managed_type_is_operation(semantic)),
                    args: vec![value.clone()],
                },
                bindings: vec![],
            }];
            for field in fields {
                let (encoded, field_type) =
                    managed_field_projection(value_type, Some(name), &field.key, constructors)?;
                plans.push(pattern_plan(
                    &field.value,
                    NativeExpr::ManagedOperation {
                        encoded,
                        args: vec![value.clone()],
                    },
                    field_type,
                    struct_field_type(core_type, &field.key),
                    constructors,
                    depth + 1,
                )?);
            }
            merge(plans)
        }
        CorePattern::Tuple(patterns) => {
            tuple_plan(patterns, value, value_type, core_type, constructors, depth)
        }
        CorePattern::List(patterns) => {
            list_plan(patterns, value, value_type, core_type, constructors, depth)
        }
        CorePattern::ListCons { head, tail } => list_cons_plan(
            head,
            tail,
            value,
            value_type,
            core_type,
            constructors,
            depth,
        ),
        CorePattern::Map(fields) if matches!(core_type, Some(CoreType::Map(_))) => {
            structural_map_plan(fields, value, value_type, core_type, constructors, depth)
        }
        CorePattern::Map(fields) => {
            map_plan(fields, value, value_type, core_type, constructors, depth)
        }
        CorePattern::BinaryLayout { endian, fields } => {
            binary_plan(*endian, fields, value, value_type)
        }
        CorePattern::StringPattern(segments) => {
            string::string_plan(segments, value, value_type).map_err(String::from)
        }
    }
}
fn tuple_plan(
    patterns: &[CorePattern],
    value: NativeExpr,
    value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    // A standalone Some is a tuple whose first slot holds its atom.
    // Only the Option ABI moves that tag into a discriminant and the
    // payload to slot zero. Follow the actual storage for this use.
    if let (Some(CoreType::Tuple(elements)), [CorePattern::Atom(tag), payload]) =
        (core_type, patterns)
    {
        if let [head, item] = elements.as_slice() {
            if tag == "some"
                && matches!(tuple_element_type(head), CoreType::AtomLiteral(name) if name == tag)
            {
                let element = tuple_element_type(item);
                let option = CoreType::Apply {
                    constructor: "Option".into(),
                    args: vec![element.clone()],
                };
                if native_core_type(&option)? == value_type {
                    return option_constructor_plan(
                        "Some",
                        std::slice::from_ref(payload),
                        value,
                        value_type,
                        element,
                        constructors,
                        depth,
                    );
                }
            }
        }
    }
    if let (Some(element), Some(CorePattern::Atom(tag))) =
        (option_element_type(core_type), patterns.first())
    {
        let constructor = match tag.as_str() {
            "none" => Some("None"),
            "some" => Some("Some"),
            _ => None,
        };
        if let Some(constructor) = constructor {
            return option_constructor_plan(
                constructor,
                &patterns[1..],
                value,
                value_type,
                element,
                constructors,
                depth,
            );
        }
    }
    if let (Some(CoreType::Union(variants)), Some(CorePattern::Atom(tag))) =
        (core_type, patterns.first())
    {
        if let Some((discriminant, _variant_count, fields)) = tagged_union_by_atom(tag, variants) {
            return tagged_union_constructor_plan(
                TaggedUnionPattern {
                    name: tag,
                    fields: &patterns[1..],
                    discriminant,
                    field_types: &fields,
                },
                PatternSubject {
                    value,
                    native_type: value_type,
                    core_type,
                },
                constructors,
                depth,
            );
        }
    }
    let Some(CoreType::Tuple(elements)) = core_type else {
        return Err(format!(
            "error[native_ir.tuple_pattern_type]: tuple type is unavailable for {patterns:?}; found {core_type:?}"
        ));
    };
    if elements.len() != patterns.len() {
        return Err("error[native_ir.tuple_pattern_arity]: tuple arity differs".into());
    }
    let semantic = managed_semantic(value_type)?;
    let mut plans = vec![PatternPlan {
        predicate: NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_managed_type_is_operation(semantic)),
            args: vec![value.clone()],
        },
        bindings: vec![],
    }];
    for (index, (pattern, element)) in patterns.iter().zip(elements).enumerate() {
        let element = tuple_element_type(element);
        let native = native_core_type(element)?;
        plans.push(pattern_plan(
            pattern,
            project(value.clone(), semantic, index, native)?,
            native,
            Some(element),
            constructors,
            depth + 1,
        )?);
    }
    merge(plans)
}

fn list_plan(
    patterns: &[CorePattern],
    value: NativeExpr,
    _value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let list = list_variant_type(core_type)?;
    let element = constructors.payload_type(list_element_type(Some(list))?);
    let element_native = native_core_type(element)?;
    let list_native = native_core_type(list)?;
    let semantic = managed_semantic(list_native)?;
    let mut current = value;
    let mut plans = Vec::with_capacity(patterns.len() * 2 + 1);
    if matches!(core_type, Some(CoreType::Union(_))) {
        plans.push(PatternPlan {
            predicate: NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_managed_type_is_operation(semantic)),
                args: vec![current.clone()],
            },
            bindings: Vec::new(),
        });
    }
    for pattern in patterns {
        plans.push(nonempty(current.clone(), semantic));
        let first = NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_list_first_operation(
                semantic,
                element_native.is_managed_reference(),
            )),
            args: vec![current.clone()],
        };
        plans.push(pattern_plan(
            pattern,
            first,
            element_native,
            Some(element),
            constructors,
            depth + 1,
        )?);
        current = NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_list_rest_operation(semantic)),
            args: vec![current],
        };
    }
    plans.push(empty(current, semantic));
    merge(plans)
}
fn list_cons_plan(
    head: &CorePattern,
    tail: &CorePattern,
    value: NativeExpr,
    _value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let list = list_variant_type(core_type)?;
    let element = constructors.payload_type(list_element_type(Some(list))?);
    let element_native = native_core_type(element)?;
    let list_native = native_core_type(list)?;
    let semantic = managed_semantic(list_native)?;
    let first = NativeExpr::ManagedOperation {
        encoded: Arc::from(encode_list_first_operation(
            semantic,
            element_native.is_managed_reference(),
        )),
        args: vec![value.clone()],
    };
    let rest = NativeExpr::ManagedOperation {
        encoded: Arc::from(encode_list_rest_operation(semantic)),
        args: vec![value.clone()],
    };
    let mut plans = Vec::new();
    if matches!(core_type, Some(CoreType::Union(_))) {
        plans.push(PatternPlan {
            predicate: NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_managed_type_is_operation(semantic)),
                args: vec![value.clone()],
            },
            bindings: Vec::new(),
        });
    }
    plans.extend([
        nonempty(value, semantic),
        pattern_plan(
            head,
            first,
            element_native,
            Some(element),
            constructors,
            depth + 1,
        )?,
        pattern_plan(tail, rest, list_native, Some(list), constructors, depth + 1)?,
    ]);
    merge(plans)
}
fn structural_map_plan(
    patterns: &[crate::terlan_typeck::CoreMapPatternField],
    value: NativeExpr,
    value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let Some(CoreType::Map(fields)) = core_type else {
        return Err("error[native_ir.map_record_pattern_type]: shape is unavailable".into());
    };
    let semantic = managed_semantic(value_type)?;
    let mut plans = vec![PatternPlan {
        predicate: NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_managed_type_is_operation(semantic)),
            args: vec![value.clone()],
        },
        bindings: Vec::new(),
    }];
    for pattern in patterns {
        let (index, field) = fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.key == pattern.key)
            .ok_or_else(|| {
                format!(
                    "error[native_ir.map_record_pattern_field]: `{}` is unavailable",
                    pattern.key
                )
            })?;
        let native = native_core_type(&field.value)?;
        plans.push(pattern_plan(
            &pattern.value,
            project(value.clone(), semantic, index, native)?,
            native,
            Some(&field.value),
            constructors,
            depth + 1,
        )?);
    }
    merge(plans)
}
fn map_plan(
    fields: &[crate::terlan_typeck::CoreMapPatternField],
    value: NativeExpr,
    value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let (key_type, field_type) = map_types(core_type)?;
    let key_native = native_core_type(key_type)?;
    let field_native = native_core_type(field_type)?;
    let semantic = managed_semantic(value_type)?;
    let mut plans = Vec::with_capacity(fields.len() * 2);
    for field in fields {
        let key = map_key(&field.key, key_type)?;
        plans.push(PatternPlan {
            predicate: NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_map_contains_operation(semantic)),
                args: vec![value.clone(), key.clone()],
            },
            bindings: vec![],
        });
        plans.push(pattern_plan(
            &field.value,
            NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_map_get_operation(
                    semantic,
                    field_native.is_managed_reference(),
                )),
                args: vec![value.clone(), key],
            },
            field_native,
            Some(field_type),
            constructors,
            depth + 1,
        )?);
    }
    if key_native == NativeType::Unit {
        return Err("error[native_ir.map_pattern_key]: Unit map keys are unavailable".into());
    }
    merge(plans)
}

pub(super) fn project(
    value: NativeExpr,
    semantic: crate::runtime::native_image::managed::SemanticTypeId,
    index: usize,
    ty: NativeType,
) -> Result<NativeExpr, String> {
    let encoded = if ty.is_managed_reference() {
        encode_aggregate_field_operation(semantic, index)
    } else {
        encode_aggregate_scalar_field_operation(semantic, index)
    }
    .map_err(|error| format!("error[native_ir.pattern_projection]: {error}"))?;
    Ok(NativeExpr::ManagedOperation {
        encoded: Arc::from(encoded),
        args: vec![value],
    })
}

fn nonempty(
    value: NativeExpr,
    semantic: crate::runtime::native_image::managed::SemanticTypeId,
) -> PatternPlan {
    PatternPlan {
        predicate: NativeExpr::Not(Box::new(NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_list_is_empty_operation(semantic)),
            args: vec![value],
        })),
        bindings: vec![],
    }
}

fn empty(
    value: NativeExpr,
    semantic: crate::runtime::native_image::managed::SemanticTypeId,
) -> PatternPlan {
    PatternPlan {
        predicate: NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_list_is_empty_operation(semantic)),
            args: vec![value],
        },
        bindings: vec![],
    }
}

fn merge(plans: Vec<PatternPlan>) -> Result<PatternPlan, String> {
    let mut predicate = NativeExpr::Bool(true);
    let mut bindings = Vec::new();
    for plan in plans {
        predicate = bool_and(predicate, plan.predicate);
        bindings.extend(plan.bindings);
    }
    if bindings.len() > MAX_STRUCTURED_PATTERN_BINDINGS {
        return Err(format!(
            "error[native_ir.structured_pattern_bindings]: pattern binds more than {MAX_STRUCTURED_PATTERN_BINDINGS} values"
        ));
    }
    Ok(PatternPlan {
        predicate,
        bindings,
    })
}

fn always() -> PatternPlan {
    PatternPlan {
        predicate: NativeExpr::Bool(true),
        bindings: vec![],
    }
}

fn equality(value: NativeExpr, expected: NativeExpr, ty: NativeType) -> PatternPlan {
    PatternPlan {
        predicate: NativeExpr::Binary {
            operator: NativeBinaryOperator::Equal,
            operand_type: ty,
            left: Box::new(value),
            right: Box::new(expected),
        },
        bindings: vec![],
    }
}

pub(super) fn bool_and(left: NativeExpr, right: NativeExpr) -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (left, right),
            (NativeExpr::Bool(true), NativeExpr::Bool(false)),
        ],
    }
}

fn bool_or(left: NativeExpr, right: NativeExpr) -> NativeExpr {
    NativeExpr::If {
        clauses: vec![
            (left, NativeExpr::Bool(true)),
            (NativeExpr::Bool(true), right),
        ],
    }
}

pub(super) fn bind_values(bindings: &[PatternBinding], body: NativeExpr) -> NativeExpr {
    if bindings.is_empty() {
        body
    } else {
        NativeExpr::Let {
            bindings: bindings
                .iter()
                .map(|binding| binding.value.clone())
                .collect(),
            body: Box::new(body),
        }
    }
}

pub(super) fn extend_bindings(
    slots: &HashMap<String, usize>,
    types: &HashMap<String, NativeType>,
    start: usize,
    bindings: &[PatternBinding],
) -> (HashMap<String, usize>, HashMap<String, NativeType>) {
    let mut slots = slots.clone();
    let mut types = types.clone();
    for (index, binding) in bindings.iter().enumerate() {
        slots.insert(binding.name.clone(), start + index);
        types.insert(binding.name.clone(), binding.ty);
    }
    (slots, types)
}

pub(super) fn validate_bindings(bindings: &[PatternBinding]) -> Result<(), String> {
    let mut names = HashSet::new();
    if bindings.iter().all(|binding| names.insert(&binding.name)) {
        Ok(())
    } else {
        Err("error[native_ir.structured_pattern_binding]: duplicate binding name".to_string())
    }
}

fn managed_semantic(
    ty: NativeType,
) -> Result<crate::runtime::native_image::managed::SemanticTypeId, String> {
    match ty {
        NativeType::ManagedRef(semantic) => Ok(semantic),
        _ => Err("error[native_ir.structured_pattern_type]: value is not managed".to_string()),
    }
}
