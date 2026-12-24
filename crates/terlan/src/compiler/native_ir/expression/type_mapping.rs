//! Checked CoreIR to fixed NativeIR value-kind mapping.

use crate::compiler::native_ir::standard_abi;
use crate::runtime::native_image::managed::{ManagedClosureDescriptor, SemanticTypeId};
use crate::terlan_typeck::{CoreExpr, CoreTupleTypeElem, CoreType};

use super::{scalar_types, NativeType};

pub(crate) fn native_type(core: Option<&CoreType>, text: &str) -> Option<NativeType> {
    if let Some(core) = core {
        return NativeType::from_core(core);
    }
    match text {
        name if CoreType::is_unit_name(name) => Some(NativeType::Unit),
        "Int" => Some(NativeType::Int),
        "Float" => Some(NativeType::Float),
        "Bool" => Some(NativeType::Bool),
        "Atom" => Some(NativeType::Atom),
        "String" => Some(NativeType::StringRef),
        _ if standard_abi::bytes(text) => Some(NativeType::BytesRef),
        _ if standard_abi::binary(text) => Some(NativeType::BinaryRef),
        _ => None,
    }
}

impl NativeType {
    /// Resolve checked types without expanding a textual fallback. A fallback
    /// is meaningful only when no Core type was supplied.
    pub(in crate::compiler::native_ir) fn from_core(core: &CoreType) -> Option<Self> {
        if core.contains_deferred() {
            return None;
        }
        match core {
            // A Number whose scalar kind varies at runtime carries its checked
            // Int or Float tag in the same envelope as existential values.
            CoreType::Number => erased_reference(),
            ty if super::super::dynamic_return::is_scalar_storage(ty)
                || super::super::dynamic_return::is_open_field(ty) =>
            {
                erased_reference()
            }
            CoreType::Named(name) if name == super::super::effect_values::ERASED_VALUE_TYPE => {
                erased_reference()
            }
            CoreType::Named(name) if CoreType::is_unit_name(name) => Some(NativeType::Unit),
            CoreType::AtomLiteral(name) if matches!(name.as_str(), "Unit" | "unit") => {
                Some(NativeType::Unit)
            }
            CoreType::ValuedUnion { representation, .. } => NativeType::from_core(representation),
            CoreType::Int | CoreType::IntLiteral(_) => Some(NativeType::Int),
            CoreType::Float => Some(NativeType::Float),
            CoreType::Bool => Some(NativeType::Bool),
            CoreType::Atom | CoreType::AtomLiteral(_) => Some(NativeType::Atom),
            CoreType::Union(variants)
                if variants.iter().all(|variant| {
                    matches!(variant, CoreType::Atom | CoreType::AtomLiteral(_))
                }) =>
            {
                Some(NativeType::Atom)
            }
            CoreType::String => Some(NativeType::StringRef),
            CoreType::Binary => Some(NativeType::BinaryRef),
            // Never has no value constructor or aggregate layout. Its reference
            // carrier lets empty collections retain a distinct checked schema;
            // it does not turn an uninhabited element into an ordinary Unit value.
            core @ CoreType::Never => managed_reference_type(core),
            CoreType::Arrow {
                params,
                return_type,
            } => {
                let parameters = params
                    .iter()
                    .map(|ty| NativeType::from_core(ty).map(NativeType::boundary_type))
                    .collect::<Option<Vec<_>>>()?;
                let result = NativeType::from_core(return_type)?.boundary_type();
                ManagedClosureDescriptor::semantic_id_for_signature(&parameters, &[result])
                    .ok()
                    .map(NativeType::ManagedRef)
            }
            CoreType::Named(name) if standard_abi::bytes(name) => Some(NativeType::BytesRef),
            CoreType::Named(name) if standard_abi::binary(name) => Some(NativeType::BinaryRef),
            CoreType::Apply { constructor, args }
                if standard_abi::process_handle(constructor) && args.len() == 1 =>
            {
                Some(NativeType::Int)
            }
            CoreType::Apply { constructor, args }
                if standard_abi::message(constructor) && args.len() == 1 =>
            {
                NativeType::from_core(&args[0])
            }
            CoreType::Apply { constructor, args }
                if standard_abi::iterator(constructor) && args.len() == 1 =>
            {
                let physical = CoreType::List(Box::new(args[0].clone()));
                managed_reference_type(&physical)
            }
            CoreType::Named(name) if standard_abi::process_scalar(name) => Some(NativeType::Int),
            core @ CoreType::Named(_) => managed_reference_type(core),
            core @ (CoreType::Tuple(_)
            | CoreType::Struct { .. }
            | CoreType::Map(_)
            | CoreType::Union(_)
            | CoreType::List(_)) => managed_reference_type(core),
            core @ CoreType::Apply { constructor, .. }
                if scalar_types::managed_aggregate_constructor(constructor) =>
            {
                managed_reference_type(core)
            }
            // Generic nominal structs are retained as concrete layouts before
            // native admission. Their checked uses remain `Apply` nodes, including
            // when transparent Option/Result aliases expose them as nested union
            // payloads. Admit only qualified applications whose complete argument
            // graph is closed; unqualified/open applications must still fail rather
            // than manufacturing a managed identity without a concrete layout.
            core @ CoreType::Apply { constructor, args }
                if constructor.contains('.') && args.iter().all(closed_managed_type) =>
            {
                managed_reference_type(core)
            }
            _ => None,
        }
    }
}

