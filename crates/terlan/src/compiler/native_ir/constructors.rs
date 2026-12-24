//! Canonical managed-constructor metadata for direct AOT lowering.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_aggregate_field_operation, encode_aggregate_layout,
    encode_aggregate_scalar_field_operation, ManagedAggregateDescriptor, SemanticTypeId,
};
use crate::terlan_typeck::{
    core_type_from_text, CoreConstructorDecl, CoreExpr, CoreModule, CoreRecordExprField,
    CoreTupleTypeElem, CoreType,
};

use super::{call_composition::rebase_callee_locals, native_type, NativeExpr, NativeType};

mod field_types;
pub(super) use field_types::managed_field_type;
use field_types::native_field_type;
mod metadata;
pub(super) use metadata::{
    canonical_structural_field_name, result_core_type_for_native, structural_discriminant,
};

mod structural_registry;
pub(super) use structural_registry::{
    install_named_structural_type_layouts, install_structural_type_layouts,
    structural_union_variant_name,
};
mod records;
pub(super) use records::{install_struct_layouts, lower_structural_record_construct};
mod source_variants;
pub(super) use source_variants::{
    direct_source_field_names, direct_source_variant_name, direct_source_variant_position,
    has_direct_source_layout,
};
mod zero_field_variants;
pub(super) use zero_field_variants::{
    lower_zero_field_managed_variant, zero_field_managed_variant_layout,
};

/// One fixed constructor admitted to managed NativeIR.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct NativeConstructorLayout {
    /// Native parameter kinds in source order.
    pub(super) parameters: Vec<NativeType>,
    /// Checked source types retained for representation-aware field lowering.
    pub(super) parameter_core_types: Vec<Option<CoreType>>,
    /// Exact managed result kind shared by every variant in the union.
    pub(super) result: NativeType,
    /// Checked semantic result retained without reparsing runtime descriptors.
    pub(super) result_core_type: Option<CoreType>,
    /// Canonical runtime descriptor for this active variant.
    pub(super) descriptor: Arc<ManagedAggregateDescriptor>,
    /// Bounded immutable descriptor bytes passed through the allocation ABI.
    pub(super) encoded_layout: Arc<[u8]>,
}

mod layouts;
pub(super) use layouts::{LayoutMap, NativeConstructorLayouts};

/// All consumers start with the same qualified layouts. Only a consumer
/// admitting local records or short constructor names needs a private map.
pub(super) type ApplicationLayouts = HashMap<String, Arc<NativeConstructorLayouts>>;

