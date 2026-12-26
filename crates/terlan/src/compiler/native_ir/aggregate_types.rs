//! Canonical managed layouts for structural product types at native boundaries.

use crate::compiler::native_ir::standard_abi;
use crate::compiler::native_ir::NativeType;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_aggregate_layout, ManagedAggregateDescriptor, ManagedFieldType,
};
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CoreMapExprField, CoreMapTypeField, CorePrimitiveIntrinsic,
    CoreTupleTypeElem, CoreType,
};

use super::{
    constructors::{canonical_structural_field_name, managed_field_type},
    expression::managed_semantic_contract,
};

/// Keep the concrete layout on the producing literal. A bare record name
/// cannot identify one of several instantiations in the same image.
pub(super) fn retain_record_layout(value: &mut CoreExpr, expected: &CoreType) -> bool {
    if !matches!(
        (&*value, expected),
        (CoreExpr::Map(_), CoreType::Map(_))
            | (CoreExpr::RecordConstruct { .. }, CoreType::Apply { .. })
    ) {
        return false;
    }
    retain_literal_layout(value, expected);
    true
}

/// Materialize a fresh product with the layout already established for its
/// producer. Later scalar lowering sees only native references for its fields.
pub(super) fn retain_literal_layout(value: &mut CoreExpr, expected: &CoreType) {
    let literal = std::mem::replace(value, CoreExpr::Map(Vec::new()));
    *value = CoreExpr::Cast {
        expr: Box::new(literal),
        target_type: expected.clone(),
    };
}

/// Result branches own their layouts individually. Leave control flow,
/// captures and suspension points in their original lexical scopes.
pub(super) fn retain_record_result(value: &mut CoreExpr, expected: &CoreType) {
    match value {
        CoreExpr::Let { body, .. } => retain_record_result(body, expected),
        CoreExpr::Case { clauses, .. } => {
            for clause in clauses {
                retain_record_result(&mut clause.body, expected);
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                retain_record_result(&mut clause.body, expected);
            }
        }
        _ => {
            retain_record_layout(value, expected);
        }
    }
}

/// One module can expose multiple layouts under the same nominal name.
/// Retain the shared fields while this inventory exists, so even a synthetic
/// type that goes out of scope cannot leave a reusable address behind.
pub(super) struct RecordLayout {
    owner: String,
    fields: Arc<[crate::terlan_typeck::CoreStructTypeField]>,
}

impl RecordLayout {
    pub(super) fn new(
        name: &str,
        fields: &Arc<[crate::terlan_typeck::CoreStructTypeField]>,
    ) -> Self {
        Self {
            owner: name.to_owned(),
            fields: Arc::clone(fields),
        }
    }
}

impl std::hash::Hash for RecordLayout {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.owner.hash(state);
        std::ptr::hash(Arc::as_ptr(&self.fields), state);
    }
}

impl PartialEq for RecordLayout {
    fn eq(&self, other: &Self) -> bool {
        self.owner == other.owner && Arc::ptr_eq(&self.fields, &other.fields)
    }
}
impl Eq for RecordLayout {}

#[derive(Default)]
struct Inventory<'a> {
    records: HashSet<RecordLayout>,
    seen: HashSet<&'a CoreType>,
    encoded: BTreeSet<Vec<u8>>,
}

pub(super) fn managed_aggregate_layouts<'a>(
    types: impl IntoIterator<Item = &'a CoreType>,
) -> Result<Vec<Arc<[u8]>>, String> {
    let mut layouts = Inventory::default();
    for ty in types {
        inventory(ty, &mut layouts)?;
    }
    Ok(layouts.encoded.into_iter().map(Arc::from).collect())
}

pub(super) fn managed_expression_layouts<'a>(
    expressions: impl IntoIterator<Item = &'a CoreExpr>,
) -> Result<Vec<Arc<[u8]>>, String> {
    let mut layouts = Inventory::default();
    for expression in expressions {
        inventory_expr(expression, &mut layouts)?;
    }
    Ok(layouts.encoded.into_iter().map(Arc::from).collect())
}