pub(super) fn erased_reference() -> Option<NativeType> {
    crate::runtime::native_image::managed::managed_erased_value_semantic_id()
        .ok()
        .map(NativeType::ManagedRef)
}

fn closed_managed_type(core: &CoreType) -> bool {
    match core {
        CoreType::ValuedUnion { representation, .. } => closed_managed_type(representation),
        CoreType::Int
        | CoreType::IntLiteral(_)
        | CoreType::Float
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Never
        | CoreType::AtomLiteral(_) => true,
        // Number has a fixed tagged representation. An enclosing record
        // can use it even before the nested record descriptor is installed.
        CoreType::Number => true,
        CoreType::Term | CoreType::Dynamic | CoreType::Deferred => false,
        CoreType::Named(name) => {
            name.contains('.')
                || name.starts_with('$')
                || matches!(
                    name.as_str(),
                    "Unit"
                        | "Bytes"
                        | "Binary"
                        | "BitString"
                        | "Error"
                        | "Timer"
                        | "ExitReason"
                        | "SchedulingClass"
                )
        }
        CoreType::Apply { constructor, args } => {
            (constructor.contains('.')
                || scalar_types::managed_aggregate_constructor(constructor)
                || standard_abi::process_handle(constructor)
                || standard_abi::message(constructor))
                && args.iter().all(closed_managed_type)
        }
        CoreType::List(element) => closed_managed_type(element),
        CoreType::Tuple(elements) => elements.iter().all(|element| match element {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                closed_managed_type(ty)
            }
        }),
        CoreType::Struct { name, fields } => {
            (name.contains('.') || name.starts_with("Apply("))
                && fields.iter().all(|field| closed_managed_type(&field.ty))
        }
        CoreType::Map(fields) => fields.iter().all(|field| closed_managed_type(&field.value)),
        CoreType::Arrow {
            params,
            return_type,
        } => params.iter().all(closed_managed_type) && closed_managed_type(return_type),
        CoreType::Union(variants) => variants.iter().all(closed_managed_type),
    }
}

/// Recovers the payload from the transparent representation of `Option[T]`.
///
/// Imported interfaces may expand `Option[Nominal]` into its structural union
/// while a local constructor expression retains the nominal `Apply` spelling.
/// Both representations must own the same managed ABI identity.
pub(in crate::compiler::native_ir) fn structural_option_payload(
    ty: &CoreType,
) -> Option<&CoreType> {
    let CoreType::Union(variants) = ty else {
        return None;
    };
    if variants.len() != 2
        || !variants
            .iter()
            .any(|variant| matches!(variant, CoreType::AtomLiteral(tag) if tag == "none"))
    {
        return None;
    }
    variants.iter().find_map(|variant| {
        let CoreType::Tuple(elements) = variant else {
            return None;
        };
        let [tag, value] = elements.as_slice() else {
            return None;
        };
        matches!(tuple_element_type(tag), CoreType::AtomLiteral(tag) if tag == "some")
            .then(|| tuple_element_type(value))
    })
}