/// Builds deterministic fixed-constructor layouts visible from one module.
pub(super) fn native_constructor_layouts(
    modules: &[(&str, &[CoreConstructorDecl])],
    consumer_module: &str,
) -> Result<NativeConstructorLayouts, String> {
    let mut variants = Vec::new();
    let mut blocked_groups = HashSet::new();
    for (module, declarations) in modules {
        for declaration in *declarations {
            let Some(return_core) = declaration.core_return_type.as_ref() else {
                continue;
            };
            let Some(result) = native_type(Some(return_core), &declaration.return_type) else {
                continue;
            };
            if !result.is_managed_reference() {
                continue;
            }
            // Transparent records are nominal managed values even though
            // their field shape is visible. Their ordinary record literal
            // layout and imported function signatures use the qualified
            // record name, so an explicit `pub constructor` must use that
            // same semantic identity instead of hashing `Struct(name;...)`.
            let is_record = matches!(return_core, CoreType::Struct { .. });
            let canonical = super::expression::managed_semantic_contract(return_core);
            let group = ((*module).to_owned(), canonical.clone());
            if declaration.implementation.is_some() && !has_direct_source_layout(declaration) {
                blocked_groups.insert(group);
                continue;
            }
            let source_position = declaration
                .implementation
                .as_ref()
                .and_then(|_| direct_source_variant_position(declaration, return_core));
            if declaration.implementation.is_some() && source_position.is_none() {
                blocked_groups.insert(group);
                continue;
            }
            let parameters = declaration
                .params
                .iter()
                .map(|parameter| native_type(parameter.core_ty.as_ref(), &parameter.ty))
                .collect::<Option<Vec<_>>>();
            let Some(parameters) = parameters.filter(|parameters| {
                declaration.vararg.is_none() && parameters.len() == declaration.min_arity
            }) else {
                blocked_groups.insert(group);
                continue;
            };
            variants.push((
                (*module).to_owned(),
                declaration,
                canonical,
                result,
                parameters,
                is_record,
                source_position,
            ));
        }
    }
    variants.retain(|(module, _, canonical, _, _, _, _)| {
        !blocked_groups.contains(&(module.clone(), canonical.clone()))
    });
    variants.sort_by(|left, right| {
        left.2
            .cmp(&right.2)
            .then_with(|| left.0.cmp(&right.0))
            .then_with(|| left.1.name.cmp(&right.1.name))
            .then_with(|| left.1.min_arity.cmp(&right.1.min_arity))
    });

    let mut group_sizes = HashMap::<(String, String), u32>::new();
    for (module, _, canonical, _, _, _, _) in &variants {
        let count = group_sizes
            .entry((module.clone(), canonical.clone()))
            .or_default();
        *count = count.checked_add(1).ok_or_else(|| {
            "error[native_ir.constructor_variants]: constructor union exceeds u32 capacity"
                .to_string()
        })?;
    }
    let mut discriminants = HashMap::<(String, String), u32>::new();
    let mut layouts = NativeConstructorLayouts::new();
    for (module, declaration, canonical, result, parameters, is_record, source_position) in variants
    {
        let group = (module.clone(), canonical.clone());
        let sequential_discriminant = discriminants.entry(group.clone()).or_default();
        let (discriminant, variant_count) =
            source_position.unwrap_or((*sequential_discriminant, group_sizes[&group]));
        let field_types = parameters
            .iter()
            .copied()
            .map(managed_field_type)
            .collect::<Result<Vec<_>, _>>()?;
        let descriptor = Arc::new(
            if is_record {
                ManagedAggregateDescriptor::record(
                    &canonical,
                    declaration
                        .params
                        .iter()
                        .map(|parameter| parameter.name.clone())
                        .zip(field_types)
                        .collect(),
                )
            } else {
                let variant_name = source_position
                    .and_then(|_| direct_source_variant_name(declaration))
                    .unwrap_or_else(|| declaration.name.clone());
                let field_names = source_position
                    .and_then(|(discriminant, _)| {
                        direct_source_field_names(
                            declaration.core_return_type.as_ref()?,
                            discriminant,
                        )
                    })
                    .unwrap_or_else(|| {
                        declaration
                            .params
                            .iter()
                            .map(|parameter| Some(parameter.name.clone()))
                            .collect()
                    });
                ManagedAggregateDescriptor::constructor(
                    &canonical,
                    &variant_name,
                    declaration
                        .core_return_type
                        .as_ref()
                        .map_or(discriminant, |ty| structural_discriminant(ty, discriminant)),
                    variant_count,
                    field_names
                        .into_iter()
                        .zip(field_types)
                        .enumerate()
                        .map(|(index, (name, ty))| {
                            (
                                canonical_structural_field_name(
                                    &canonical,
                                    &declaration.name,
                                    index,
                                    name.as_deref(),
                                ),
                                ty,
                            )
                        })
                        .collect(),
                )
            }
            .map_err(|error| format!("error[native_ir.constructor_layout]: {error}"))?,
        );
        *sequential_discriminant += 1;
        let identity = format!("{module}.{}", declaration.name);
        let key = (identity, declaration.min_arity);
        let encoded_layout = Arc::<[u8]>::from(
            encode_aggregate_layout(&descriptor)
                .map_err(|error| format!("error[native_ir.constructor_abi]: {error}"))?,
        );
        let layout = Arc::new(NativeConstructorLayout {
            parameter_core_types: declaration
                .params
                .iter()
                .map(|parameter| {
                    parameter
                        .core_ty
                        .clone()
                        .or_else(|| core_type_from_text(&parameter.ty))
                })
                .collect(),
            parameters,
            result,
            result_core_type: declaration.core_return_type.clone(),
            descriptor,
            encoded_layout,
        });
        if layouts.insert(key.clone(), layout.clone()).is_some() {
            return Err(format!(
                "error[native_ir.constructor_duplicate]: duplicate constructor `{}/{}`",
                key.0, key.1
            ));
        }
        if module == consumer_module {
            layouts.insert((declaration.name.clone(), declaration.min_arity), layout);
        }
    }
    Ok(layouts)
}

