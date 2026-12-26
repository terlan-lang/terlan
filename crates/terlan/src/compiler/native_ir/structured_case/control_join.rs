//! Structural product joins for direct arms and nested alternatives.

use super::{merge_control_types, tuple_element_type, CoreExpr, CoreTupleTypeElem, CoreType};
use crate::compiler::native_ir::standard_abi;

/// Keep nullary alternatives pending until all exits of one expression
/// have supplied their evidence. A handler can provide the only Some value.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct ControlResult {
    result: Option<CoreType>,
    inherited_none: bool,
}

impl ControlResult {
    pub(in crate::compiler::native_ir) fn include(
        &mut self,
        body: &CoreExpr,
        infer: impl FnOnce() -> Option<CoreType>,
    ) -> Option<()> {
        if is_nullary_none(body) {
            self.inherited_none = true;
        } else {
            let found = infer()?;
            self.result = Some(match self.result.take() {
                Some(previous) => merge_control_types(previous, found)?,
                None => found,
            });
        }
        Some(())
    }

    pub(in crate::compiler::native_ir) fn finish(self) -> Option<CoreType> {
        complete_control_result(self.result?, self.inherited_none)
    }
}

/// Recover positional variants at a native boundary without changing
/// labelled declarations or widening a stored list of exact constructors.
pub(in crate::compiler::native_ir) fn canonical_boundary_variant(
    core: &CoreType,
    constructors: &super::NativeConstructorLayouts,
) -> Option<CoreType> {
    let mut element = core;
    while let CoreType::List(inner) = element {
        element = inner;
    }
    let inferred = match element {
        CoreType::Union(variants) => {
            variants.iter().any(|arm| matches!(arm, CoreType::Tuple(_)))
                && variants.iter().all(super::is_tagged_variant)
                && super::payload_labels(element) == 0
        }
        _ => tagged_some_tuple(core),
    };
    inferred
        .then(|| super::canonical_control_type(core.clone(), constructors))
        .filter(|canonical| canonical != core)
}

/// Nested arms can return a whole union. Join a shared tag's single
/// payload just as we do when the two constructors are direct arms.
/// Preserve the original order and the correlation of multi-field tuples.
pub(super) fn add_variant(variants: &mut Vec<CoreType>, incoming: CoreType) {
    if variants.contains(&incoming) {
        return;
    }
    if let Some((tag, payload)) = single_payload(&incoming) {
        for existing in variants.iter_mut() {
            let Some((existing_tag, previous)) = single_payload(existing) else {
                continue;
            };
            if tag != existing_tag {
                continue;
            }
            // Match the declared Option order used by complete_control_result.
            // The two branch orders must produce one managed payload layout.
            let none_after_some = tagged_some_tuple(previous)
                && matches!(payload, CoreType::AtomLiteral(name) if name == "none");
            let joined = if none_after_some {
                merge_control_types(incoming.clone(), existing.clone())
            } else {
                merge_control_types(existing.clone(), incoming.clone())
            };
            if let Some(joined) = joined {
                *existing = joined;
                return;
            }
        }
    }
    variants.push(incoming);
}

fn single_payload(variant: &CoreType) -> Option<(&str, &CoreType)> {
    let CoreType::Tuple(elements) = variant else {
        return None;
    };
    let [tag, payload] = elements.as_slice() else {
        return None;
    };
    match tuple_element_type(tag) {
        CoreType::AtomLiteral(name) => Some((name, tuple_element_type(payload))),
        _ => None,
    }
}

/// A nullary None in the first position of a product can look like a
/// constructor tag. Its sibling must prove that this slot holds an Option.
/// Keep distinct constructor tags as alternatives of the enclosing union.
pub(super) fn join_tuple_fields(left: &[CoreTupleTypeElem], right: &[CoreTupleTypeElem]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    match (
        left.first().map(tuple_element_type),
        right.first().map(tuple_element_type),
    ) {
        (Some(CoreType::AtomLiteral(a)), Some(CoreType::AtomLiteral(b))) => a == b,
        (Some(CoreType::AtomLiteral(tag)), Some(other))
        | (Some(other), Some(CoreType::AtomLiteral(tag))) => {
            tag == "none" && option_control_variant_tree(other)
        }
        _ => true,
    }
}

