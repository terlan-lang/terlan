//! Type-directed lowering of concrete persistent List and Map values.

use std::collections::HashMap;
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_aggregate_layout, encode_binary_literal, encode_list_from_elements_operation,
    encode_list_prepend_operation, encode_map_empty_operation, encode_map_from_entries_operation,
    ManagedAggregateDescriptor, SemanticTypeId,
};
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CorePattern, CorePrimitiveIntrinsic, CoreTupleTypeElem, CoreType,
};

use super::empty_list_values::at_boundary as adapt_empty_list;
use super::native_type_with_constructors as native_type;
use super::{
    infer_native_type_with_constructors, lower_expr_with_constructors, NativeConstructorLayouts,
    NativeExpr, NativeType,
};
mod nullary_options;
mod record_values;
fn semantic(ty: &CoreType) -> Result<SemanticTypeId, String> {
    SemanticTypeId::from_canonical(&super::expression::managed_semantic_contract(ty))
        .map_err(|error| format!("error[native_ir.collection_type]: {error}"))
}

fn map_key_expr(key: &str, ty: &CoreType) -> Result<CoreExpr, String> {
    match ty {
        CoreType::String => serde_json::to_string(key)
            .map(CoreExpr::Binary)
            .map_err(|error| format!("error[native_ir.map_key]: {error}")),
        CoreType::Atom | CoreType::AtomLiteral(_) => Ok(CoreExpr::Atom(key.to_string())),
        CoreType::Int => key
            .parse::<i64>()
            .map(CoreExpr::Int)
            .map_err(|_| format!("error[native_ir.map_key]: `{key}` is not an Int key")),
        _ => Err(format!(
            "error[native_ir.map_key]: `{}` has no native literal-key semantics",
            ty.contract_text()
        )),
    }
}
pub(super) use nullary_options::is_none_option_value;

#[path = "collection_values/structural_maps.rs"]
mod structural_maps;

/// Lowers one collection-valued native function body from its checked result type.
pub(super) fn lower_boundary_collection_value(
    body: &CoreExpr,
    expected: Option<&CoreType>,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Option<NativeExpr>, String> {
    lower_boundary_collection_value_with_recursive_element(
        body,
        CollectionBoundary {
            expected,
            recursive_element: None,
        },
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )
}

/// Expected physical collection and its optional recursive union element contract.
#[derive(Clone, Copy)]
struct CollectionBoundary<'a> {
    expected: Option<&'a CoreType>,
    recursive_element: Option<&'a CoreType>,
}