/// A checked tagged variant explicitly names its enclosing union in a field.
pub(super) fn has_recursive_payload(owner: &str, body: &CoreType) -> bool {
    let CoreType::Union(variants) = body else {
        return false;
    };
    variants.iter().any(|variant| {
        if let Some(CoreType::Named(name)) =
            super::collection_intrinsic_specialization::list_element(variant)
        {
            return name == owner;
        }
        let CoreType::Tuple(fields) = variant else {
            return false;
        };
        matches!(
            fields.first(),
            Some(CoreTupleTypeElem::Type(CoreType::AtomLiteral(_)))
        ) && fields[1..].iter().any(|field| match field {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                matches!(ty, CoreType::Named(name) if name == owner)
            }
        })
    })
}

/// Builds qualified layouts once, then installs only consumer-local aliases.
pub(super) fn native_application_constructor_layouts(
    cores: &mut [CoreModule],
) -> Result<ApplicationLayouts, String> {
    let constructor_modules = cores
        .iter()
        .map(|core| (core.module.as_str(), core.constructors.as_slice()))
        .collect::<Vec<_>>();
    let type_modules = cores
        .iter()
        .map(|core| (core.module.as_str(), core.types.as_slice()))
        .collect::<Vec<_>>();
    let mut base = native_constructor_layouts(&constructor_modules, "")?;
    for (module, types) in &type_modules {
        for declaration in *types {
            let Some(body @ CoreType::Union(_)) = &declaration.core_body else {
                continue;
            };
            if !declaration.params.is_empty() || declaration.visibility.is_opaque() {
                continue;
            }
            let key = format!("{module}.{}", declaration.name);
            if has_recursive_payload(&key, body) {
                Arc::make_mut(&mut base.recursive_unions).insert(key, body.clone());
            }
        }
    }
    install_struct_layouts(&type_modules, "", &mut base)?;
    install_structural_type_layouts(
        cores.iter().flat_map(|core| {
            core.functions.iter().flat_map(|function| {
                function
                    .params
                    .iter()
                    .filter_map(|parameter| parameter.core_ty.as_ref())
                    .chain(function.core_return_type.iter())
            })
        }),
        &mut base,
    )?;
    install_named_structural_type_layouts(
        cores.iter().flat_map(|core| {
            core.types.iter().filter_map(|declaration| {
                if !declaration.params.is_empty() {
                    return None;
                }
                let body = declaration.core_body.as_ref()?;
                let identity = if declaration.name.contains('.') {
                    declaration.name.clone()
                } else {
                    format!("{}.{}", core.module, declaration.name)
                };
                Some((identity, body))
            })
        }),
        &mut base,
    )?;
    let base = Arc::new(base.freeze());
    let mut modules = cores
        .iter_mut()
        .map(|core| (core, Arc::clone(&base)))
        .collect::<Vec<_>>();
    crate::compiler_workers::for_each_mut(
        "native-layouts",
        &mut modules,
        16,
        |(core, layouts)| {
            records::install_local_record_layouts(core, layouts)?;
            for declaration in &core.constructors {
                let qualified = (
                    format!("{}.{}", core.module, declaration.name),
                    declaration.min_arity,
                );
                if let Some(layout) = base.get(&qualified) {
                    Arc::make_mut(layouts).insert(
                        (declaration.name.clone(), declaration.min_arity),
                        layout.clone(),
                    );
                }
            }
            for declaration in &core.types {
                if !declaration.params.is_empty() {
                    continue;
                }
                let Some(CoreType::Struct { name, fields }) = declaration.core_body.as_ref() else {
                    continue;
                };
                if let Some(layout) = base.get(&(name.clone(), fields.len())) {
                    Arc::make_mut(layouts)
                        .insert((declaration.name.clone(), fields.len()), layout.clone());
                }
            }
            Ok(())
        },
    )?;
    Ok(modules
        .into_iter()
        .map(|(core, layouts)| (core.module.clone(), layouts))
        .collect())
}