fn tuple_element_type(element: &CoreTupleTypeElem) -> &CoreType {
    match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

pub(in crate::compiler::native_ir) fn core_string_runtime_value(
    value: &str,
) -> Result<String, String> {
    if value.starts_with('"') {
        serde_json::from_str(value)
            .map_err(|error| format!("error[native_ir.string_literal]: {error}"))
    } else {
        Ok(value.to_owned())
    }
}

fn managed_reference_type(core: &CoreType) -> Option<NativeType> {
    let canonical = managed_semantic_contract(core);
    SemanticTypeId::from_canonical(&canonical)
        .ok()
        .map(NativeType::ManagedRef)
}

/// Returns the canonical managed ABI identity after applying compiler-owned
/// facade normalization. Constructor descriptors and public signatures must
/// use this same spelling or a value can have the right native kind but the
/// wrong heap semantic identity.
pub(in crate::compiler::native_ir) fn managed_semantic_contract(core: &CoreType) -> String {
    let canonical = match core {
        // Concrete generic declarations retained by struct_instances already
        // carry their complete application contract as the internal name.
        CoreType::Struct { name, .. } if name.starts_with("Apply(") => name.clone(),
        CoreType::Struct { name, .. } => CoreType::Named(name.clone()).contract_text(),
        _ => normalize_recursive_managed_type(core).contract_text(),
    };
    if canonical.len() <= 4 * 1024 {
        return canonical;
    }
    SemanticTypeId::from_canonical(&canonical)
        .map(SemanticTypeId::canonical_token)
        .unwrap_or(canonical)
}

/// Collapses repeated structural unrolling of the same recursive list union.
/// Type checking may expose one additional recursive layer at independent use
/// sites; managed identity must remain stable across those equivalent views.
pub(in crate::compiler::native_ir) fn normalize_recursive_managed_type(
    core: &CoreType,
) -> CoreType {
    // Use the same identity at any nesting depth. Generic calls can expose
    // a structural union in a list even if the consumer retained Option[T].
    if let Some(payload) = structural_option_payload(core) {
        return CoreType::Apply {
            constructor: "Option".to_owned(),
            args: vec![normalize_recursive_managed_type(payload)],
        };
    }
    fn list(element: &CoreType) -> CoreType {
        let item = super::super::dynamic_return::shared_scalar_storage(element)
            .unwrap_or_else(|| normalize_recursive_managed_type(element));
        CoreType::List(Box::new(item))
    }
    match core {
        CoreType::Struct { name, .. } => CoreType::Named(name.clone()),
        CoreType::List(element) => list(element),
        // Inferred trait outputs can retain the qualified standard List
        // constructor inside Result even when the impl returns a Core list.
        CoreType::Apply { constructor, args }
            if matches!(
                constructor.as_str(),
                "std.collections.List" | "std.collections.List.List"
            ) && args.len() == 1 =>
        {
            list(&args[0])
        }
        // Canonicalize only the standard declarations. A user type with
        // the same terminal name must retain its qualified identity.
        CoreType::Apply { constructor, args }
            if standard_abi::iterator(constructor) && args.len() == 1 =>
        {
            CoreType::Apply {
                constructor: "Iterator".into(),
                args: vec![normalize_recursive_managed_type(&args[0])],
            }
        }
        // Standard Set intrinsics use the short constructor in their managed ABI.
        CoreType::Apply { constructor, args }
            if matches!(
                constructor.as_str(),
                "std.collections.Set" | "std.collections.Set.Set"
            ) && args.len() == 1 =>
        {
            CoreType::Apply {
                constructor: "Set".into(),
                args: vec![normalize_recursive_managed_type(&args[0])],
            }
        }
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: constructor.clone(),
            args: args.iter().map(normalize_recursive_managed_type).collect(),
        },
        CoreType::Tuple(elements) => CoreType::Tuple(
            elements
                .iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => {
                        CoreTupleTypeElem::Type(normalize_recursive_managed_type(ty))
                    }
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty: normalize_recursive_managed_type(ty),
                    },
                })
                .collect(),
        ),
        CoreType::Map(fields) => CoreType::Map(
            fields
                .iter()
                .map(|field| crate::terlan_typeck::CoreMapTypeField {
                    key: field.key.clone(),
                    operator: field.operator.clone(),
                    readonly: field.readonly,
                    value: normalize_recursive_managed_type(&field.value),
                })
                .collect(),
        ),
        CoreType::Arrow {
            params,
            return_type,
        } => CoreType::Arrow {
            params: params
                .iter()
                .map(normalize_recursive_managed_type)
                .collect(),
            return_type: Box::new(normalize_recursive_managed_type(return_type)),
        },
        CoreType::Union(variants) => {
            let normalized = variants
                .iter()
                .map(normalize_recursive_managed_type)
                .collect::<Vec<_>>();
            for variant in &normalized {
                let Some(CoreType::Union(inner)) = list_type_element(variant) else {
                    continue;
                };
                if recursive_list_alias(inner).is_some()
                    && non_list_variants(&normalized) == non_list_variants(inner)
                {
                    return CoreType::Union(inner.clone());
                }
            }
            CoreType::Union(normalized)
        }
        _ => core.clone(),
    }
}

