//! Concrete, descriptor-owned storage for untagged closed unions.
use super::{NativeConstructorLayouts, NativeExpr, NativeType};
use crate::runtime::native_image::managed::{encode_aggregate_layout, ManagedAggregateDescriptor};
use crate::terlan_typeck::{CoreExpr, CoreTupleTypeElem, CoreType};
use std::collections::HashMap;
use std::sync::Arc;

mod widen;
pub(super) use widen::lower_widening;

pub(super) const VARIANT_PREFIX: &str = "$native.union.";

/// Tagged sums retain their established constructor ABI; enum-only unions stay atoms.
fn candidate_members(ty: &CoreType) -> Option<&[CoreType]> {
    let CoreType::Union(variants) = ty else {
        return None;
    };
    if variants
        .iter()
        .all(|v| matches!(v, CoreType::Atom | CoreType::AtomLiteral(_)))
    {
        return None;
    }
    // A union of opaque references and recursive lists has a transparent
    // reference ABI. Record members instead need a checked discriminant
    // before destructuring, even when their sibling is a nominal list.
    if variants.iter().any(|member| matches!(member, CoreType::List(item) if matches!(item.as_ref(), CoreType::Named(_))))
        && variants.iter().all(|member| {
            matches!(member, CoreType::Named(_) | CoreType::List(_))
                || super::application::is_native_handle(member)
        })
    {
        return None;
    }
    (!variants.iter().all(|v| match v {
        CoreType::AtomLiteral(_) => true,
        CoreType::Tuple(items) => matches!(
            items.first(),
            Some(CoreTupleTypeElem::Type(CoreType::AtomLiteral(_)))
                | Some(CoreTupleTypeElem::Field {
                    ty: CoreType::AtomLiteral(_),
                    ..
                })
        ),
        _ => false,
    }))
    .then_some(variants)
}

/// Test representation eligibility without allocating layout descriptors.
pub(super) fn is_boxed(ty: &CoreType) -> bool {
    candidate_members(ty).is_some_and(|members| {
        members
            .iter()
            .all(|member| NativeType::from_core(member).is_some())
    })
}

/// A concrete union and its distinct physical kinds in first-declaration order.
pub(super) struct BoxedUnion<'a> {
    ty: &'a CoreType,
    kinds: Vec<NativeType>,
}

impl<'a> BoxedUnion<'a> {
    pub(super) fn resolve(ty: &'a CoreType) -> Option<Self> {
        let mut kinds = Vec::new();
        // An unresolved member keeps the entire union on the tagged-sum path.
        for member in candidate_members(ty)? {
            let kind = NativeType::from_core(member)?;
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        Some(Self { ty, kinds })
    }

    /// Build descriptors only after the caller selects the boxed storage path.
    pub(super) fn layouts(
        self,
    ) -> Result<Vec<(NativeType, Arc<ManagedAggregateDescriptor>)>, String> {
        let Self { ty, kinds } = self;
        let count =
            u32::try_from(kinds.len()).map_err(|_| "union has too many native member kinds")?;
        let canonical = super::expression::managed_semantic_contract(ty);
        kinds
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let descriptor = ManagedAggregateDescriptor::constructor(
                    &canonical,
                    &format!("{VARIANT_PREFIX}{index}"),
                    index as u32,
                    count,
                    vec![(
                        Some("value".to_string()),
                        super::constructors::managed_field_type(kind)?,
                    )],
                )
                .map_err(|error| error.to_string())?;
                Ok((kind, Arc::new(descriptor)))
            })
            .collect()
    }
}

/// Non-boxed unions have no physical variant descriptors to register.
pub(super) fn layouts(
    ty: &CoreType,
) -> Result<Vec<(NativeType, Arc<ManagedAggregateDescriptor>)>, String> {
    match BoxedUnion::resolve(ty) {
        Some(boxed) => boxed.layouts(),
        None => Ok(Vec::new()),
    }
}