/// Resolves and lowers one checked fixed-constructor call.
pub(super) fn lower_constructor_call(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
    lower_field: impl Fn(&CoreExpr, Option<&CoreType>) -> Result<(NativeExpr, NativeType), String>,
) -> Result<Option<(NativeExpr, NativeType)>, String> {
    let CoreExpr::ConstructorCall {
        type_args: _,
        constructor,
        constructor_identity,
        args,
    } = expr
    else {
        return Ok(None);
    };
    let identity = constructor_identity.as_deref().unwrap_or(constructor);
    let layout = layouts
        .get(&(identity.to_owned(), args.len()))
        .ok_or_else(|| {
            format!(
                "error[native_ir.constructor]: fixed constructor `{identity}/{}` has no native layout",
                args.len()
            )
        })?;
    let fields = args
        .iter()
        .zip(&layout.parameters)
        .zip(&layout.parameter_core_types)
        .enumerate()
        .map(|(index, ((argument, expected), expected_core))| {
            if let Some(field) = lower_zero_field_managed_variant(argument, *expected, layouts)? {
                return Ok(field);
            }
            let (field, actual) = lower_field(argument, expected_core.as_ref())?;
            if actual != *expected {
                return Err(format!(
                    "error[native_ir.constructor_field]: constructor `{identity}` field {index} requires {expected:?}, found {actual:?}"
                ));
            }
            Ok(field)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some((
        NativeExpr::Construct {
            descriptor: layout.descriptor.clone(),
            encoded_layout: layout.encoded_layout.clone(),
            fields,
        },
        layout.result,
    )))
}

/// Lowers a structural Option/Result constructor using its checked target type.
pub(super) fn lower_structural_constructor_call(
    expr: &CoreExpr,
    target: &CoreType,
    layouts: &NativeConstructorLayouts,
    lower_field: impl Fn(&CoreExpr, &CoreType) -> Result<(NativeExpr, NativeType), String>,
) -> Result<Option<NativeExpr>, String> {
    let CoreExpr::ConstructorCall {
        constructor, args, ..
    } = expr
    else {
        return Ok(None);
    };
    let name = constructor.rsplit('.').next().unwrap_or(constructor);
    if let CoreType::Tuple(elements) = target {
        let Some(CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag))) = elements.first() else {
            return Ok(None);
        };
        let fields = &elements[1..];
        if args.len() != fields.len() {
            return Err(format!(
                "error[native_ir.structural_constructor_arity]: `{name}` expects {} fields",
                fields.len()
            ));
        }
        let mut lowered = vec![NativeExpr::AtomLiteral(Arc::from(tag.as_str()))];
        let mut descriptor_fields = vec![managed_field_type(NativeType::Atom)?];
        for (index, (argument, element)) in args.iter().zip(fields).enumerate() {
            let field_type = match element {
                CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
            };
            let expected = NativeType::from_core(field_type).ok_or_else(|| {
                format!(
                    "error[native_ir.structural_constructor_type]: unsupported `{}`",
                    field_type.contract_text()
                )
            })?;
            let (field, actual) = lower_field(argument, field_type)?;
            if actual != expected {
                return Err(format!(
                    "error[native_ir.structural_constructor_field]: `{name}` field {index} requires {expected:?}, found {actual:?}"
                ));
            }
            lowered.push(field);
            descriptor_fields.push(managed_field_type(expected)?);
        }
        let descriptor = Arc::new(
            ManagedAggregateDescriptor::tuple(
                &super::expression::managed_semantic_contract(target),
                descriptor_fields,
            )
            .map_err(|error| format!("error[native_ir.structural_constructor_layout]: {error}"))?,
        );
        let encoded_layout =
            Arc::<[u8]>::from(encode_aggregate_layout(&descriptor).map_err(|error| {
                format!("error[native_ir.structural_constructor_abi]: {error}")
            })?);
        return Ok(Some(NativeExpr::Construct {
            descriptor,
            encoded_layout,
            fields: lowered,
        }));
    }
    let Some((discriminant, variant_count, fields)) = structural_constructor_fields(name, target)
    else {
        return Ok(None);
    };
    if args.len() != fields.len() {
        return Err(format!(
            "error[native_ir.structural_constructor_arity]: `{name}` expects {} fields",
            fields.len()
        ));
    }
    let canonical = super::expression::managed_semantic_contract(target);
    let mut lowered = Vec::with_capacity(fields.len());
    let mut descriptor_fields = Vec::with_capacity(fields.len());
    for (index, (argument, (field_name, field_type))) in args.iter().zip(&fields).enumerate() {
        let expected = NativeType::from_core(field_type).ok_or_else(|| {
            format!(
                "error[native_ir.structural_constructor_type]: unsupported `{}`",
                field_type.contract_text()
            )
        })?;
        let (field, actual) =
            if let Some(field) = lower_zero_field_managed_variant(argument, expected, layouts)? {
                (field, expected)
            } else {
                lower_field(argument, field_type)?
            };
        if actual != expected {
            return Err(format!(
                "error[native_ir.structural_constructor_field]: `{name}` field {index} requires {expected:?}, found {actual:?}"
            ));
        }
        lowered.push(field);
        descriptor_fields.push((
            canonical_structural_field_name(&canonical, name, index, field_name.as_deref()),
            managed_field_type(expected)?,
        ));
    }
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::constructor(
            &canonical,
            name,
            structural_discriminant(target, discriminant),
            variant_count,
            descriptor_fields,
        )
        .map_err(|error| format!("error[native_ir.structural_constructor_layout]: {error}"))?,
    );
    let encoded_layout = Arc::<[u8]>::from(
        encode_aggregate_layout(&descriptor)
            .map_err(|error| format!("error[native_ir.structural_constructor_abi]: {error}"))?,
    );
    Ok(Some(NativeExpr::Construct {
        descriptor,
        encoded_layout,
        fields: lowered,
    }))
}