/// Lowers one collection while retaining the transparent union that owns a
/// recursive list variant. The union remains the element contract even though
/// the concrete list variant owns the collection's physical ABI identity.
fn lower_boundary_collection_value_with_recursive_element(
    body: &CoreExpr,
    boundary: CollectionBoundary<'_>,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Option<NativeExpr>, String> {
    let CollectionBoundary {
        expected,
        recursive_element,
    } = boundary;
    let Some(expected) = expected else {
        return Ok(None);
    };
    if super::union_values::is_boxed(expected) {
        return try_lower_typed_value(
            body,
            expected,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    if let Some(adapted) =
        adapt_empty_list(body, expected, param_types, function_types, constructors)
    {
        return try_lower_typed_value(
            &adapted,
            expected,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    // A checked literal may carry the narrower type inferred before its
    // enclosing recursive union supplied the collection element contract.
    if let CoreExpr::Cast { expr, .. } = body {
        if transparent_collection_variant(expected, expr).is_some() {
            return lower_boundary_collection_value_with_recursive_element(
                expr,
                CollectionBoundary {
                    expected: Some(expected),
                    recursive_element,
                },
                params,
                param_types,
                functions,
                function_types,
                constructors,
            );
        }
    }
    if let Some(collection_type) = transparent_collection_variant(expected, body) {
        if matches!(
            collection_shape(collection_type),
            Some(CollectionShape::List(_))
        ) {
            let physical = recursive_union_list_type(collection_type, expected);
            return lower_boundary_collection_value_with_recursive_element(
                body,
                CollectionBoundary {
                    expected: Some(&physical),
                    recursive_element: Some(expected),
                },
                params,
                param_types,
                functions,
                function_types,
                constructors,
            );
        }
        return lower_boundary_collection_value_with_recursive_element(
            body,
            CollectionBoundary {
                expected: Some(collection_type),
                recursive_element: None,
            },
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    if let CoreExpr::Cast { expr, target_type } = body {
        let expected_native = native_type(Some(expected), &expected.contract_text(), constructors);
        let target_native = native_type(
            Some(target_type),
            &target_type.contract_text(),
            constructors,
        );
        if target_type == expected
            || super::structured_case::control_types_equivalent(target_type, expected)
            || expected_native == target_native
        {
            return lower_boundary_collection_value_with_recursive_element(
                expr,
                CollectionBoundary {
                    expected: Some(expected),
                    recursive_element,
                },
                params,
                param_types,
                functions,
                function_types,
                constructors,
            );
        }
    }
    if matches!(body, CoreExpr::RecordConstruct { .. }) {
        return record_values::lower(
            body,
            expected,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map_err(String::from);
    }
    if let Some(ty) = native_type(Some(expected), &expected.contract_text(), constructors) {
        if let Some(value) =
            super::constructors::lower_zero_field_managed_variant(body, ty, constructors)?
        {
            return Ok(Some(value));
        }
    }
    if let Some(expr) = super::expression::collection_cast_source(
        body,
        expected,
        param_types,
        function_types,
        constructors,
    ) {
        return lower_boundary_collection_value(
            expr,
            Some(expected),
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    if let (CoreExpr::Map(fields), CoreType::Map(field_types)) = (body, expected) {
        return structural_maps::lower(
            fields,
            field_types,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map(Some)
        .map_err(String::from);
    }
    let tagged = match (expected, body) {
        (CoreType::Union(_), CoreExpr::Tuple(items)) => items
            .first()
            .and_then(checked_atom_literal)
            .map(|tag| (tag, TaggedSource::Literal(items))),
        (CoreType::Union(variants), _) => projected_tuple(
            variants,
            body,
            native_type(Some(expected), &expected.contract_text(), constructors),
            Some(constructors),
            |producer| {
                infer_native_type_with_constructors(
                    producer,
                    param_types,
                    function_types,
                    constructors,
                )
            },
        )
        .map(|(tag, semantic)| (tag, TaggedSource::Projected(semantic))),
        _ => None,
    };
    if let (CoreType::Union(variants), Some((tag, source))) = (expected, tagged) {
        let Some((discriminant, elements)) = tagged_union_variant(variants, tag) else {
            return Ok(None);
        };
        let variant_name =
            super::constructors::structural_union_variant_name(variants, discriminant).ok_or_else(
                || "error[native_ir.union_value]: tagged tuple has an empty atom".to_string(),
            )?;
        let canonical = super::expression::managed_semantic_contract(expected);
        let fields = elements
            .iter()
            .skip(1)
            .enumerate()
            .map(|(index, element)| {
                let ty = constructors.payload_type(tuple_element_type(element));
                native_type(Some(ty), &ty.contract_text(), constructors)
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.union_value_type]: unsupported union field `{}`",
                            ty.contract_text()
                        )
                    })
                    .and_then(super::constructors::managed_field_type)
                    .map(|ty| {
                        (
                            super::constructors::canonical_structural_field_name(
                                &canonical,
                                &variant_name,
                                index,
                                tuple_element_name(element).as_deref(),
                            ),
                            ty,
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let descriptor = Arc::new(
            ManagedAggregateDescriptor::constructor(
                &canonical,
                &variant_name,
                super::constructors::structural_discriminant(
                    expected,
                    u32::try_from(discriminant).map_err(|_| {
                        "error[native_ir.union_value]: discriminant exceeds u32".to_string()
                    })?,
                ),
                u32::try_from(variants.len()).map_err(|_| {
                    "error[native_ir.union_value]: variant count exceeds u32".to_string()
                })?,
                fields,
            )
            .map_err(|error| format!("error[native_ir.union_value_layout]: {error}"))?,
        );
        let encoded_layout = Arc::from(
            encode_aggregate_layout(&descriptor)
                .map_err(|error| format!("error[native_ir.union_value_abi]: {error}"))?,
        );
        let mut producer = None;
        let fields = match source {
            TaggedSource::Literal(items) => {
                if items.len() != elements.len() {
                    return Err(
                        "error[native_ir.union_value]: tagged tuple value arity mismatch"
                            .to_string(),
                    );
                }
                items
                    .iter()
                    .skip(1)
                    .zip(elements.iter().skip(1))
                    .map(|(item, element)| {
                        lower_typed_value(
                            item,
                            constructors.payload_type(tuple_element_type(element)),
                            params,
                            param_types,
                            functions,
                            function_types,
                            constructors,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            TaggedSource::Projected(semantic) => {
                // Preserve effects and sharing even when several payloads
                // are read from a single helper call.
                producer = Some(lower_expr_with_constructors(
                    body,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?);
                let local = params
                    .values()
                    .copied()
                    .max()
                    .map_or(0, |n| n.saturating_add(1));
                elements
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(offset, element)| {
                        let ty = constructors.payload_type(tuple_element_type(element));
                        let native = native_type(Some(ty), &ty.contract_text(), constructors)
                            .ok_or_else(|| {
                                format!(
                                    "error[native_ir.union_value_type]: unsupported union field {}",
                                    ty.contract_text()
                                )
                            })?;
                        super::structured_case::project(
                            NativeExpr::Param(local),
                            semantic,
                            offset,
                            native,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        let value = NativeExpr::Construct {
            descriptor,
            encoded_layout,
            fields,
        };
        return Ok(Some(match producer {
            Some(input) => NativeExpr::Let {
                bindings: vec![input],
                body: Box::new(value),
            },
            None => value,
        }));
    }
    if let (CoreExpr::Tuple(items), CoreType::Tuple(elements)) = (body, expected) {
        if items.len() != elements.len() {
            return Err("error[native_ir.tuple_value]: tuple value arity mismatch".to_string());
        }
        let element_types = elements
            .iter()
            .map(|element| match element {
                CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
            })
            .collect::<Vec<_>>();
        let fields = element_types
            .iter()
            .map(|ty| {
                native_type(Some(ty), &ty.contract_text(), constructors)
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.tuple_value_type]: unsupported tuple field `{}`",
                            ty.contract_text()
                        )
                    })
                    .and_then(super::constructors::managed_field_type)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let descriptor = Arc::new(
            ManagedAggregateDescriptor::tuple(
                &super::expression::managed_semantic_contract(expected),
                fields,
            )
            .map_err(|error| format!("error[native_ir.tuple_value_layout]: {error}"))?,
        );
        let encoded_layout = Arc::from(
            encode_aggregate_layout(&descriptor)
                .map_err(|error| format!("error[native_ir.tuple_value_abi]: {error}"))?,
        );
        let fields = items
            .iter()
            .zip(element_types)
            .map(|(item, ty)| {
                lower_typed_value(
                    item,
                    ty,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(Some(NativeExpr::Construct {
            descriptor,
            encoded_layout,
            fields,
        }));
    }
    let shape = match (body, super::collections::fixed_array(expected)) {
        (CoreExpr::List(items), Some((size, element))) if size == items.len() => {
            Some(CollectionShape::List(element))
        }
        (CoreExpr::List(_), Some(_)) => {
            return Err(
                "error[native_ir.array_size]: literal length does not match fixed array".into(),
            )
        }
        _ => collection_shape(expected),
    };
    match (body, shape) {
        (CoreExpr::Intrinsic(call), Some(CollectionShape::List(_)))
            if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
                && call.args.is_empty() =>
        {
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_list_from_elements_operation(semantic(expected)?)),
                args: Vec::new(),
            }))
        }
        (CoreExpr::Intrinsic(call), Some(CollectionShape::Map(_, _)))
            if call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew)
                && call.args.is_empty() =>
        {
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_map_empty_operation(semantic(expected)?)),
                args: Vec::new(),
            }))
        }
        (CoreExpr::List(items), Some(CollectionShape::List(element))) => {
            let semantic = semantic(expected)?;
            let element = recursive_element.unwrap_or(element);
            let args = lower_typed_values(
                items,
                element,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_list_from_elements_operation(semantic)),
                args,
            }))
        }
        (
            CoreExpr::ConstructorCall {
                constructor, args, ..
            },
            Some(CollectionShape::List(element)),
        ) if crate::compiler::native_ir::standard_abi::list(constructor) => {
            let semantic = semantic(expected)?;
            let args = lower_typed_values(
                args,
                recursive_element.unwrap_or(element),
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_list_from_elements_operation(semantic)),
                args,
            }))
        }
        (CoreExpr::ListCons { head, tail }, Some(CollectionShape::List(element))) => {
            let semantic = semantic(expected)?;
            let head = lower_typed_value(
                head,
                recursive_element.unwrap_or(element),
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            let lowered_tail = lower_boundary_collection_value_with_recursive_element(
                tail,
                CollectionBoundary {
                    expected: Some(expected),
                    recursive_element,
                },
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            let tail = if let Some(lowered_tail) = lowered_tail {
                lowered_tail
            } else {
                lower_expr_with_constructors(
                    tail,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?
            };
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_list_prepend_operation(semantic)),
                args: vec![head, tail],
            }))
        }
        (CoreExpr::Map(fields), Some(CollectionShape::Map(key, value))) => {
            let semantic = semantic(expected)?;
            let mut args = Vec::with_capacity(fields.len().saturating_mul(2));
            for field in fields {
                let key_expr = map_key_expr(&field.key, key)?;
                args.push(lower_typed_value(
                    &key_expr,
                    key,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?);
                args.push(lower_typed_value(
                    &field.value,
                    value,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?);
            }
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_map_from_entries_operation(semantic)),
                args,
            }))
        }
        (
            CoreExpr::ConstructorCall {
                constructor, args, ..
            },
            Some(CollectionShape::Map(key, value)),
        ) if super::standard_abi::map(constructor) => {
            let semantic = semantic(expected)?;
            let mut lowered = Vec::with_capacity(args.len().saturating_mul(2));
            for entry in args {
                let CoreExpr::Tuple(items) = entry else {
                    return Err(
                        "error[native_ir.map_constructor_entry]: Map entries must be {key, value} tuples"
                            .to_string(),
                    );
                };
                let [entry_key, entry_value] = items.as_slice() else {
                    return Err(
                        "error[native_ir.map_constructor_entry]: Map entries must contain two values"
                            .to_string(),
                    );
                };
                lowered.push(lower_typed_value(
                    entry_key,
                    key,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?);
                lowered.push(lower_typed_value(
                    entry_value,
                    value,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )?);
            }
            Ok(Some(NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_map_from_entries_operation(semantic)),
                args: lowered,
            }))
        }
        _ => Ok(None),
    }
}

/// Replaces a recursive list variant's nominal element anchor with the owning
/// transparent union while preserving the source list constructor spelling.
fn recursive_union_list_type(collection: &CoreType, union: &CoreType) -> CoreType {
    match collection {
        CoreType::List(_) => CoreType::List(Box::new(union.clone())),
        CoreType::Apply { constructor, .. } => CoreType::Apply {
            constructor: constructor.clone(),
            args: vec![union.clone()],
        },
        _ => collection.clone(),
    }
}

enum TaggedSource<'a> {
    Literal(&'a [CoreExpr]),
    Projected(SemanticTypeId),
}

/// Inference and lowering must agree on every representation-changing
/// tuple projection. Validate the producer independently of the outer cast.
pub(super) fn projected_tuple<'a>(
    variants: &'a [CoreType],
    body: &CoreExpr,
    target: Option<NativeType>,
    constructors: Option<&NativeConstructorLayouts>,
    infer: impl FnOnce(&CoreExpr) -> Option<NativeType>,
) -> Option<(&'a str, SemanticTypeId)> {
    let (producer, witness) = match body {
        CoreExpr::Cast {
            expr,
            target_type: ty @ CoreType::Tuple(_),
        } => (expr.as_ref(), Some(ty)),
        _ => (body, None),
    };
    if !matches!(producer, CoreExpr::Var(_) | CoreExpr::Call { .. })
        && !matches!(producer, CoreExpr::FieldAccess { base, .. } if matches!(base.as_ref(), CoreExpr::Var(_)))
    {
        return None;
    }
    let actual = infer(producer);
    if actual == target {
        return None;
    }
    let NativeType::ManagedRef(semantic) = actual? else {
        return None;
    };
    let raw_type = |ty: &CoreType| super::expression::native_type(Some(ty), &ty.contract_text());
    // A checked tuple witness identifies its physical storage including field
    // names. Only top-level labels may differ. Each payload keeps its own ABI.
    let source = witness.filter(|ty| raw_type(ty) == actual);
    let mut matching = variants.iter().filter_map(|variant| {
        let CoreType::Tuple(elements) = variant else {
            return None;
        };
        let CoreType::AtomLiteral(tag) = tuple_element_type(elements.first()?) else {
            return None;
        };
        let labels_only = source.is_some_and(|ty| {
            let CoreType::Tuple(items) = ty else {
                return false;
            };
            super::structured_case::control_types_equivalent(variant, ty)
                && items.iter().zip(elements).all(|(left, right)| {
                    let left = raw_type(tuple_element_type(left));
                    left.is_some() && left == raw_type(tuple_element_type(right))
                })
        });
        if labels_only || raw_type(variant) == actual {
            return Some(tag.as_str());
        }
        // A constructor stored in a local can lose its outer field labels.
        // Authenticate the full positional tuple, including the literal tag
        // and each nested payload layout, before projecting from that local.
        if witness.is_some() || !matches!(producer, CoreExpr::Var(_)) {
            return None;
        }
        let positional = CoreType::Tuple(
            elements
                .iter()
                .map(|e| {
                    let ty = tuple_element_type(e);
                    CoreTupleTypeElem::Type(constructors.map_or(ty, |c| c.payload_type(ty)).clone())
                })
                .collect(),
        );
        (raw_type(&positional) == actual).then_some(tag.as_str())
    });
    let tag = matching.next()?;
    let same_tag = |ty: &&CoreType| {
        let CoreType::Tuple(fields) = ty else {
            return false;
        };
        matches!(fields.first().map(tuple_element_type), Some(CoreType::AtomLiteral(name)) if name == tag)
    };
    if matching.next().is_some() || variants.iter().filter(same_tag).count() != 1 {
        return None;
    }
    Some((tag, semantic))
}

fn tagged_union_variant<'a>(
    variants: &'a [CoreType],
    expected_tag: &str,
) -> Option<(usize, &'a [CoreTupleTypeElem])> {
    variants.iter().enumerate().find_map(|(index, variant)| {
        let CoreType::Tuple(elements) = variant else {
            return None;
        };
        let tag = elements.first().map(tuple_element_type);
        matches!(tag, Some(CoreType::AtomLiteral(tag)) if tag == expected_tag)
            .then_some((index, elements.as_slice()))
    })
}