/// A product is built at the join, so numeric fields can use the same
/// tagged storage as standalone mixed numeric exits. This does not change
/// the layout of an existing collection containing concrete scalars.
fn join_field(left: CoreType, right: CoreType) -> Option<CoreType> {
    if crate::compiler::native_ir::dynamic_return::mixed_number_result([&left, &right]) {
        return Some(CoreType::Number);
    }
    merge_control_types(left, right)
}

pub(super) fn merge_control_tuple_elements(
    expected: CoreTupleTypeElem,
    found: CoreTupleTypeElem,
) -> Option<CoreTupleTypeElem> {
    match (expected, found) {
        (CoreTupleTypeElem::Type(expected), CoreTupleTypeElem::Type(found)) => {
            join_field(expected, found).map(CoreTupleTypeElem::Type)
        }
        (
            CoreTupleTypeElem::Field {
                name: expected_name,
                ty: expected,
            },
            CoreTupleTypeElem::Field {
                name: found_name,
                ty: found,
            },
        ) if expected_name == found_name => {
            join_field(expected, found).map(|ty| CoreTupleTypeElem::Field {
                name: expected_name,
                ty,
            })
        }
        (CoreTupleTypeElem::Field { name, ty: expected }, CoreTupleTypeElem::Type(found))
        | (CoreTupleTypeElem::Type(found), CoreTupleTypeElem::Field { name, ty: expected }) => {
            join_field(expected, found).map(|ty| CoreTupleTypeElem::Field { name, ty })
        }
        _ => None,
    }
}

/// Restore a deferred nullary branch. A nested guard may yield None on
/// failure and a different tagged union (such as Result) on success.
pub(super) fn complete_control_result(result: CoreType, inherited_none: bool) -> Option<CoreType> {
    if !inherited_none || option_like_type(&result) {
        return Some(result);
    }
    merge_control_types(CoreType::AtomLiteral("none".to_string()), result)
}

pub(super) fn is_nullary_none(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::Atom(name) | CoreExpr::Var(name) => name.eq_ignore_ascii_case("none"),
        CoreExpr::ConstructorCall {
            constructor, args, ..
        } => args.is_empty() && constructor.rsplit('.').next() == Some("None"),
        CoreExpr::Cast { expr, .. } => is_nullary_none(expr),
        CoreExpr::Let { body, .. } => is_nullary_none(body),
        CoreExpr::If { clauses } => {
            !clauses.is_empty() && clauses.iter().all(|clause| is_nullary_none(&clause.body))
        }
        CoreExpr::Case { clauses, .. } => {
            !clauses.is_empty() && clauses.iter().all(|clause| is_nullary_none(&clause.body))
        }
        _ => false,
    }
}

fn option_like_type(ty: &CoreType) -> bool {
    match ty {
        CoreType::Apply { constructor, args } => {
            standard_abi::option(constructor) && args.len() == 1
        }
        CoreType::Union(variants) => variants
            .iter()
            .any(|variant| matches!(variant, CoreType::AtomLiteral(name) if name == "none")),
        _ => false,
    }
}

pub(super) fn option_control_variant_tree(ty: &CoreType) -> bool {
    match ty {
        CoreType::AtomLiteral(name) => name == "none",
        CoreType::Tuple(fields) => fields.len() == 2 && tagged_some_tuple(ty),
        CoreType::Union(variants) => {
            !variants.is_empty() && variants.iter().all(option_control_variant_tree)
        }
        _ => false,
    }
}

/// Reports whether a structural tuple is the payload-carrying `Some` variant.
pub(super) fn tagged_some_tuple(ty: &CoreType) -> bool {
    let CoreType::Tuple(elements) = ty else {
        return false;
    };
    matches!(
        elements.first().map(tuple_element_type),
        Some(CoreType::AtomLiteral(tag)) if tag == "some"
    )
}

/// A parameter can retain a recursive name while a pattern-bound value
/// exposes another layer of the same declaration. Compare the actual fields
/// with the same nested nominal identities used by the managed ABI.
pub(super) fn same_struct_layout(left: &CoreType, right: &CoreType) -> bool {
    use crate::compiler::native_ir::expression::normalize_recursive_managed_type;
    let (
        CoreType::Struct {
            name: owner,
            fields: left,
        },
        CoreType::Struct {
            name: other,
            fields: right,
        },
    ) = (left, right)
    else {
        return false;
    };
    owner == other
        && left.len() == right.len()
        && left.iter().zip(right.iter()).all(|(a, b)| {
            a.name == b.name
                && a.is_private == b.is_private
                && normalize_recursive_managed_type(&a.ty)
                    == normalize_recursive_managed_type(&b.ty)
        })
}