type StructuralFields = Vec<(Option<String>, CoreType)>;

pub(super) fn structural_constructor_fields(
    name: &str,
    target: &CoreType,
) -> Option<(u32, u32, StructuralFields)> {
    match target {
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("Option") && args.len() == 1 =>
        {
            match name {
                "None" => Some((0, 2, Vec::new())),
                "Some" => Some((1, 2, vec![(Some("value".to_string()), args[0].clone())])),
                _ => None,
            }
        }
        CoreType::Apply { constructor, args }
            if constructor.rsplit('.').next() == Some("Result") && args.len() == 2 =>
        {
            match name {
                "Ok" => Some((0, 2, vec![(Some("value".to_string()), args[0].clone())])),
                "Err" => Some((1, 2, vec![(Some("reason".to_string()), args[1].clone())])),
                _ => None,
            }
        }
        CoreType::Union(variants) => variants.iter().enumerate().find_map(|(index, variant)| {
            if let CoreType::Struct {
                name: identity,
                fields,
            } = variant
            {
                if identity == name || identity.rsplit('.').next() == Some(name) {
                    return Some((
                        u32::try_from(index).ok()?,
                        u32::try_from(variants.len()).ok()?,
                        fields
                            .iter()
                            .map(|field| (Some(field.name.clone()), field.ty.clone()))
                            .collect(),
                    ));
                }
                return None;
            }
            if matches!(variant, CoreType::AtomLiteral(atom) if constructor_tag(name) == *atom) {
                return Some((
                    u32::try_from(index).ok()?,
                    u32::try_from(variants.len()).ok()?,
                    Vec::new(),
                ));
            }
            let CoreType::Tuple(elements) = variant else {
                return None;
            };
            let (first, fields) = elements.split_first()?;
            let atom = match first {
                crate::terlan_typeck::CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom))
                | crate::terlan_typeck::CoreTupleTypeElem::Field {
                    ty: CoreType::AtomLiteral(atom),
                    ..
                } => atom,
                _ => return None,
            };
            if !((name == "Err" && atom == "error") || constructor_tag(name) == *atom) {
                return None;
            }
            Some((
                u32::try_from(index).ok()?,
                u32::try_from(variants.len()).ok()?,
                fields
                    .iter()
                    .map(|field| match field {
                        crate::terlan_typeck::CoreTupleTypeElem::Type(ty) => (None, ty.clone()),
                        crate::terlan_typeck::CoreTupleTypeElem::Field { name, ty } => {
                            (Some(name.clone()), ty.clone())
                        }
                    })
                    .collect(),
            ))
        }),
        CoreType::Tuple(elements) => {
            let CoreTupleTypeElem::Type(CoreType::AtomLiteral(_)) = elements.first()? else {
                return None;
            };
            // The checked target owns the explicit tuple tag. Generic aliases
            // may intentionally expose a constructor name that differs from
            // that tag (for example `Rule[T] = {Atom["css_rule"], ...}`). The
            // frontend has already proven the constructor-to-target relation;
            // deriving a second tag from its source name loses that evidence.
            let fields = elements
                .iter()
                .skip(1)
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) => (None, ty.clone()),
                    CoreTupleTypeElem::Field { name, ty } => (Some(name.clone()), ty.clone()),
                })
                .collect();
            Some((0, 1, fields))
        }
        _ => None,
    }
}