/// Returns one list element from either checked list representation.
fn list_type_element(core: &CoreType) -> Option<&CoreType> {
    match core {
        CoreType::List(element) => Some(element),
        CoreType::Apply { constructor, args }
            if standard_abi::list(constructor) && args.len() == 1 =>
        {
            Some(&args[0])
        }
        _ => None,
    }
}

/// Finds the nominal recursion anchor in a structural list union.
fn recursive_list_alias(variants: &[CoreType]) -> Option<&str> {
    let mut names = variants.iter().filter_map(|variant| {
        let CoreType::Named(name) = list_type_element(variant)? else {
            return None;
        };
        Some(name.as_str())
    });
    let name = names.next()?;
    names.next().is_none().then_some(name)
}

/// Returns ordered non-list variants for structural recursion comparison.
fn non_list_variants(variants: &[CoreType]) -> Vec<&CoreType> {
    variants
        .iter()
        .filter(|variant| list_type_element(variant).is_none())
        .collect()
}

/// Recovers the semantic type of a concrete homogeneous collection literal.
pub(crate) fn literal_collection_type(expr: &CoreExpr) -> Option<CoreType> {
    let CoreExpr::List(items) = expr else {
        return None;
    };
    super::collection_literal_types::homogeneous_list_type(items, literal_value_type)
}

/// Recovers a checked homogeneous list type when at least one item has a
/// concrete literal type and the remaining items are typed expressions.
///
/// This is intentionally used for native-image metadata inventory only. The
/// typechecker has already established list homogeneity; inventory merely
/// needs one concrete witness so lists such as `["prefix", value]` retain
/// their runtime collection descriptor.
pub(crate) fn witnessed_collection_type(expr: &CoreExpr) -> Option<CoreType> {
    let CoreExpr::List(items) = expr else {
        return None;
    };
    let mut known = items.iter().filter_map(literal_value_type);
    let element = known.next()?;
    known
        .all(|item| item == element)
        .then_some(CoreType::List(Box::new(element)))
}

fn literal_value_type(expr: &CoreExpr) -> Option<CoreType> {
    match expr {
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Atom(value) if matches!(value.as_str(), "true" | "false") => Some(CoreType::Bool),
        CoreExpr::Atom(_) => Some(CoreType::Atom),
        CoreExpr::UnaryOp { operator, operand } if operator == "-" => {
            match literal_value_type(operand) {
                Some(ty @ (CoreType::Int | CoreType::Float)) => Some(ty),
                _ => None,
            }
        }
        CoreExpr::UnaryOp { operator, operand } if operator == "~" => {
            (literal_value_type(operand) == Some(CoreType::Int)).then_some(CoreType::Int)
        }
        CoreExpr::List(_) => literal_collection_type(expr),
        CoreExpr::Tuple(items) => items
            .iter()
            .map(literal_value_type)
            .map(|item| item.map(crate::terlan_typeck::CoreTupleTypeElem::Type))
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        _ => None,
    }
}

