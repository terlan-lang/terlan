//! Concrete nominal record layouts and typed record construction.

use super::*;
use crate::terlan_typeck::{CoreIntrinsicId, CoreMapTypeField, CoreTypeDecl};

/// Adds syntax-level struct records, which have direct record construction but
/// no constructor declaration in CoreIR.
pub(in crate::compiler::native_ir) fn install_struct_layouts(
    modules: &[(&str, &[CoreTypeDecl])],
    consumer_module: &str,
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    // All declarations here populate the same append-only layout registry.
    let mut visited = HashSet::new();
    for (module, declarations) in modules {
        for declaration in *declarations {
            if !declaration.params.is_empty() {
                continue;
            }
            let Some(CoreType::Struct { name, fields }) = declaration.core_body.as_ref() else {
                continue;
            };
            let parameters = fields
                .iter()
                .map(|field| {
                    let contract = field.ty.contract_text();
                    native_type(Some(&field.ty), &contract).ok_or_else(|| {
                        format!(
                            "error[native_ir.struct_layout_type]: struct `{name}` has an unsupported field `{}` of type `{contract}`",
                            field.name
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let canonical = super::super::expression::managed_semantic_contract(
                declaration.core_body.as_ref().expect("matched struct body"),
            );
            let descriptor = Arc::new(
                ManagedAggregateDescriptor::record(
                    &canonical,
                    fields
                        .iter()
                        .zip(parameters.iter().copied())
                        .map(|(field, ty)| {
                            managed_field_type(ty).map(|ty| (field.name.clone(), ty))
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                )
                .map_err(|error| format!("error[native_ir.struct_layout]: {error}"))?,
            );
            let encoded_layout = Arc::<[u8]>::from(
                encode_aggregate_layout(&descriptor)
                    .map_err(|error| format!("error[native_ir.struct_layout_abi]: {error}"))?,
            );
            let layout = Arc::new(NativeConstructorLayout {
                parameter_core_types: fields.iter().map(|field| Some(field.ty.clone())).collect(),
                parameters,
                result: NativeType::ManagedRef(
                    SemanticTypeId::from_canonical(&canonical)
                        .map_err(|error| format!("error[native_ir.struct_layout]: {error}"))?,
                ),
                result_core_type: declaration.core_body.clone(),
                descriptor,
                encoded_layout,
            });
            // A specialized record's type arguments need not mention every
            // field type. Keep the complete variant set even when a nullary
            // value crosses a suspension as an immediate atom.
            for field in fields.iter() {
                super::structural_registry::install_type(&field.ty, layouts, &mut visited)?;
            }
            let qualified = (name.clone(), fields.len());
            if layouts.contains_key(&qualified) {
                continue;
            }
            layouts.insert(qualified, layout.clone());
            if *module == consumer_module {
                layouts.insert((declaration.name.clone(), fields.len()), layout);
            }
        }
    }
    Ok(())
}

/// Register expression-local records in their consumer only. A typed receive
/// and an inline record can both introduce a layout absent from signatures.
pub(super) fn install_local_record_layouts(
    core: &mut CoreModule,
    layouts: &mut Arc<NativeConstructorLayouts>,
) -> Result<(), String> {
    let mut reflects = false;
    for clause in core.functions.iter_mut().flat_map(|f| &mut f.clauses) {
        for expression in clause
            .guard
            .iter_mut()
            .chain(std::iter::once(&mut clause.body))
        {
            let Some(expr) = &mut expression.core_expr else {
                continue;
            };
            let mut result = Ok(());
            crate::terlan_typeck::visit_core_expr_mut(expr, &mut |expr| {
                if result.is_err() {
                    return;
                }
                reflects = reflects || super::super::reflection::requires_lowering(expr);
                let joined;
                let ty = match &*expr {
                    // A record can carry its checked layout directly on a
                    // literal inside a case arm or a lexical initializer.
                    CoreExpr::Cast {
                        target_type: ty @ CoreType::Map(_),
                        ..
                    } => ty,
                    CoreExpr::If { clauses }
                        if clauses
                            .iter()
                            .any(|arm| matches!(arm.body, CoreExpr::Map(_))) =>
                    {
                        joined = super::super::structured_case::core_expr_type_with_constructors(
                            expr,
                            &HashMap::new(),
                            &HashMap::new(),
                            layouts,
                        );
                        let Some(ty @ CoreType::Map(_)) = joined.as_ref() else {
                            return;
                        };
                        ty
                    }
                    // Message.unwrap is erased. The receive still carries the
                    // checked payload type, including nested record fields.
                    CoreExpr::Intrinsic(call) => match &call.id {
                        CoreIntrinsicId::VmProcessReceiveMessage(payload) => payload,
                        _ => return,
                    },
                    _ => return,
                };
                result = install_structural_type_layouts([ty], Arc::make_mut(layouts));
            });
            result?;
        }
    }
    if reflects {
        super::super::reflection::install(Arc::make_mut(layouts))?;
    }
    Ok(())
}

/// Retains the descriptor used by anonymous-record allocation for field access.
/// Open generic records wait for specialization; no layout is guessed for them.
pub(super) fn install_anonymous_record_layout(
    fields: &[CoreMapTypeField],
    layouts: &mut NativeConstructorLayouts,
) -> Result<(), String> {
    let core_type = CoreType::Map(fields.to_vec());
    let Some(result) = NativeType::from_core(&core_type) else {
        return Ok(());
    };
    let canonical = super::super::expression::managed_semantic_contract(&core_type);
    let key = (format!("$anonymous_record.{canonical}"), fields.len());
    if layouts.contains_key(&key) {
        return Ok(());
    }
    let descriptor = Arc::new(
        super::super::aggregate_types::map_record_descriptor(fields)
            .map_err(|error| error.to_string())?,
    );
    let parameters = descriptor
        .fields()
        .iter()
        .map(|field| native_field_type(field.field_type()))
        .collect::<Result<Vec<_>, _>>()?;
    let encoded_layout = encode_aggregate_layout(&descriptor)
        .map_err(|error| format!("error[native_ir.map_record_layout_abi]: {error}"))?
        .into();
    layouts.insert(
        key,
        Arc::new(NativeConstructorLayout {
            parameters,
            parameter_core_types: fields
                .iter()
                .map(|field| Some(field.value.clone()))
                .collect(),
            result,
            result_core_type: Some(core_type),
            descriptor,
            encoded_layout,
        }),
    );
    Ok(())
}

/// Lowers a generic named record using the concrete checked cast target.
///
/// The target selects a registered concrete layout. Its substituted field
/// types supply context even for empty collections and nullary union values.
/// Ordinary and parameterized records keep the same identity as image metadata.
pub(in crate::compiler::native_ir) fn lower_structural_record_construct(
    expr: &CoreExpr,
    target: &CoreType,
    layouts: &NativeConstructorLayouts,
    lower_field: impl Fn(&CoreExpr, &CoreType) -> Result<(NativeExpr, NativeType), String>,
) -> Result<Option<NativeExpr>, String> {
    let CoreExpr::RecordConstruct { name, fields } = expr else {
        return Ok(None);
    };
    if let CoreType::Union(variants) = target {
        if !variants.iter().any(|variant| matches!(variant, CoreType::Struct { name: identity, .. } if identity == name)) {
            return Err(format!("error[native_ir.record_identity]: `{name}` is not a declared record variant"));
        }
        let canonical = super::super::expression::managed_semantic_contract(target);
        let short = name.rsplit('.').next().unwrap_or(name);
        let key = (format!("$structural.{canonical}.{short}"), fields.len());
        let template = layouts.get(&key).ok_or_else(|| {
            format!(
                "error[native_ir.structural_record_shape]: no admitted union layout for `{name}`"
            )
        })?;
        let mut source = HashMap::new();
        for field in fields {
            if source.insert(field.key.as_str(), &field.value).is_some() {
                return Err(format!(
                    "error[native_ir.record_field_duplicate]: record `{name}` repeats field `{}`",
                    field.key
                ));
            }
        }
        let lowered = template.descriptor.fields().iter().enumerate().map(|(index, field)| {
            let value = field.name().and_then(|name| source.get(name)).ok_or_else(|| format!("error[native_ir.structural_record_field]: missing union record field in `{name}`"))?;
            let expected = template.parameter_core_types[index].as_ref().ok_or("error[native_ir.structural_record_field_type]: missing union field type")?;
            let (value, ty) = lower_field(value, expected)?;
            if ty != template.parameters[index] {
                return Err("error[native_ir.structural_record_field_type]: incompatible union record field".into());
            }
            Ok(value)
        }).collect::<Result<Vec<_>, String>>()?;
        return Ok(Some(NativeExpr::Construct {
            descriptor: Arc::clone(&template.descriptor),
            encoded_layout: Arc::clone(&template.encoded_layout),
            fields: lowered,
        }));
    }
    let target_name = match target {
        CoreType::Apply { constructor, .. } | CoreType::Named(constructor) => constructor,
        CoreType::Struct { name, .. } => name,
        _ => return Ok(None),
    };
    if target_name.rsplit('.').next() != name.rsplit('.').next() {
        return Ok(None);
    }
    let canonical = super::super::expression::managed_semantic_contract(target);
    let template = match layouts.get(&(canonical, fields.len())) {
        Some(layout) => layout,
        None => record_layout(name, fields.len(), layouts)?,
    };
    let mut source = HashMap::new();
    for field in fields {
        if source.insert(field.key.as_str(), &field.value).is_some() {
            return Err(format!(
                "error[native_ir.record_field_duplicate]: record `{name}` repeats field `{}`",
                field.key
            ));
        }
    }
    let mut lowered = Vec::with_capacity(fields.len());
    let mut descriptor_fields = Vec::with_capacity(fields.len());
    for (index, expected) in template.descriptor.fields().iter().enumerate() {
        let field_name = expected.name().ok_or_else(|| {
            format!(
                "error[native_ir.structural_record_shape]: record `{name}` has an unnamed field"
            )
        })?;
        let value = source.get(field_name).ok_or_else(|| {
            format!("error[native_ir.structural_record_field]: record `{name}` is missing field `{field_name}`")
        })?;
        let expected_core = template.parameter_core_types.get(index).and_then(Option::as_ref).ok_or_else(|| {
            format!("error[native_ir.structural_record_field_type]: record `{name}` field `{field_name}` has no checked type")
        })?;
        let (value, ty) = lower_field(value, expected_core)?;
        descriptor_fields.push((field_name.to_string(), managed_field_type(ty)?));
        lowered.push(value);
    }
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::record(template.descriptor.canonical_type(), descriptor_fields)
            .map_err(|error| format!("error[native_ir.structural_record_layout]: {error}"))?,
    );
    let encoded_layout = Arc::<[u8]>::from(
        encode_aggregate_layout(&descriptor)
            .map_err(|error| format!("error[native_ir.structural_record_abi]: {error}"))?,
    );
    Ok(Some(NativeExpr::Construct {
        descriptor,
        encoded_layout,
        fields: lowered,
    }))
}