pub(super) fn lower(
    value: &CoreExpr,
    target: &CoreType,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<Option<NativeExpr>, String> {
    let Some(boxed) = BoxedUnion::resolve(target) else {
        return Ok(None);
    };
    // A nested list literal may already carry its inferred, narrower
    // element type. Rebuild only literals with a unique list alternative,
    // leaving non-literal casts and other union members intact.
    let mut value = value;
    while let CoreExpr::Cast { expr, target_type } = value {
        if super::collection_intrinsic_specialization::list_element(target_type).is_none()
            || super::collection_values::transparent_collection_variant(target, expr).is_none()
        {
            break;
        }
        value = expr;
    }
    // Retain checked aggregate fields: scalar ABI inference cannot recover a
    // record literal's layout or a tagged tuple's singleton enum identity.
    if let CoreType::Union(members) = target {
        let matches_field = |field: &CoreExpr, expected: &CoreType| {
            if let (CoreExpr::Atom(actual), CoreType::AtomLiteral(tag)) = (field, expected) {
                return actual == tag;
            }
            // Unknown aggregate fields can only be resolved by a unique
            // surrounding contract. The typed lowerer checks every field.
            let source = super::infer_native_type_with_constructors(
                field,
                param_types,
                function_types,
                constructors,
            );
            source.is_none_or(|source| {
                NativeType::from_core(expected) == Some(source)
                    || matches!(expected, CoreType::Union(variants) if variants.iter().any(|variant|
                        NativeType::from_core(variant) == Some(source)))
                    || matches!(
                        (expected, source),
                        (CoreType::Number, NativeType::Int | NativeType::Float)
                    )
            })
        };
        let candidates = members
            .iter()
            .filter(|member| match (value, member) {
                (CoreExpr::Tuple(items), CoreType::Tuple(fields))
                    if fields.len() == items.len() =>
                {
                    items.iter().zip(fields).all(|(item, field)| {
                        let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) =
                            field;
                        matches_field(item, ty)
                    })
                }
                (CoreExpr::Map(fields), CoreType::Map(types)) if fields.len() == types.len() => {
                    fields.iter().all(|field| {
                        types
                            .iter()
                            .find(|ty| ty.key == field.key)
                            .is_some_and(|ty| matches_field(&field.value, &ty.value))
                    })
                }
                _ => false,
            })
            .collect::<Vec<_>>();
        if let [member] = candidates.as_slice() {
            let kind = NativeType::from_core(member)
                .ok_or("union aggregate has no native representation")?;
            let (_, descriptor) = boxed
                .layouts()?
                .into_iter()
                .find(|(candidate, _)| *candidate == kind)
                .ok_or("union aggregate layout is missing")?;
            let field = super::collection_values::lower_typed_value(
                value,
                member,
                params,
                param_types,
                functions,
                function_types,
                constructors,
            )?;
            return construct_member(descriptor, field).map(Some);
        }
    }
    // A generic record literal carries the nominal constructor but not
    // its substitutions. Use the checked member and its registered layout.
    let checked_member = match (value, target) {
        (CoreExpr::RecordConstruct { name, .. }, CoreType::Union(members))
            if members.iter().any(|member| {
                matches!(member,
                CoreType::Struct { name: constructor, .. }
                | CoreType::Apply { constructor, .. } if constructor == name)
            }) =>
        {
            Some(record_variant(name, members)?.1)
        }
        // An empty collection's standalone type carries no element
        // witness. The unique checked collection member supplies it.
        _ => super::collection_values::transparent_collection_variant(target, value),
    };
    let source = if let Some(member) = checked_member {
        NativeType::from_core(member)
    } else {
        super::infer_native_type_with_constructors(value, param_types, function_types, constructors)
    }
    .ok_or_else(|| format!("error[native_ir.union_source]: cannot infer {value:?}"))?;
    let expected = NativeType::from_core(target).ok_or("union has no native identity")?;
    if source == expected {
        return super::lower_expr_with_constructors(
            value,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )
        .map(Some);
    }
    let Some((_, descriptor)) = boxed
        .layouts()?
        .into_iter()
        .find(|(kind, _)| *kind == source)
    else {
        if let Some(converted) =
            lower_widening(source, target, expected, params, constructors, || {
                super::lower_expr_with_constructors(
                    value,
                    params,
                    param_types,
                    functions,
                    function_types,
                    constructors,
                )
            })?
        {
            return Ok(Some(converted));
        }
        return Err(format!(
            "error[native_ir.union_member]: {source:?} is not a native member of {}",
            target.contract_text()
        ));
    };
    let field = if let Some(member) = checked_member {
        super::collection_values::lower_typed_value(
            value,
            member,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )?
    } else {
        super::lower_expr_with_constructors(
            value,
            params,
            param_types,
            functions,
            function_types,
            constructors,
        )?
    };
    construct_member(descriptor, field).map(Some)
}

pub(super) fn box_member(
    target: &CoreType,
    source: NativeType,
    field: NativeExpr,
) -> Result<NativeExpr, String> {
    let (_, descriptor) = layouts(target)?
        .into_iter()
        .find(|(kind, _)| *kind == source)
        .ok_or_else(|| {
            format!(
                "error[native_ir.union_member]: no layout for {source:?} in {}",
                target.contract_text()
            )
        })?;
    construct_member(descriptor, field)
}