pub(super) fn is_empty_list(expr: &CoreExpr) -> bool {
    // A generic empty literal may already have a checked bottom-element
    // cast. Only that placeholder is polymorphic at comparison sites.
    match expr {
        CoreExpr::List(items) => items.is_empty(),
        CoreExpr::Cast {
            expr,
            target_type: CoreType::List(element),
        } if **element == CoreType::Never => is_empty_list(expr),
        _ => false,
    }
}

#[cfg(test)]
mod list_identity_test {
    use super::{
        managed_semantic_contract, normalize_recursive_managed_type, CoreTupleTypeElem, CoreType,
    };

    #[test]
    fn optional_list_identity_ignores_alternative_order_and_inferred_labels() {
        let list = |inner| CoreType::List(Box::new(inner));
        let named = |element| CoreType::Apply {
            constructor: "Option".into(),
            args: vec![element],
        };
        let none = CoreType::AtomLiteral("none".into());
        let some = |field| {
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                field,
            ])
        };
        let checked = CoreType::Union(vec![
            none.clone(),
            some(CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: CoreType::Float,
            }),
        ]);
        let inferred = CoreType::Union(vec![some(CoreTupleTypeElem::Type(CoreType::Float)), none]);
        let expected = managed_semantic_contract(&list(named(CoreType::Float)));
        assert_eq!(expected, managed_semantic_contract(&list(checked)));
        assert_eq!(expected, managed_semantic_contract(&list(inferred)));
        assert_ne!(
            expected,
            managed_semantic_contract(&list(named(CoreType::Int)))
        );
    }

    #[test]
    fn only_standard_lists_share_the_builtin_nested_layout() {
        let apply = |name: &str, args: Vec<CoreType>| CoreType::Apply {
            constructor: name.to_owned(),
            args,
        };
        let element = CoreType::Named("Row".to_owned());
        for name in ["std.collections.List", "std.collections.List.List"] {
            let list = apply(name, vec![element.clone()]);
            assert_eq!(
                normalize_recursive_managed_type(&apply("Envelope", vec![list])),
                apply("Envelope", vec![CoreType::List(Box::new(element.clone()))])
            );
        }
        for unrelated in [
            apply("app.List", vec![element.clone()]),
            apply("std.collections.List", vec![]),
            apply("std.collections.List.List", vec![element.clone(), element]),
        ] {
            assert_eq!(normalize_recursive_managed_type(&unrelated), unrelated);
        }
    }
}

#[cfg(test)]
mod empty_literal_test {
    use super::super::{infer_native_type, lower_expr_with_constructors};
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn checked_empty_list_uses_its_peer_layout_in_either_order() {
        let records = CoreType::List(Box::new(CoreType::Named("Stamp".into())));
        let inputs = HashMap::from([("xs".into(), native_type(Some(&records), "").unwrap())]);
        let params = HashMap::from([("xs".into(), 0)]);
        let cast = |ty| CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(vec![])),
            target_type: CoreType::List(Box::new(ty)),
        };
        assert!(!is_empty_list(&cast(CoreType::Int)));
        for operator in ["==", "!="] {
            for flipped in [false, true] {
                let mut left = CoreExpr::Var("xs".into());
                let mut right = cast(CoreType::Never);
                if flipped {
                    std::mem::swap(&mut left, &mut right);
                }
                let expr = CoreExpr::BinaryOp {
                    operator: operator.into(),
                    left: Box::new(left),
                    right: Box::new(right),
                };
                assert_eq!(
                    infer_native_type(&expr, &inputs, &HashMap::new()),
                    Some(NativeType::Bool)
                );
                lower_expr_with_constructors(
                    &expr,
                    &params,
                    &inputs,
                    &HashMap::new(),
                    &HashMap::new(),
                    &Default::default(),
                )
                .expect("lower typed empty record list");
            }
        }
    }
}
