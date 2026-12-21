//! Concrete structural-union layouts retained after transparent alias expansion.

use std::collections::HashSet;
use std::sync::Arc;

use crate::runtime::native_image::managed::{encode_aggregate_layout, ManagedAggregateDescriptor};
use crate::terlan_typeck::{CoreTupleTypeElem, CoreType};

use super::{
    canonical_structural_field_name, managed_field_type, native_type,
    structural_constructor_fields, NativeConstructorLayout, NativeConstructorLayouts,
};
use crate::compiler::native_ir::expression::managed_semantic_contract;

/// Installs canonical layouts for concrete Option, Result, and tagged-union types.
///
/// Transparent aliases intentionally erase constructor syntax into tuples. The
/// native pipeline must nevertheless retain the concrete union type so tuple
/// literals, equality, and patterns all materialize the same managed semantic.
pub(in crate::compiler::native_ir) fn install_structural_type_layouts<'a>(
    types: impl IntoIterator<Item = &'a CoreType>,
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    // Layout registration only adds entries. Within this batch each complete
    // checked type (including its nested fields) needs one traversal. A fresh
    // registry must still see every type even if a previous pass saw it.
    let mut visited = HashSet::new();
    for ty in types {
        install_type(ty, layouts, &mut visited)?;
    }
    Ok(())
}

/// Installs nominal layouts for zero-parameter aliases with structural variants.
///
/// Recursive aliases retain their nominal name in nested fields even when the
/// outer use has been expanded to a union. Registering the alias identity keeps
/// those nested values on the same checked constructor ABI.
pub(in crate::compiler::native_ir) fn install_named_structural_type_layouts<'a>(
    types: impl IntoIterator<Item = (String, &'a CoreType)>,
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    for (identity, body) in types {
        if layouts.recursive_unions.contains_key(&identity) {
            install_type(body, layouts, &mut HashSet::new())?;
            continue;
        }
        if crate::compiler::native_ir::union_values::is_boxed(body) {
            continue;
        }
        let Some(variants) = structural_variants(body) else {
            continue;
        };
        let alias = CoreType::Named(identity);
        install_variant_layouts(&alias, body, variants, layouts)?;
    }
    Ok(())
}