fn constructor_tag(name: &str) -> String {
    crate::terlan_syntax::type_name_to_atom_payload(name)
}

/// Returns the exact result kind for one resolved constructor call.
pub(super) fn constructor_result_type(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
) -> Option<NativeType> {
    Some(constructor_layout(expr, layouts)?.result)
}

/// Returns the checked semantic result type retained by a constructor layout.
pub(super) fn constructor_result_core_type(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
) -> Option<CoreType> {
    constructor_layout(expr, layouts)?.result_core_type.clone()
}

/// Resolves fixed-constructor metadata shared by native and semantic type queries.
fn constructor_layout<'a>(
    expr: &CoreExpr,
    layouts: &'a NativeConstructorLayouts,
) -> Option<&'a NativeConstructorLayout> {
    let CoreExpr::ConstructorCall {
        type_args: _,
        constructor,
        constructor_identity,
        args,
    } = expr
    else {
        return None;
    };
    let identity = constructor_identity.as_deref().unwrap_or(constructor);
    layouts
        .get(&(identity.to_owned(), args.len()))
        .map(Arc::as_ref)
}

/// Resolves and lowers one fixed named record construction.
pub(super) fn lower_record_construct(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
    local_base: usize,
    lower_field: impl Fn(&CoreExpr, Option<&CoreType>) -> Result<(NativeExpr, NativeType), String>,
) -> Result<Option<(NativeExpr, NativeType)>, String> {
    let CoreExpr::RecordConstruct { name, fields } = expr else {
        return Ok(None);
    };
    let layout = record_layout(name, fields.len(), layouts)?;
    let mut source_names = HashSet::new();
    let mut lowered = Vec::with_capacity(fields.len());
    for field in fields {
        if !source_names.insert(field.key.as_str()) {
            return Err(format!(
                "error[native_ir.record_field_duplicate]: record `{name}` repeats field `{}`",
                field.key
            ));
        }
        let expected_core = layout.field_type(&field.key);
        let (value, ty) = lower_field(&field.value, expected_core)?;
        let value = rebase_callee_locals(&value, local_base, lowered.len());
        lowered.push((field, (value, ty)));
    }
    let ordered = ordered_record_fields(name, &layout.descriptor, fields, &lowered, local_base)?;
    let construct = NativeExpr::Construct {
        descriptor: layout.descriptor.clone(),
        encoded_layout: layout.encoded_layout.clone(),
        fields: ordered,
    };
    Ok(Some((
        if lowered.is_empty() {
            construct
        } else {
            NativeExpr::Let {
                bindings: lowered.into_iter().map(|(_, (value, _))| value).collect(),
                body: Box::new(construct),
            }
        },
        layout.result,
    )))
}