/// Transparent aliases can expose a tagged tuple while its context still
/// uses the applied Option or Result. Expressions and patterns must project
/// the same payload from that context.
pub(super) fn applied_variant_payload<'a>(ty: &'a CoreType, tag: &str) -> Option<&'a CoreType> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    match (constructor.rsplit('.').next()?, tag, args.as_slice()) {
        ("Option", "some", [value])
        | ("Result", "ok", [value, _])
        | ("Result", "error", [_, value]) => Some(value),
        _ => None,
    }
}

pub(super) fn tagged_variant_name(tag: &str) -> Option<String> {
    if tag == "error" {
        return Some("Err".to_string());
    }
    let mut chars = tag.chars();
    Some(chars.next()?.to_uppercase().chain(chars).collect())
}

fn tuple_element_name(element: &CoreTupleTypeElem) -> Option<String> {
    match element {
        CoreTupleTypeElem::Type(_) => None,
        CoreTupleTypeElem::Field { name, .. } => Some(name.clone()),
    }
}

fn tuple_element_type(element: &CoreTupleTypeElem) -> &CoreType {
    match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

/// Recovers a checked atom literal through representation-preserving casts.
/// Tagged valued-union tuples carry their discriminant this way after type
/// checking, so requiring a bare atom misclassifies them as collections.
fn checked_atom_literal(value: &CoreExpr) -> Option<&str> {
    match value {
        CoreExpr::Atom(value) => Some(value),
        CoreExpr::Cast { expr, .. } => checked_atom_literal(expr),
        _ => None,
    }
}

enum CollectionShape<'a> {
    List(&'a CoreType),
    Map(&'a CoreType, &'a CoreType),
}

fn collection_shape(ty: &CoreType) -> Option<CollectionShape<'_>> {
    match ty {
        CoreType::List(element) => Some(CollectionShape::List(element)),
        CoreType::Apply { constructor, args }
            if crate::compiler::native_ir::standard_abi::list(constructor) && args.len() == 1 =>
        {
            Some(CollectionShape::List(&args[0]))
        }
        _ => crate::compiler::native_ir::collection_intrinsic_specialization::map_elements(ty)
            .map(|(key, value)| CollectionShape::Map(key, value)),
    }
}