/// A producer can prove that a Term or Dynamic payload is scalar. Once
/// stored, the slot has the same layout as that domain's shared field.
/// Keep top-level scalar proofs and different source domains distinct.
fn same_slot(left: &CoreType, right: &CoreType) -> bool {
    control_types_equivalent(left, right)
        || (matches!((left, right), (CoreType::Named(_), CoreType::Named(_)))
            && crate::compiler::native_ir::dynamic_return::shared_open_join(left, right).is_some())
}

pub(in crate::compiler::native_ir) fn control_types_equivalent(
    left: &CoreType,
    right: &CoreType,
) -> bool {
    match (left, right) {
        (CoreType::Tuple(left), CoreType::Tuple(right)) => {
            left.len() == right.len()
                && left.iter().zip(right).all(|(left, right)| {
                    same_slot(tuple_element_type(left), tuple_element_type(right))
                })
        }
        (CoreType::Union(left), CoreType::Union(right)) => {
            left.len() == right.len()
                && left.iter().all(|left| {
                    right
                        .iter()
                        .any(|right| control_types_equivalent(left, right))
                })
        }
        (CoreType::List(left), CoreType::List(right)) => same_slot(left, right),
        (CoreType::Named(left), CoreType::Struct { name: right, .. })
        | (CoreType::Struct { name: left, .. }, CoreType::Named(right)) => left == right,
        _ => left == right,
    }
}

/// Equal physical slots need not carry the same proof. A shared field can
/// receive a proven scalar, but a scalar result cannot promise that every
/// value read from a shared field is scalar. Keep this direction at every
/// nesting level when choosing the result of a branch.
fn slot_covers(cover: &CoreType, inferred: &CoreType) -> bool {
    use crate::compiler::native_ir::dynamic_return::{is_open_field, shared_scalar_storage};
    control_type_covers(cover, inferred)
        || (is_open_field(cover) && shared_scalar_storage(inferred).as_ref() == Some(cover))
}

/// Checks directional coverage, including `Option[T]` covering `Some[T]`.
pub(in crate::compiler::native_ir) fn control_type_covers(
    cover: &CoreType,
    inferred: &CoreType,
) -> bool {
    match (cover, inferred) {
        (CoreType::Named(left), CoreType::Struct { name: right, .. })
        | (CoreType::Struct { name: left, .. }, CoreType::Named(right)) => left == right,
        (CoreType::Union(variants), CoreType::Union(inferred_variants)) => {
            inferred_variants.iter().all(|inferred| {
                variants
                    .iter()
                    .any(|cover| control_type_covers(cover, inferred))
            })
        }
        (CoreType::Union(variants), inferred) => variants
            .iter()
            .any(|cover| control_type_covers(cover, inferred)),
        (CoreType::Tuple(cover), CoreType::Tuple(inferred)) => {
            cover.len() == inferred.len()
                && cover.iter().zip(inferred).all(|(cover, inferred)| {
                    slot_covers(tuple_element_type(cover), tuple_element_type(inferred))
                })
        }
        // A checked empty list contributes no element constraints. Keep
        // coverage directional so it cannot erase a populated arm's type.
        (CoreType::List(cover), CoreType::List(inferred)) => {
            **inferred == CoreType::Never || slot_covers(cover, inferred)
        }
        (
            CoreType::Apply {
                constructor: cover_constructor,
                args: cover_args,
            },
            CoreType::Apply {
                constructor: inferred_constructor,
                args: inferred_args,
            },
        ) => {
            cover_constructor == inferred_constructor
                && cover_args.len() == inferred_args.len()
                && cover_args
                    .iter()
                    .zip(inferred_args)
                    .all(|(cover, inferred)| control_type_covers(cover, inferred))
        }
        (cover, inferred) => {
            let Some(element) = super::option_element_type(Some(cover)) else {
                return cover == inferred;
            };
            match inferred {
                CoreType::AtomLiteral(atom) => atom == "none",
                CoreType::Tuple(elements) => {
                    matches!(elements.as_slice(), [tag, value]
                        if matches!(tuple_element_type(tag), CoreType::AtomLiteral(atom) if atom == "some")
                            && control_type_covers(element, tuple_element_type(value)))
                }
                CoreType::Union(variants) => variants
                    .iter()
                    .all(|variant| control_type_covers(cover, variant)),
                _ => false,
            }
        }
    }
}