/// Returns the exact result kind for one named record construction.
pub(super) fn record_construct_result_type(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
) -> Option<NativeType> {
    let CoreExpr::RecordConstruct { name, fields } = expr else {
        return None;
    };
    record_layout(name, fields.len(), layouts)
        .ok()
        .map(|layout| layout.result)
}

/// Returns the checked semantic result for one named record construction.
pub(super) fn record_construct_result_core_type(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
) -> Option<CoreType> {
    let CoreExpr::RecordConstruct { name, fields } = expr else {
        return None;
    };
    record_layout(name, fields.len(), layouts)
        .ok()?
        .result_core_type
        .clone()
}

/// Resolves and lowers one persistent update of a fixed named record.
pub(super) fn lower_record_update(
    expr: &CoreExpr,
    layouts: &NativeConstructorLayouts,
    local_base: usize,
    lower_value: impl Fn(&CoreExpr) -> Result<(NativeExpr, NativeType), String>,
) -> Result<Option<(NativeExpr, NativeType)>, String> {
    let CoreExpr::RecordUpdate { base, name, fields } = expr else {
        return Ok(None);
    };
    let (base, base_type) = lower_value(base)?;
    let layout = record_update_layout(name, base_type, layouts)?;
    let mut source_names = HashSet::new();
    let mut lowered = Vec::with_capacity(fields.len());
    for field in fields {
        if !source_names.insert(field.key.as_str()) {
            return Err(format!(
                "error[native_ir.record_update_duplicate]: record `{name}` repeats update field `{}`",
                field.key
            ));
        }
        let index = layout
            .descriptor
            .fields()
            .iter()
            .position(|expected| expected.name() == Some(field.key.as_str()))
            .ok_or_else(|| {
                format!(
                    "error[native_ir.record_update_missing]: record `{name}` has no field `{}`",
                    field.key
                )
            })?;
        // Updates need the same checked field context as record construction,
        // especially for Option/union values and empty collections.
        let contextual = layout
            .parameter_core_types
            .get(index)
            .and_then(Option::as_ref)
            .map(|target_type| CoreExpr::Cast {
                expr: Box::new(field.value.clone()),
                target_type: target_type.clone(),
            });
        let (value, ty) = lower_value(contextual.as_ref().unwrap_or(&field.value))?;
        let value = rebase_callee_locals(&value, local_base, lowered.len().saturating_add(1));
        lowered.push((field, (value, ty)));
    }
    let NativeType::ManagedRef(semantic) = base_type else {
        return Err(format!(
            "error[native_ir.record_update_base]: record `{name}` requires a managed aggregate"
        ));
    };
    let fields = layout
        .descriptor
        .fields()
        .iter()
        .enumerate()
        .map(|(index, expected)| {
            let field = expected.name().ok_or_else(|| {
                format!("error[native_ir.record_update_shape]: record `{name}` has an unnamed field")
            })?;
            if let Some((source_index, (_, (_, actual)))) = lowered
                .iter()
                .enumerate()
                .find(|(_, (source, _))| source.key == field)
            {
                let expected = native_field_type(expected.field_type())?;
                if *actual != expected {
                    return Err(format!(
                        "error[native_ir.record_update_type]: record `{name}` field `{field}` requires {expected:?}, found {actual:?}"
                    ));
                }
                return Ok(NativeExpr::Param(
                    local_base.saturating_add(1).saturating_add(source_index),
                ));
            }
            let encoded = if native_field_type(expected.field_type())?.is_managed_reference() {
                encode_aggregate_field_operation(semantic, index)
            } else {
                encode_aggregate_scalar_field_operation(semantic, index)
            }
            .map_err(|error| format!("error[native_ir.record_update_operation]: {error}"))?;
            Ok(NativeExpr::ManagedOperation {
                encoded: Arc::from(encoded),
                args: vec![NativeExpr::Param(local_base)],
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut bindings = Vec::with_capacity(lowered.len().saturating_add(1));
    bindings.push(base);
    bindings.extend(lowered.into_iter().map(|(_, (value, _))| value));
    Ok(Some((
        NativeExpr::Let {
            bindings,
            body: Box::new(NativeExpr::Construct {
                descriptor: layout.descriptor.clone(),
                encoded_layout: layout.encoded_layout.clone(),
                fields,
            }),
        },
        layout.result,
    )))
}

/// Returns the exact result kind for one persistent named-record update.
pub(super) fn record_update_result_type(
    name: &str,
    base: NativeType,
    layouts: &NativeConstructorLayouts,
) -> Result<NativeType, String> {
    record_update_layout(name, base, layouts).map(|layout| layout.result)
}

/// Resolves the single physical layout selected by an explicit record update.
fn record_update_layout<'a>(
    name: &str,
    base: NativeType,
    layouts: &'a NativeConstructorLayouts,
) -> Result<&'a NativeConstructorLayout, String> {
    let mut candidates = layouts
        .iter()
        .filter(|((identity, _), layout)| identity == name && layout.result == base)
        .map(|(_, layout)| layout);
    let candidate = candidates.next().ok_or_else(|| {
        format!(
            "error[native_ir.record_update_identity]: `{name}` does not identify the receiver layout"
        )
    })?;
    if candidates.any(|layout| layout.encoded_layout != candidate.encoded_layout) {
        return Err(format!(
            "error[native_ir.record_update_layout]: record `{name}` has ambiguous physical layouts"
        ));
    }
    Ok(candidate)
}

impl NativeConstructorLayout {
    pub(super) fn field_type(&self, name: &str) -> Option<&CoreType> {
        let index = self
            .descriptor
            .fields()
            .iter()
            .position(|field| field.name() == Some(name))?;
        self.parameter_core_types.get(index)?.as_ref()
    }
}

/// Resolves one unique local or qualified record constructor layout.
pub(super) fn record_layout<'a>(
    name: &str,
    arity: usize,
    layouts: &'a NativeConstructorLayouts,
) -> Result<&'a NativeConstructorLayout, String> {
    if let Some(layout) = layouts.get(&(name.to_string(), arity)) {
        return Ok(layout);
    }
    let mut candidates = layouts
        .iter()
        .filter(|((identity, candidate_arity), _)| {
            *candidate_arity == arity && identity.rsplit('.').next() == Some(name)
        })
        .map(|(_, layout)| layout);
    let candidate = candidates.next().ok_or_else(|| {
        format!("error[native_ir.record_layout]: record `{name}/{arity}` has no admitted layout")
    })?;
    if candidates.any(|layout| layout.encoded_layout != candidate.encoded_layout) {
        return Err(format!(
            "error[native_ir.record_layout]: record `{name}/{arity}` is ambiguous"
        ));
    }
    Ok(candidate)
}

