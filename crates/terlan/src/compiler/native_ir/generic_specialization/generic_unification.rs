//! Structural unification and substitution for generic specialization.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreMapTypeField, CoreStructTypeField, CoreTupleTypeElem, CoreType};

pub(in crate::compiler::native_ir) fn unify(
    template: &CoreType,
    concrete: &CoreType,
    generic_params: &[String],
    substitution: &mut HashMap<String, CoreType>,
) -> Result<(), String> {
    if let CoreType::Named(name) = template {
        if generic_params.iter().any(|parameter| parameter == name) {
            if concrete == template {
                return Ok(());
            }
            return match substitution.get(name) {
                Some(CoreType::Never) => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
                Some(_) if concrete == &CoreType::Never => Ok(()),
                Some(previous) => {
                    if let Some(merged) = merge_repeated_generic_witnesses(previous, concrete) {
                        substitution.insert(name.clone(), merged);
                        Ok(())
                    } else if equivalent_concrete_types(previous, concrete) {
                        Ok(())
                    } else {
                        Err(format!(
                            "error[native_ir.generic_unification]: `{name}` has incompatible concrete types `{}` and `{}`",
                            previous.contract_text(),
                            concrete.contract_text()
                        ))
                    }
                }
                None if concrete == &CoreType::Never => Ok(()),
                None => {
                    substitution.insert(name.clone(), concrete.clone());
                    Ok(())
                }
            };
        }
    }
    match (template, concrete) {
        (_, CoreType::Never) => Ok(()),
        (
            CoreType::Apply {
                constructor: a,
                args: x,
            },
            CoreType::Apply {
                constructor: b,
                args: y,
            },
        ) if a.rsplit('.').next() == b.rsplit('.').next() && x.len() == y.len() => {
            for (left, right) in x.iter().zip(y) {
                unify(left, right, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::List(left), CoreType::List(right)) => {
            unify(left, right, generic_params, substitution)
        }
        (CoreType::Apply { constructor, args }, CoreType::List(element))
            if constructor.rsplit('.').next() == Some("List") && args.len() == 1 =>
        {
            unify(&args[0], element, generic_params, substitution)
        }
        (CoreType::List(element), CoreType::Apply { constructor, args })
            if constructor.rsplit('.').next() == Some("List") && args.len() == 1 =>
        {
            unify(element, &args[0], generic_params, substitution)
        }
        (
            CoreType::Arrow {
                params: left_params,
                return_type: left_return,
            },
            CoreType::Arrow {
                params: right_params,
                return_type: right_return,
            },
        ) if left_params.len() == right_params.len() => {
            for (left, right) in left_params.iter().zip(right_params) {
                unify(left, right, generic_params, substitution)?;
            }
            unify(left_return, right_return, generic_params, substitution)
        }
        (CoreType::Tuple(left), CoreType::Tuple(right)) if left.len() == right.len() => {
            for (left, right) in left.iter().zip(right) {
                let left = match left {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                let right = match right {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                unify(left, right, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::Union(left), CoreType::Union(right)) if left.len() == right.len() => {
            for (left, right) in left.iter().zip(right) {
                unify(left, right, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::Union(variants), concrete) => {
            let mut best = None;
            for (index, variant) in variants.iter().enumerate() {
                let mut trial = substitution.clone();
                if unify(variant, concrete, generic_params, &mut trial).is_ok() {
                    let added = trial.len().saturating_sub(substitution.len());
                    if best.as_ref().is_none_or(|(best_added, best_index, _)| {
                        (added, index) < (*best_added, *best_index)
                    }) {
                        best = Some((added, index, trial));
                    }
                }
            }
            let Some((_, _, selected)) = best else {
                return Err(format!(
                    "error[native_ir.generic_unification]: `{}` does not contain `{}`",
                    template.contract_text(),
                    concrete.contract_text()
                ));
            };
            *substitution = selected;
            Ok(())
        }
        (CoreType::Map(left), CoreType::Map(right)) if left.len() == right.len() => {
            for (left, right) in left.iter().zip(right) {
                if left.key != right.key || left.operator != right.operator {
                    return Err(format!(
                        "error[native_ir.generic_unification]: map field `{}` does not match `{}`",
                        left.key, right.key
                    ));
                }
                unify(&left.value, &right.value, generic_params, substitution)?;
            }
            Ok(())
        }
        (
            CoreType::Struct {
                name: left_name,
                fields: left,
            },
            CoreType::Struct {
                name: right_name,
                fields: right,
            },
        ) if left_name == right_name && left.len() == right.len() => {
            for (left, right) in left.iter().zip(right) {
                if left.name != right.name || left.is_private != right.is_private {
                    return Err(format!(
                        "error[native_ir.generic_unification]: struct field `{}` does not match `{}`",
                        left.name, right.name
                    ));
                }
                unify(&left.ty, &right.ty, generic_params, substitution)?;
            }
            Ok(())
        }
        (CoreType::Struct { name, .. }, CoreType::Named(concrete))
        | (CoreType::Named(concrete), CoreType::Struct { name, .. })
            if canonical_nominal_name(name) == canonical_nominal_name(concrete) =>
        {
            Ok(())
        }
        _ if template == concrete => Ok(()),
        _ => Err(format!(
            "error[native_ir.generic_unification]: `{}` does not match `{}`",
            template.contract_text(),
            concrete.contract_text()
        )),
    }
}

/// Normalizes a default nominal whose internal Core spelling repeats the
/// module leaf (`pkg.State.State`) while its public type path is `pkg.State`.
fn canonical_nominal_name(name: &str) -> &str {
    let Some((owner, leaf)) = name.rsplit_once('.') else {
        return name;
    };
    if owner.rsplit('.').next() == Some(leaf) {
        owner
    } else {
        name
    }
}

/// Reuses ordinary unification equivalence for repeated generic witnesses.
/// In particular, a recursive type's nominal anchor and its one-layer struct
/// view are the same concrete type even though their CoreIR trees differ.
fn equivalent_concrete_types(left: &CoreType, right: &CoreType) -> bool {
    if left == right {
        return true;
    }
    let mut left_to_right = HashMap::new();
    let mut right_to_left = HashMap::new();
    unify(left, right, &[], &mut left_to_right).is_ok()
        && unify(right, left, &[], &mut right_to_left).is_ok()
}

/// Merges source-compatible refinements observed for one generic parameter.
///
/// Empty collection elements, singleton atoms, and the source-level String
/// spelling can be more specific than a later witness without changing the
/// declared generic type. Native specialization must retain the common checked
/// type instead of treating those refinements as unrelated concrete types.
fn merge_repeated_generic_witnesses(left: &CoreType, right: &CoreType) -> Option<CoreType> {
    if left == right {
        return Some(left.clone());
    }
    match (left, right) {
        (CoreType::Never, concrete) | (concrete, CoreType::Never) => Some(concrete.clone()),
        (CoreType::Atom, CoreType::AtomLiteral(_))
        | (CoreType::AtomLiteral(_), CoreType::Atom)
        | (CoreType::AtomLiteral(_), CoreType::AtomLiteral(_)) => Some(CoreType::Atom),
        (CoreType::String, CoreType::Binary) | (CoreType::Binary, CoreType::String) => {
            Some(CoreType::Binary)
        }
        (CoreType::Union(variants), concrete)
            if variants
                .iter()
                .any(|variant| equivalent_concrete_types(variant, concrete)) =>
        {
            Some(left.clone())
        }
        (concrete, CoreType::Union(variants))
            if variants
                .iter()
                .any(|variant| equivalent_concrete_types(variant, concrete)) =>
        {
            Some(right.clone())
        }
        (CoreType::List(left), CoreType::List(right)) => {
            merge_repeated_generic_witnesses(left, right)
                .map(|element| CoreType::List(Box::new(element)))
        }
        (CoreType::Tuple(left), CoreType::Tuple(right)) if left.len() == right.len() => left
            .iter()
            .zip(right)
            .map(|(left, right)| {
                let (left_name, left_type) = match left {
                    CoreTupleTypeElem::Type(ty) => (None, ty),
                    CoreTupleTypeElem::Field { name, ty } => (Some(name), ty),
                };
                let (right_name, right_type) = match right {
                    CoreTupleTypeElem::Type(ty) => (None, ty),
                    CoreTupleTypeElem::Field { name, ty } => (Some(name), ty),
                };
                let name = match (left_name, right_name) {
                    (Some(left), Some(right)) if left != right => return None,
                    (Some(name), _) | (_, Some(name)) => Some(name.clone()),
                    (None, None) => None,
                };
                let ty = merge_repeated_generic_witnesses(left_type, right_type)?;
                Some(match name {
                    Some(name) => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty,
                    },
                    None => CoreTupleTypeElem::Type(ty),
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Tuple),
        (
            CoreType::Apply {
                constructor: left_constructor,
                args: left_args,
            },
            CoreType::Apply {
                constructor: right_constructor,
                args: right_args,
            },
        ) if left_constructor.rsplit('.').next() == right_constructor.rsplit('.').next()
            && left_args.len() == right_args.len() =>
        {
            left_args
                .iter()
                .zip(right_args)
                .map(|(left, right)| merge_repeated_generic_witnesses(left, right))
                .collect::<Option<Vec<_>>>()
                .map(|args| CoreType::Apply {
                    constructor: left_constructor.clone(),
                    args,
                })
        }
        _ => None,
    }
}

#[cfg(test)]
mod repeated_generic_witness_tests {
    use super::*;

    #[test]
    fn empty_lists_refine_to_the_inhabited_element_type() {
        let merged = merge_repeated_generic_witnesses(
            &CoreType::List(Box::new(CoreType::Never)),
            &CoreType::List(Box::new(CoreType::String)),
        );
        assert_eq!(merged, Some(CoreType::List(Box::new(CoreType::String))));
    }

    #[test]
    fn never_does_not_bind_a_generic_before_an_inhabited_witness() {
        let mut substitution = HashMap::new();
        unify(
            &CoreType::Named("T".into()),
            &CoreType::Never,
            &["T".into()],
            &mut substitution,
        )
        .expect("Never is not a concrete witness");
        assert!(substitution.is_empty());
        unify(
            &CoreType::Named("T".into()),
            &CoreType::String,
            &["T".into()],
            &mut substitution,
        )
        .expect("inhabited witness binds the generic");
        assert_eq!(substitution.get("T"), Some(&CoreType::String));
    }

    #[test]
    fn atom_singletons_widen_to_the_atom_type() {
        let merged = merge_repeated_generic_witnesses(
            &CoreType::AtomLiteral("invalid".into()),
            &CoreType::Atom,
        );
        assert_eq!(merged, Some(CoreType::Atom));
    }

    #[test]
    fn positional_tuple_witnesses_refine_to_named_union_fields() {
        let declared = CoreType::Tuple(vec![
            CoreTupleTypeElem::Field {
                name: "kind".into(),
                ty: CoreType::Union(vec![
                    CoreType::AtomLiteral("await".into()),
                    CoreType::AtomLiteral("cancel".into()),
                ]),
            },
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: CoreType::Int,
            },
        ]);
        let constructed = CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("await".into())),
            CoreTupleTypeElem::Type(CoreType::Int),
        ]);

        assert_eq!(
            merge_repeated_generic_witnesses(&declared, &constructed),
            Some(declared)
        );
    }

    #[test]
    fn nested_string_and_binary_witnesses_share_the_binary_contract() {
        let left = CoreType::List(Box::new(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::Int),
            CoreTupleTypeElem::Type(CoreType::Binary),
        ])));
        let right = CoreType::List(Box::new(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::Int),
            CoreTupleTypeElem::Type(CoreType::String),
        ])));
        assert_eq!(merge_repeated_generic_witnesses(&left, &right), Some(left));
    }
}