/// Selects the sole concrete collection variant represented transparently by
/// one structural union for a literal collection value.
pub(super) fn transparent_collection_variant<'a>(
    target: &'a CoreType,
    value: &CoreExpr,
) -> Option<&'a CoreType> {
    let CoreType::Union(variants) = target else {
        return None;
    };
    let matches_value = |variant: &&CoreType| match (value, collection_shape(variant)) {
        (CoreExpr::List(_), Some(CollectionShape::List(_))) => true,
        (CoreExpr::Map(_), Some(CollectionShape::Map(_, _))) => true,
        (CoreExpr::ConstructorCall { constructor, .. }, Some(CollectionShape::List(_))) => {
            crate::compiler::native_ir::standard_abi::list(constructor)
        }
        (CoreExpr::ConstructorCall { constructor, .. }, Some(CollectionShape::Map(_, _))) => {
            super::standard_abi::map(constructor)
        }
        _ => false,
    };
    let mut matching = variants.iter().filter(matches_value);
    let selected = matching.next()?;
    matching.next().is_none().then_some(selected)
}
use typed_values::lower_typed_values;
pub(super) fn lower_typed_value(
    value: &CoreExpr,
    expected: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<NativeExpr, String> {
    let lowered = try_lower_typed_value(
        value,
        expected,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )?;
    if let Some(lowered) = lowered {
        return Ok(lowered);
    }
    if is_general_control_value(value) {
        let contextual = CoreExpr::Cast {
            expr: Box::new(value.clone()),
            target_type: expected.clone(),
        };
        return lower_expr_with_constructors(
            &contextual,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        );
    }
    Err(format!(
        "error[native_ir.collection_value]: cannot infer `{value:?}` as `{}`",
        expected.contract_text()
    ))
}

#[path = "collection_values/typed_values.rs"]
mod typed_values;
use typed_values::is_general_control_value;
pub(super) use typed_values::try_lower_typed_value;