/// Orders compiler locals into canonical physical fields after source-order evaluation.
fn ordered_record_fields(
    name: &str,
    descriptor: &ManagedAggregateDescriptor,
    source: &[CoreRecordExprField],
    lowered: &[(&CoreRecordExprField, (NativeExpr, NativeType))],
    local_base: usize,
) -> Result<Vec<NativeExpr>, String> {
    if descriptor.fields().len() != source.len() {
        return Err(format!(
            "error[native_ir.record_shape]: record `{name}` requires {} fields, found {}",
            descriptor.fields().len(),
            source.len()
        ));
    }
    descriptor
        .fields()
        .iter()
        .map(|expected| {
            let field = expected.name().ok_or_else(|| {
                format!("error[native_ir.record_shape]: record `{name}` has an unnamed field")
            })?;
            let (source_index, (_, (_, actual))) = lowered
                .iter()
                .enumerate()
                .find(|(_, (source, _))| source.key == field)
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.record_field_missing]: record `{name}` requires field `{field}`"
                    )
                })?;
            let expected = native_field_type(expected.field_type())?;
            if *actual != expected {
                return Err(format!(
                    "error[native_ir.record_field_type]: record `{name}` field `{field}` requires {expected:?}, found {actual:?}"
                ));
            }
            Ok(NativeExpr::Param(local_base.saturating_add(source_index)))
        })
        .collect()
}

mod projection;
pub(super) use projection::managed_field_projection;