pub(in crate::compiler::native_ir) fn substitute(
    ty: &CoreType,
    generic_params: &[String],
    values: &HashMap<String, CoreType>,
) -> CoreType {
    match ty {
        CoreType::Named(name) if generic_params.iter().any(|parameter| parameter == name) => {
            values.get(name).cloned().unwrap_or_else(|| ty.clone())
        }
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: constructor.clone(),
            args: args
                .iter()
                .map(|ty| substitute(ty, generic_params, values))
                .collect(),
        },
        CoreType::List(element) => {
            CoreType::List(Box::new(substitute(element, generic_params, values)))
        }
        CoreType::Tuple(elements) => CoreType::Tuple(
            elements
                .iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => {
                        CoreTupleTypeElem::Type(substitute(ty, generic_params, values))
                    }
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty: substitute(ty, generic_params, values),
                    },
                })
                .collect(),
        ),
        CoreType::Struct { name, fields } => CoreType::Struct {
            name: name.clone(),
            fields: fields
                .iter()
                .map(|field| CoreStructTypeField {
                    name: field.name.clone(),
                    ty: substitute(&field.ty, generic_params, values),
                    is_private: field.is_private,
                })
                .collect(),
        },
        CoreType::Map(fields) => CoreType::Map(
            fields
                .iter()
                .map(|field| CoreMapTypeField {
                    key: field.key.clone(),
                    operator: field.operator.clone(),
                    value: substitute(&field.value, generic_params, values),
                })
                .collect(),
        ),
        CoreType::Arrow {
            params,
            return_type,
        } => CoreType::Arrow {
            params: params
                .iter()
                .map(|ty| substitute(ty, generic_params, values))
                .collect(),
            return_type: Box::new(substitute(return_type, generic_params, values)),
        },
        CoreType::Union(items) => CoreType::Union(
            items
                .iter()
                .map(|ty| substitute(ty, generic_params, values))
                .collect(),
        ),
        _ => ty.clone(),
    }
}

#[cfg(test)]
#[path = "generic_unification_inline_test.rs"]
mod tests;