/// Builds the one canonical physical descriptor for `std.core.Memory.Layout`.
pub(super) fn memory_layout_descriptor(
) -> Result<(Arc<ManagedAggregateDescriptor>, Arc<[u8]>), String> {
    let descriptor = Arc::new(
        ManagedAggregateDescriptor::record(
            &managed_semantic_contract(&CoreType::Named("std.core.Memory.Layout".to_string())),
            vec![
                ("size".to_string(), ManagedFieldType::Int),
                ("alignment".to_string(), ManagedFieldType::Int),
                ("storage".to_string(), ManagedFieldType::Atom),
            ],
        )
        .map_err(|error| format!("error[native_ir.memory_layout]: {error}"))?,
    );
    let encoded_layout = Arc::from(
        encode_aggregate_layout(&descriptor)
            .map_err(|error| format!("error[native_ir.memory_layout]: {error}"))?,
    );
    Ok((descriptor, encoded_layout))
}

/// A captured anonymous record needs the same ordered field types as its
/// producer. Leave optional fields and unknown field types to contextual typing.
pub(super) fn infer_record_literal(
    fields: &[CoreMapExprField],
    mut infer: impl FnMut(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreType> {
    fields
        .iter()
        .map(|field| {
            if !field.required {
                return None;
            }
            Some(CoreMapTypeField {
                key: field.key.clone(),
                operator: ":".into(),
                readonly: false,
                value: infer(&field.value)?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .map(CoreType::Map)
}

/// Shares anonymous-record layout construction with value lowering.
pub(super) fn map_record_descriptor(
    fields: &[CoreMapTypeField],
) -> super::NativeIrResult<ManagedAggregateDescriptor> {
    ManagedAggregateDescriptor::record(
        &managed_semantic_contract(&CoreType::Map(fields.to_vec())),
        fields
            .iter()
            .map(|field| {
                NativeType::from_core(&field.value)
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.map_record_layout_type]: unsupported field `{}`",
                            field.value.contract_text()
                        )
                    })
                    .and_then(managed_field_type)
                    .map(|ty| (field.key.clone(), ty))
            })
            .collect::<Result<Vec<_>, _>>()?,
    )
    .map_err(|error| format!("error[native_ir.map_record_layout]: {error}").into())
}

fn inventory<'a>(ty: &'a CoreType, layouts: &mut Inventory<'a>) -> Result<(), String> {
    // Hashing an expanded record recursively would walk every path to
    // its shared children before the inventory could recognize a repeat.
    if let CoreType::Struct { name, fields } = ty {
        if !layouts.records.insert(RecordLayout::new(name, fields)) {
            return Ok(());
        }
    } else if !ty.any_type(|part| matches!(part, CoreType::Struct { .. }))
        && !layouts.seen.insert(ty)
    {
        return Ok(());
    }
    for (_, descriptor) in super::union_values::layouts(ty)? {
        layouts
            .encoded
            .insert(encode_aggregate_layout(&descriptor).map_err(|error| error.to_string())?);
    }
    match ty {
        CoreType::Tuple(elements) => {
            let fields = elements
                .iter()
                .map(|element| match element {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                })
                .map(|ty| {
                    NativeType::from_core(ty)
                        .ok_or_else(|| {
                            format!(
                                "error[native_ir.tuple_layout_type]: unsupported tuple field `{}`",
                                ty.contract_text()
                            )
                        })
                        .and_then(managed_field_type)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let descriptor =
                ManagedAggregateDescriptor::tuple(&managed_semantic_contract(ty), fields)
                    .map_err(|error| format!("error[native_ir.tuple_layout]: {error}"))?;
            layouts.encoded.insert(
                encode_aggregate_layout(&descriptor)
                    .map_err(|error| format!("error[native_ir.tuple_layout_abi]: {error}"))?,
            );
            for element in elements {
                inventory(
                    match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    },
                    layouts,
                )?;
            }
        }
        CoreType::List(element) => inventory(element, layouts)?,
        CoreType::Apply { constructor, args }
            if standard_abi::option(constructor) && args.len() == 1 =>
        {
            let field_type = NativeType::from_core(&args[0])
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.option_layout_type]: unsupported Option field `{}`",
                        args[0].contract_text()
                    )
                })
                .and_then(managed_field_type)?;
            let canonical = managed_semantic_contract(ty);
            for descriptor in [
                ManagedAggregateDescriptor::constructor(&canonical, "None", 0, 2, Vec::new()),
                ManagedAggregateDescriptor::constructor(
                    &canonical,
                    "Some",
                    1,
                    2,
                    vec![(Some("value".to_string()), field_type)],
                ),
            ] {
                let descriptor = descriptor
                    .map_err(|error| format!("error[native_ir.option_layout]: {error}"))?;
                layouts.encoded.insert(
                    encode_aggregate_layout(&descriptor)
                        .map_err(|error| format!("error[native_ir.option_layout_abi]: {error}"))?,
                );
            }
            inventory(&args[0], layouts)?;
        }
        CoreType::Apply { constructor, args }
            if standard_abi::result(constructor) && args.len() == 2 =>
        {
            let fields = [("Ok", "value", &args[0]), ("Err", "reason", &args[1])];
            let canonical = managed_semantic_contract(ty);
            for (discriminant, (variant, field_name, field)) in fields.into_iter().enumerate() {
                let field_type = NativeType::from_core(field)
                    .ok_or_else(|| {
                        format!(
                            "error[native_ir.result_layout_type]: unsupported Result field `{}`",
                            field.contract_text()
                        )
                    })
                    .and_then(managed_field_type)?;
                let descriptor = ManagedAggregateDescriptor::constructor(
                    &canonical,
                    variant,
                    u32::try_from(discriminant).map_err(|_| {
                        "error[native_ir.result_layout]: discriminant exceeds u32".to_string()
                    })?,
                    2,
                    vec![(Some(field_name.to_string()), field_type)],
                )
                .map_err(|error| format!("error[native_ir.result_layout]: {error}"))?;
                layouts.encoded.insert(
                    encode_aggregate_layout(&descriptor)
                        .map_err(|error| format!("error[native_ir.result_layout_abi]: {error}"))?,
                );
                inventory(field, layouts)?;
            }
        }
        CoreType::Union(args) if let Some(variants) = tagged_union_variants(args) => {
            let canonical = managed_semantic_contract(ty);
            for (discriminant, (variant_name, fields)) in variants.iter().enumerate() {
                let discriminant = u32::try_from(discriminant).map_err(|_| {
                    "error[native_ir.union_layout]: discriminant exceeds u32".to_string()
                })?;
                let descriptor = ManagedAggregateDescriptor::constructor(
                    &canonical,
                    variant_name,
                    super::constructors::structural_discriminant(ty, discriminant),
                    u32::try_from(variants.len()).map_err(|_| {
                        "error[native_ir.union_layout]: variant count exceeds u32".to_string()
                    })?,
                    fields
                        .iter()
                        .enumerate()
                        .map(|(index, (name, field))| {
                            NativeType::from_core(field)
                                .ok_or_else(|| {
                                    format!(
                                        "error[native_ir.union_layout_type]: unsupported field `{}`",
                                        field.contract_text()
                                    )
                                })
                                .and_then(managed_field_type)
                                .map(|ty| {
                                    (
                                        canonical_structural_field_name(
                                            &canonical,
                                            variant_name,
                                            index,
                                            *name,
                                        ),
                                        ty,
                                    )
                                })
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                )
                .map_err(|error| format!("error[native_ir.union_layout]: {error}"))?;
                layouts.encoded.insert(
                    encode_aggregate_layout(&descriptor)
                        .map_err(|error| format!("error[native_ir.union_layout_abi]: {error}"))?,
                );
                for (_, field) in fields {
                    inventory(field, layouts)?;
                }
            }
        }
        CoreType::Apply { constructor, args } => {
            for argument in super::standard_abi::stored_arguments(constructor, args) {
                inventory(argument, layouts)?;
            }
        }
        CoreType::Union(args) => {
            for argument in args {
                inventory(argument, layouts)?;
            }
        }
        CoreType::Struct { fields, .. } => {
            let descriptor = ManagedAggregateDescriptor::record(
                &managed_semantic_contract(ty),
                fields
                    .iter()
                    .map(|field| {
                        NativeType::from_core(&field.ty)
                            .ok_or_else(|| {
                                format!(
                                    "error[native_ir.struct_layout_type]: unsupported field `{}`",
                                    field.ty.contract_text()
                                )
                            })
                            .and_then(managed_field_type)
                            .map(|ty| (field.name.clone(), ty))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .map_err(|error| format!("error[native_ir.struct_layout]: {error}"))?;
            layouts.encoded.insert(
                encode_aggregate_layout(&descriptor)
                    .map_err(|error| format!("error[native_ir.struct_layout_abi]: {error}"))?,
            );
            for field in fields.iter() {
                inventory(&field.ty, layouts)?;
            }
        }
        CoreType::Map(fields) => {
            let descriptor = map_record_descriptor(fields)?;
            layouts.encoded.insert(
                encode_aggregate_layout(&descriptor)
                    .map_err(|error| format!("error[native_ir.map_record_layout_abi]: {error}"))?,
            );
            for field in fields {
                inventory(&field.value, layouts)?;
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for parameter in params {
                inventory(parameter, layouts)?;
            }
            inventory(return_type, layouts)?;
        }
        CoreType::Named(name)
            if matches!(
                name.as_str(),
                "Error" | "std.core.Error" | "std.core.Error.Error"
            ) =>
        {
            let descriptor = ManagedAggregateDescriptor::record(
                &ty.contract_text(),
                vec![
                    ("code".to_string(), ManagedFieldType::Atom),
                    (
                        "message".to_string(),
                        ManagedFieldType::Reference(
                            crate::runtime::native_image::managed::managed_string_semantic_id(),
                        ),
                    ),
                ],
            )
            .map_err(|error| format!("error[native_ir.portable_error_layout]: {error}"))?;
            layouts.encoded.insert(
                encode_aggregate_layout(&descriptor).map_err(|error| {
                    format!("error[native_ir.portable_error_layout_abi]: {error}")
                })?,
            );
        }
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::IntLiteral(_)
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

type TaggedVariant<'a> = (String, Vec<(Option<&'a str>, &'a CoreType)>);

fn tagged_union_variants(types: &[CoreType]) -> Option<Vec<TaggedVariant<'_>>> {
    types
        .iter()
        .map(|ty| {
            let (atom, fields) = match ty {
                CoreType::AtomLiteral(atom) => (atom, &[][..]),
                CoreType::Tuple(elements) => {
                    let (first, fields) = elements.split_first()?;
                    let atom = match first {
                        CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom))
                        | CoreTupleTypeElem::Field {
                            ty: CoreType::AtomLiteral(atom),
                            ..
                        } => atom,
                        _ => return None,
                    };
                    (atom, fields)
                }
                _ => return None,
            };
            let name = match atom.as_str() {
                "error" => "Err".to_string(),
                value => {
                    let mut chars = value.chars();
                    chars.next()?.to_uppercase().chain(chars).collect()
                }
            };
            let fields = fields
                .iter()
                .map(|field| match field {
                    CoreTupleTypeElem::Type(ty) => (None, ty),
                    CoreTupleTypeElem::Field { name, ty } => (Some(name.as_str()), ty),
                })
                .collect();
            Some((name, fields))
        })
        .collect()
}

fn inventory_expr<'a>(expr: &'a CoreExpr, layouts: &mut Inventory<'a>) -> Result<(), String> {
    match expr {
        CoreExpr::Intrinsic(call) => {
            inventory(&call.return_type, layouts)?;
            if matches!(call.id, CoreIntrinsicId::MemoryLayoutOf(_)) {
                let (_, encoded) = memory_layout_descriptor()?;
                layouts.encoded.insert(encoded.as_ref().to_vec());
            }
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapFromEntries)
            ) {
                inventory_map_entry_pair(&call.return_type, layouts)?;
            }
            inventory_exprs(&call.args, layouts)
        }
        CoreExpr::Cast { expr, target_type } => {
            inventory(target_type, layouts)?;
            inventory_expr(expr, layouts)
        }
        CoreExpr::Tuple(items)
        | CoreExpr::List(items)
        | CoreExpr::Array(items)
        | CoreExpr::RemoteCall { args: items, .. }
        | CoreExpr::ConstructorCall { args: items, .. }
        | CoreExpr::Call { args: items, .. } => inventory_exprs(items, layouts),
        CoreExpr::ListCons { head, tail }
        | CoreExpr::Index {
            base: head,
            index: tail,
        }
        | CoreExpr::BinaryOp {
            left: head,
            right: tail,
            ..
        } => {
            inventory_expr(head, layouts)?;
            inventory_expr(tail, layouts)
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            inventory_expr(expr, layouts)?;
            for generator in generators {
                inventory_expr(&generator.source, layouts)?;
            }
            inventory_exprs(guards, layouts)
        }
        CoreExpr::Let { bindings, body } => {
            for binding in bindings {
                inventory_expr(&binding.value, layouts)?;
            }
            inventory_expr(body, layouts)
        }
        CoreExpr::Map(fields) => {
            for field in fields {
                inventory_expr(&field.value, layouts)?;
            }
            Ok(())
        }
        CoreExpr::RecordConstruct { fields, .. } | CoreExpr::TemplateInstantiate { fields, .. } => {
            for field in fields {
                inventory_expr(&field.value, layouts)?;
            }
            Ok(())
        }
        CoreExpr::RecordUpdate { base, fields, .. } => {
            inventory_expr(base, layouts)?;
            for field in fields {
                inventory_expr(&field.value, layouts)?;
            }
            Ok(())
        }
        CoreExpr::FieldAccess { base, .. } | CoreExpr::RecordAccess { base, .. } => {
            inventory_expr(base, layouts)
        }
        CoreExpr::ConstructorChain { args, record, .. } => {
            inventory_exprs(args, layouts)?;
            inventory_expr(record, layouts)
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            inventory_expr(receiver, layouts)?;
            inventory_exprs(args, layouts)
        }
        CoreExpr::FunctionCall { callee, args } => {
            inventory_expr(callee, layouts)?;
            inventory_exprs(args, layouts)
        }
        CoreExpr::SqlQuery {
            parameters,
            result_core_type,
            ..
        } => {
            inventory(result_core_type, layouts)?;
            inventory_exprs(parameters, layouts)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            inventory_expr(scrutinee, layouts)?;
            inventory_clauses(clauses, layouts)
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            inventory_expr(body, layouts)?;
            inventory_clauses(of_clauses, layouts)?;
            inventory_clauses(catch_clauses, layouts)?;
            if let Some(after) = after_clause {
                inventory_expr(&after.trigger, layouts)?;
                inventory_expr(&after.body, layouts)?;
            }
            Ok(())
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                inventory_expr(&clause.condition, layouts)?;
                inventory_expr(&clause.body, layouts)?;
            }
            Ok(())
        }
        CoreExpr::Lam { body, .. } | CoreExpr::UnaryOp { operand: body, .. } => {
            inventory_expr(body, layouts)
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => Ok(()),
    }
}

fn inventory_map_entry_pair(map: &CoreType, layouts: &mut Inventory<'_>) -> Result<(), String> {
    let Some((key, value)) =
        crate::compiler::native_ir::collection_intrinsic_specialization::map_elements(map)
    else {
        return Ok(());
    };
    // This synthetic tuple is local, so its references cannot enter the
    // surrounding inventory.
    let pair = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(key.clone()),
        CoreTupleTypeElem::Type(value.clone()),
    ]);
    let mut local = Inventory::default();
    inventory(&pair, &mut local)?;
    layouts.encoded.extend(local.encoded);
    Ok(())
}

fn inventory_exprs<'a>(
    expressions: &'a [CoreExpr],
    layouts: &mut Inventory<'a>,
) -> Result<(), String> {
    for expression in expressions {
        inventory_expr(expression, layouts)?;
    }
    Ok(())
}

fn inventory_clauses<'a>(
    clauses: &'a [crate::terlan_typeck::CoreCaseClause],
    layouts: &mut Inventory<'a>,
) -> Result<(), String> {
    for clause in clauses {
        if let Some(guard) = &clause.guard {
            inventory_expr(guard, layouts)?;
        }
        inventory_expr(&clause.body, layouts)?;
    }
    Ok(())
}