fn construct_member(
    descriptor: Arc<ManagedAggregateDescriptor>,
    field: NativeExpr,
) -> Result<NativeExpr, String> {
    let encoded_layout = encode_aggregate_layout(&descriptor)
        .map_err(|error| error.to_string())?
        .into();
    Ok(NativeExpr::Construct {
        descriptor,
        encoded_layout,
        fields: vec![field],
    })
}

/// Select by qualified identity. A constructor alone cannot choose between
/// multiple instantiations of the same nominal declaration.
pub(super) fn record_variant<'a>(
    name: &str,
    members: &'a [CoreType],
) -> Result<(usize, &'a CoreType), String> {
    let mut matches = members
        .iter()
        .enumerate()
        .filter(|(_, member)| match member {
            CoreType::Struct { name: identity, .. }
            | CoreType::Apply {
                constructor: identity,
                ..
            } => identity == name,
            _ => false,
        });
    match (matches.next(), matches.next()) {
        (Some(member), None) => Ok(member),
        (None, _) => Err(format!(
            "error[native_ir.record_identity]: `{name}` is not a declared record variant"
        )),
        _ => Err(format!(
            "error[native_ir.record_identity]: `{name}` has multiple declared record variants"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxed_layouts_follow_first_appearance_and_exclude_unresolved_and_tagged_sums() {
        let union = CoreType::Union(vec![
            CoreType::String,
            CoreType::IntLiteral(9),
            CoreType::Int,
            CoreType::Bool,
            CoreType::String,
            CoreType::Float,
        ]);
        let expected = [
            NativeType::StringRef,
            NativeType::Int,
            NativeType::Bool,
            NativeType::Float,
        ];
        assert!(is_boxed(&union));
        let resolved = layouts(&union).unwrap();
        assert_eq!(resolved.len(), expected.len());
        for (index, (kind, layout)) in resolved.iter().enumerate() {
            assert_eq!(*kind, expected[index]);
            assert_eq!(layout.discriminant(), Some(index as u32));
        }
        for other in [
            CoreType::Union(vec![
                CoreType::Bool,
                CoreType::List(Box::new(CoreType::Deferred)),
            ]),
            CoreType::Union(vec![
                CoreType::AtomLiteral("none".into()),
                CoreType::Tuple(vec![
                    CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
                    CoreTupleTypeElem::Type(CoreType::String),
                ]),
            ]),
            CoreType::Union(vec![
                CoreType::AtomLiteral("a".into()),
                CoreType::AtomLiteral("b".into()),
            ]),
            CoreType::Union(vec![
                CoreType::Named("app.Leaf".into()),
                CoreType::List(Box::new(CoreType::Named("app.Tree".into()))),
            ]),
        ] {
            assert!(!is_boxed(&other));
            assert!(layouts(&other).unwrap().is_empty());
        }
    }

    #[test]
    fn applied_record_variants_require_a_unique_provider_and_layout() {
        let applied = |ty| CoreType::Apply {
            constructor: "provider.Failure".into(),
            args: vec![ty],
        };
        let members = [applied(CoreType::Int), applied(CoreType::String)];
        assert!(record_variant("other.Failure", &members).is_err());
        assert!(record_variant("provider.Failure", &members).is_err());
        assert_eq!(
            record_variant("provider.Failure", &members[..1]).unwrap(),
            (0, &members[0])
        );
    }

    #[test]
    fn imported_failure_preserves_the_saved_record_and_cause() {
        super::super::source_constructor_test::check_sources(&[
            r#"module sample.Consumer.
import sample.Commit.{Failure, attempt}.
import std.core.Result.Err.
struct Snapshot { count: Int }.
pub check(): Bool ->
    let snapshot = Snapshot(count = 17);
    case attempt[Snapshot](snapshot) {
        Err(Failure {value: saved, cause: reason}) ->
            saved.count == 17 and reason.message == "failed";
        _ -> false
    }."#,
            r#"module sample.Commit.
import std.core.{Result, Error}.
import std.core.Result.Err.
type Failed.
pub struct Failure[T] { value: T, cause: Error }.
pub attempt[T](value: T): Result[T, Failure[T] | Error] ->
    Err(Failure(value = value, cause = Error(Failed, "failed")))."#,
            include_str!("../../../../../std/core/Error.terl"),
            include_str!("../../../../../std/core/Result.terl"),
        ]);
    }
}