fn install_variant_layouts(
    identity: &CoreType,
    variants_type: &CoreType,
    variants: Vec<String>,
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    if variants.iter().enumerate().any(|(index, name)| {
        let is_atom = matches!(variants_type, CoreType::Union(members)
            if matches!(members.get(index), Some(CoreType::AtomLiteral(_))));
        !names.insert((name, is_atom))
    }) {
        return Err(
            "error[native_ir.structural_registry_variant]: ambiguous public union variant identity"
                .into(),
        );
    }
    let canonical = managed_semantic_contract(identity);
    let result = native_type(Some(identity), &identity.contract_text()).ok_or_else(|| {
        format!(
            "error[native_ir.structural_registry_type]: `{}` has no native representation",
            identity.contract_text()
        )
    })?;
    for (index, variant) in variants.into_iter().enumerate() {
        let variant = match variants_type {
            CoreType::Union(members) => structural_union_variant_name(members, index)
                .expect("structural variants were validated"),
            _ => variant,
        };
        // A bare atom and a tuple headed by that atom are different union
        // members. Select the checked member by position, never by tag alone.
        let member = match variants_type {
            CoreType::Union(members) => members.get(index).and_then(|member| {
                Some((
                    u32::try_from(index).ok()?,
                    u32::try_from(members.len()).ok()?,
                    variant_fields(member)?,
                ))
            }),
            _ => structural_constructor_fields(&variant, variants_type),
        };
        let Some((discriminant, variant_count, mut fields)) = member else {
            continue;
        };
        let discriminant = super::structural_discriminant(identity, discriminant);
        if layouts.has_variant(result, discriminant) {
            continue;
        }
        for (_, field) in &mut fields {
            if let CoreType::Named(name) = field {
                if let Some(body) = layouts.recursive_unions.get(name) {
                    *field = body.clone();
                }
            }
        }
        let parameters = fields
            .iter()
            .map(|(_, field)| native_type(Some(field), &field.contract_text()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                format!(
                    "error[native_ir.structural_registry_field]: `{}` has an unsupported field",
                    identity.contract_text()
                )
            })?;
        let descriptor = Arc::new(
            ManagedAggregateDescriptor::constructor(
                &canonical,
                &variant,
                discriminant,
                variant_count,
                fields
                    .iter()
                    .enumerate()
                    .zip(&parameters)
                    .map(|((index, (name, _)), ty)| {
                        managed_field_type(*ty).map(|ty| {
                            (
                                canonical_structural_field_name(
                                    &canonical,
                                    &variant,
                                    index,
                                    name.as_deref(),
                                ),
                                ty,
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .map_err(|error| format!("error[native_ir.structural_registry]: {error}"))?,
        );
        let encoded_layout = Arc::<[u8]>::from(
            encode_aggregate_layout(&descriptor)
                .map_err(|error| format!("error[native_ir.structural_registry_abi]: {error}"))?,
        );
        let key = (
            format!("$structural.{canonical}.{index}.{variant}"),
            fields.len(),
        );
        layouts.insert_if_absent(key, || {
            Arc::new(NativeConstructorLayout {
                parameters,
                parameter_core_types: fields
                    .iter()
                    .map(|(_, field)| Some(field.clone()))
                    .collect(),
                result,
                result_core_type: Some(identity.clone()),
                descriptor,
                encoded_layout,
            })
        });
    }
    Ok(())
}

fn variant_fields(variant: &CoreType) -> Option<super::StructuralFields> {
    match variant {
        CoreType::AtomLiteral(_) => Some(Vec::new()),
        CoreType::Tuple(elements) => Some(
            elements
                .iter()
                .skip(1)
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => (None, ty.clone()),
                    CoreTupleTypeElem::Field { name, ty } => (Some(name.clone()), ty.clone()),
                })
                .collect(),
        ),
        CoreType::Struct { fields, .. } => Some(
            fields
                .iter()
                .map(|field| (Some(field.name.clone()), field.ty.clone()))
                .collect(),
        ),
        _ => None,
    }
}

impl NativeConstructorLayouts {
    /// Control flow can infer closed unions that occur in no declaration.
    /// Use the same ABI as a declared type, without adding lexical layouts
    /// to the shared registry or traversing their entire payload graph.
    pub(in crate::compiler::native_ir) fn local_union_layouts(
        &self,
        ty: &CoreType,
    ) -> Result<Self, String> {
        let mut local = Self::new();
        local.recursive_unions = self.recursive_unions.clone();
        install_root_layouts(ty, &mut local)?;
        Ok(local)
    }
}

fn install_root_layouts(
    ty: &CoreType,
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    if crate::compiler::native_ir::union_values::is_boxed(ty) {
        let result = native_type(Some(ty), &ty.contract_text())
            .ok_or("closed union has no native identity")?;
        let canonical = managed_semantic_contract(ty);
        for (index, (kind, descriptor)) in crate::compiler::native_ir::union_values::layouts(ty)?
            .into_iter()
            .enumerate()
        {
            let encoded_layout = encode_aggregate_layout(&descriptor)
                .map_err(|error| error.to_string())?
                .into();
            layouts.insert_if_absent((format!("$boxed_union.{canonical}.{index}"), 1), || {
                Arc::new(NativeConstructorLayout {
                    parameters: vec![kind],
                    parameter_core_types: vec![None],
                    result,
                    result_core_type: Some(ty.clone()),
                    descriptor,
                    encoded_layout,
                })
            });
        }
    }
    if let Some(variants) =
        structural_variants(ty).filter(|_| !crate::compiler::native_ir::union_values::is_boxed(ty))
    {
        install_variant_layouts(ty, ty, variants, layouts)?;
    }
    Ok(())
}

pub(super) fn install_type<'a>(
    ty: &'a CoreType,
    layouts: &mut NativeConstructorLayouts,
    visited: &mut HashSet<&'a CoreType>,
) -> Result<(), String> {
    if !visited.insert(ty) {
        return Ok(());
    }
    install_root_layouts(ty, layouts)?;
    match ty {
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            for argument in args {
                install_type(argument, layouts, visited)?;
            }
        }
        CoreType::Tuple(elements) => {
            for element in elements {
                install_type(tuple_element_type(element), layouts, visited)?;
            }
        }
        CoreType::List(element) => install_type(element, layouts, visited)?,
        CoreType::Struct { fields, .. } => {
            for field in fields.iter() {
                install_type(&field.ty, layouts, visited)?;
            }
        }
        CoreType::Map(fields) => {
            super::records::install_anonymous_record_layout(fields, layouts)?;
            for field in fields {
                install_type(&field.value, layouts, visited)?;
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for parameter in params {
                install_type(parameter, layouts, visited)?;
            }
            install_type(return_type, layouts, visited)?;
        }
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::Float
        | CoreType::Number
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Term
        | CoreType::Deferred
        | CoreType::Dynamic
        | CoreType::Never
        | CoreType::AtomLiteral(_)
        | CoreType::Named(_) => {}
    }
    Ok(())
}

fn structural_variants(ty: &CoreType) -> Option<Vec<String>> {
    match ty {
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("Option") && args.len() == 1 =>
        {
            Some(vec!["None".to_string(), "Some".to_string()])
        }
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("Result") && args.len() == 2 =>
        {
            Some(vec!["Ok".to_string(), "Err".to_string()])
        }
        CoreType::Union(variants) => variants.iter().map(structural_variant_name).collect(),
        _ => None,
    }
}

/// Gives each structural union member a distinct ABI name without changing its tag.
/// Bare atoms retain their name for atom materialization and matching.
pub(in crate::compiler::native_ir) fn structural_union_variant_name(
    variants: &[CoreType],
    index: usize,
) -> Option<String> {
    let variant = variants.get(index)?;
    let name = structural_variant_name(variant)?;
    if matches!(variant, CoreType::Tuple(_))
        && variants.iter().any(|other| {
            matches!(other, CoreType::AtomLiteral(_))
                && structural_variant_name(other).as_ref() == Some(&name)
        })
    {
        Some(format!("$tuple.{name}"))
    } else {
        Some(name)
    }
}

fn structural_variant_name(ty: &CoreType) -> Option<String> {
    let atom = match ty {
        CoreType::Struct { name, .. } => return name.rsplit('.').next().map(str::to_owned),
        CoreType::AtomLiteral(atom) => atom,
        CoreType::Tuple(elements) => match elements.first()? {
            CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom))
            | CoreTupleTypeElem::Field {
                ty: CoreType::AtomLiteral(atom),
                ..
            } => atom,
            _ => return None,
        },
        _ => return None,
    };
    Some(match atom.as_str() {
        "none" => "None".to_string(),
        "error" => "Err".to_string(),
        value => {
            let mut chars = value.chars();
            chars.next()?.to_uppercase().chain(chars).collect()
        }
    })
}

fn tuple_element_type(element: &CoreTupleTypeElem) -> &CoreType {
    match element {
        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terlan_typeck::CoreMapTypeField;

    #[test]
    fn application_layouts_share_qualified_entries_and_isolate_local_records() {
        use crate::compiler::native_ir::source_constructor_test::checked_source_cores;
        use crate::terlan_typeck::CoreExpr;
        let mut cores = checked_source_cores(&[
            "module layouts.Left. pub check(): Int -> 1.",
            "module layouts.Right. pub check(): Int -> 2.",
            "module layouts.Local. pub check(): Int -> 3.",
        ]);
        let record = CoreType::Map(vec![CoreMapTypeField {
            key: "count".into(),
            operator: ":".into(),
            readonly: false,
            value: CoreType::Int,
        }]);
        let key = (
            format!("$anonymous_record.{}", managed_semantic_contract(&record)),
            1,
        );
        cores[2].functions[0].clauses[0].body.core_expr = Some(CoreExpr::Cast {
            expr: Box::new(CoreExpr::Var("input".into())),
            target_type: record,
        });
        let layouts = super::super::native_application_constructor_layouts(&mut cores).unwrap();
        assert!(Arc::ptr_eq(
            &layouts["layouts.Left"],
            &layouts["layouts.Right"]
        ));
        assert!(!layouts["layouts.Left"].contains_key(&key));
        assert!(layouts["layouts.Local"].contains_key(&key));
    }

    #[test]
    fn duplicate_nested_type_is_visited_once_per_registry() {
        let field = |ty| {
            CoreType::Map(vec![CoreMapTypeField {
                key: "value".into(),
                operator: ":".into(),
                readonly: false,
                value: ty,
            }])
        };
        let original = field(CoreType::Int);
        let repeated = original.clone();
        let distinct = field(CoreType::Bool);
        let mut visited = HashSet::new();
        let mut layouts = NativeConstructorLayouts::new();
        for ty in [&original, &repeated, &distinct] {
            install_type(ty, &mut layouts, &mut visited).unwrap();
        }
        assert_eq!(visited.len(), 4);
        assert_eq!(layouts.len(), 2);
        let mut fresh = NativeConstructorLayouts::new();
        install_structural_type_layouts([&distinct, &original], &mut fresh).unwrap();
        assert_eq!(layouts, fresh);
    }
}
