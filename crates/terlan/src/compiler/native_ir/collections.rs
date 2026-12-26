//! Checked collection-schema inventory for direct AOT images.

use crate::compiler::native_ir::standard_abi;
use crate::compiler::native_ir::NativeType;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use crate::runtime::native_image::managed::{
    encode_collection_layout, ManagedCollectionDescriptor, ManagedFieldType, SemanticTypeId,
};
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CorePrimitiveIntrinsic, CoreTupleTypeElem, CoreType,
};

use super::{
    aggregate_types::RecordLayout,
    constructors::managed_field_type,
    expression::{managed_semantic_contract, normalize_recursive_managed_type},
};

/// Use the same recursive declarations as value construction and pattern
/// projection. A list retains its nominal identity even when its elements
/// are physically stored using the union's boxed representation.
#[derive(Default)]
pub(super) struct CollectionInventory<'a> {
    constructors: Option<&'a super::NativeConstructorLayouts>,
    records: HashSet<RecordLayout>,
    encoded: BTreeSet<Vec<u8>>,
}

impl<'a> CollectionInventory<'a> {
    pub(super) fn new(constructors: &'a super::NativeConstructorLayouts) -> Self {
        Self {
            constructors: Some(constructors),
            ..Self::default()
        }
    }

    pub(super) fn types<'t>(
        &mut self,
        types: impl IntoIterator<Item = &'t CoreType>,
    ) -> Result<(), String> {
        for ty in types {
            inventory_type(ty, self)?;
        }
        Ok(())
    }

    pub(super) fn expressions<'t>(
        &mut self,
        expressions: impl IntoIterator<Item = &'t CoreExpr>,
    ) -> Result<(), String> {
        for expression in expressions {
            inventory_expr(expression, self)?;
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Vec<Arc<[u8]>> {
        self.encoded.into_iter().map(Arc::from).collect()
    }
}

/// Standalone schema checks precede application constructor registration.
pub(super) fn managed_collection_layouts<'a>(
    types: impl IntoIterator<Item = &'a CoreType>,
) -> Result<Vec<Arc<[u8]>>, String> {
    let mut inventory = CollectionInventory::default();
    inventory.types(types)?;
    Ok(inventory.finish())
}

#[cfg(test)]
fn managed_expression_collection_layouts<'a>(
    expressions: impl IntoIterator<Item = &'a CoreExpr>,
) -> Result<Vec<Arc<[u8]>>, String> {
    let mut inventory = CollectionInventory::default();
    inventory.expressions(expressions)?;
    Ok(inventory.finish())
}

/// Fixed arrays can use the VM's indexed storage operations. Their
/// descriptor still belongs to Array[N, T], distinct from List[T] and
/// arrays of every other length. Never accept a symbolic size as concrete.
pub(super) fn fixed_array(ty: &CoreType) -> Option<(usize, &CoreType)> {
    let CoreType::Apply { constructor, args } = ty else {
        return None;
    };
    let [CoreType::Named(size), element] = args.as_slice() else {
        return None;
    };
    if constructor != "Array" {
        return None;
    }
    Some((size.strip_prefix("$const:")?.parse().ok()?, element))
}

/// Keep the declared size in every pass that constructs an array type.
pub(super) fn array_type(length: usize, element: CoreType) -> CoreType {
    CoreType::Apply {
        constructor: "Array".into(),
        args: vec![CoreType::Named(format!("$const:{length}")), element],
    }
}

/// A positional projection consumes a proven constant. Dynamic or invalid
/// indices must remain visible to the normal IndexGet checks.
pub(super) fn tuple_slot(base: &CoreType, index: &CoreExpr) -> Option<usize> {
    let CoreType::Tuple(fields) = base else {
        return None;
    };
    let slot = crate::terlan_typeck::core_expr_lowering::constant_index(index)?;
    usize::try_from(slot).ok().filter(|i| *i < fields.len())
}

/// Retain the checked tuple shape on the base until scalar replacement has
/// decided whether the aggregate can be eliminated.
pub(super) fn tuple_base(expr: &CoreExpr) -> Option<(&CoreExpr, &CoreType)> {
    match expr {
        CoreExpr::Cast {
            expr,
            target_type: ty @ CoreType::Tuple(_),
        } => Some((expr, ty)),
        _ => None,
    }
}

/// A tuple needs evidence for the selected position, unlike a homogeneous
/// collection. Both overload selection and lowering use the same proof.
pub(super) fn projection_type<'a>(base: &'a CoreType, index: &CoreExpr) -> Option<&'a CoreType> {
    if let CoreType::Tuple(fields) = base {
        let slot = tuple_slot(base, index)?;
        return match &fields[slot] {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => Some(ty),
        };
    }
    super::collection_intrinsic_specialization::indexed_element(base)
}

/// Inventories one type and every nested collection argument exactly once.
fn inventory_type(ty: &CoreType, layouts: &mut CollectionInventory<'_>) -> Result<(), String> {
    match ty {
        CoreType::List(element) => {
            insert_list(ty, element, layouts)?;
            inventory_type(element, layouts)?;
        }
        CoreType::Apply { constructor, args } => {
            use standard_abi::Collection;
            match standard_abi::collection(constructor, args) {
                Collection::List(element) => insert_list(ty, element, layouts)?,
                Collection::Map(key, value) => insert_map(ty, key, value, layouts)?,
                Collection::Set(element) => insert_set(ty, element, layouts)?,
                Collection::InvalidArity => {
                    return Err(format!(
                        "error[native_ir.collection_arity]: `{}` has an invalid collection arity",
                        ty.contract_text()
                    ));
                }
                Collection::Other if constructor == "Array" => {
                    let (_, element) = fixed_array(ty).ok_or_else(|| {
                        format!(
                            "error[native_ir.array_size]: unresolved {}",
                            ty.contract_text()
                        )
                    })?;
                    insert_list(ty, element, layouts)?;
                }
                Collection::Other => {}
            }
            for argument in standard_abi::stored_arguments(constructor, args) {
                inventory_type(argument, layouts)?;
            }
        }
        CoreType::Tuple(elements) => {
            for element in elements {
                match element {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                        inventory_type(ty, layouts)?
                    }
                }
            }
        }
        CoreType::Struct { name, fields } => {
            let record = RecordLayout::new(name, fields);
            if !layouts.records.contains(&record) {
                for field in fields.iter() {
                    inventory_type(&field.ty, layouts)?;
                }
                // A failed pass must not certify an incomplete record.
                layouts.records.insert(record);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                inventory_type(&field.value, layouts)?;
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for parameter in params {
                inventory_type(parameter, layouts)?;
            }
            inventory_type(return_type, layouts)?;
        }
        CoreType::Union(items) => {
            for item in items {
                inventory_type(item, layouts)?;
            }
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

fn inventory_expr(expr: &CoreExpr, layouts: &mut CollectionInventory<'_>) -> Result<(), String> {
    match expr {
        CoreExpr::Intrinsic(call) => {
            inventory_type(&call.return_type, layouts)?;
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::StringConcat)
            ) {
                inventory_type(&CoreType::List(Box::new(CoreType::String)), layouts)?;
            }
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmBytesFromList)
            ) {
                inventory_type(&CoreType::List(Box::new(CoreType::Int)), layouts)?;
            }
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapFromEntries)
            ) {
                inventory_map_entry_list(&call.return_type, layouts)?;
            }
            if matches!(
                call.id,
                CoreIntrinsicId::Primitive(
                    CorePrimitiveIntrinsic::ListIterator
                        | CorePrimitiveIntrinsic::MapIterator
                        | CorePrimitiveIntrinsic::SetIterator
                )
            ) {
                inventory_iterator_storage(&call.return_type, layouts)?;
            }
            inventory_exprs(&call.args, layouts)
        }
        CoreExpr::Cast { expr, target_type } => {
            inventory_type(target_type, layouts)?;
            inventory_expr(expr, layouts)
        }
        CoreExpr::List(items) => {
            if let Some(ty) = super::expression::literal_collection_type(expr)
                .or_else(|| super::expression::witnessed_collection_type(expr))
            {
                inventory_type(&ty, layouts)?;
            }
            inventory_exprs(items, layouts)
        }
        CoreExpr::Tuple(items)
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
            // sql_query_transition builds a projection list after this inventory.
            // Admit its layout even when the application never declares List[String].
            inventory_type(&CoreType::List(Box::new(CoreType::String)), layouts)?;
            inventory_type(result_core_type, layouts)?;
            inventory_exprs(parameters, layouts)
        }
        CoreExpr::Case { scrutinee, clauses } => {
            inventory_expr(scrutinee, layouts)?;
            for clause in clauses {
                if let Some(guard) = &clause.guard {
                    inventory_expr(guard, layouts)?;
                }
                inventory_expr(&clause.body, layouts)?;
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
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            inventory_expr(body, layouts)?;
            for clause in of_clauses.iter().chain(catch_clauses) {
                if let Some(guard) = &clause.guard {
                    inventory_expr(guard, layouts)?;
                }
                inventory_expr(&clause.body, layouts)?;
            }
            if let Some(after) = after_clause {
                inventory_expr(&after.trigger, layouts)?;
                inventory_expr(&after.body, layouts)?;
            }
            Ok(())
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

fn inventory_exprs(
    expressions: &[CoreExpr],
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    for expression in expressions {
        inventory_expr(expression, layouts)?;
    }
    Ok(())
}

fn inventory_map_entry_list(
    map: &CoreType,
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    let Some((key, value)) =
        crate::compiler::native_ir::collection_intrinsic_specialization::map_elements(map)
    else {
        return Ok(());
    };
    let pair = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(key.clone()),
        CoreTupleTypeElem::Type(value.clone()),
    ]);
    inventory_type(&CoreType::List(Box::new(pair)), layouts)
}

/// Iterators use immutable managed lists as their direct-AOT physical storage.
/// The public opaque `Iterator[T]` type alone does not inventory that backing
/// collection, so every iterator intrinsic must admit `List[T]` explicitly.
fn inventory_iterator_storage(
    iterator: &CoreType,
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    let CoreType::Apply { constructor, args } = iterator else {
        return Ok(());
    };
    if !standard_abi::iterator(constructor) || args.len() != 1 {
        return Ok(());
    }
    inventory_type(&CoreType::List(Box::new(args[0].clone())), layouts)
}

/// Inserts one canonical list schema.
fn insert_list(
    collection: &CoreType,
    element: &CoreType,
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    let element = layouts
        .constructors
        .map_or(element, |constructors| constructors.payload_type(element));
    let normalized_element = normalize_recursive_managed_type(element);
    let descriptor = ManagedCollectionDescriptor::list_with_reference_variants(
        &managed_semantic_contract(collection),
        collection_field_type(&normalized_element)?,
        transparent_reference_variants(&normalized_element)?,
    )
    .map_err(collection_schema_error)?;
    layouts
        .encoded
        .insert(encode_collection_layout(&descriptor).map_err(collection_schema_error)?);
    Ok(())
}

/// Returns concrete managed reference semantics for a transparent union.
/// Mixed scalar/reference unions retain their exact synthetic semantic because
/// they do not share one physical reference slot representation.
fn transparent_reference_variants(ty: &CoreType) -> Result<Vec<SemanticTypeId>, String> {
    let CoreType::Union(variants) = ty else {
        return Ok(Vec::new());
    };
    // A boxed union admits its own descriptor only. Admitting the raw
    // alternatives would bypass the discriminant checked by the reader.
    if super::union_values::is_boxed(ty) {
        return Ok(Vec::new());
    }
    let mut semantics = Vec::with_capacity(variants.len());
    for variant in variants {
        let Some(native) = NativeType::from_core(variant) else {
            return Ok(Vec::new());
        };
        let ManagedFieldType::Reference(semantic) = managed_field_type(native)? else {
            return Ok(Vec::new());
        };
        semantics.push(semantic);
    }
    if variants.iter().any(|variant| {
        matches!(
            variant,
            CoreType::List(element) if matches!(element.as_ref(), CoreType::Named(_))
        )
    }) {
        let fixpoint = CoreType::List(Box::new(ty.clone()));
        let native = NativeType::from_core(&fixpoint).ok_or_else(|| {
            "error[native_ir.collection_type]: recursive union fixpoint is not native".to_string()
        })?;
        let ManagedFieldType::Reference(semantic) = managed_field_type(native)? else {
            return Err(
                "error[native_ir.collection_type]: recursive union fixpoint is not a reference"
                    .to_string(),
            );
        };
        semantics.push(semantic);
    }
    Ok(semantics)
}

/// Inserts one canonical map schema.
fn insert_map(
    collection: &CoreType,
    key: &CoreType,
    value: &CoreType,
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    let descriptor = ManagedCollectionDescriptor::map(
        &managed_semantic_contract(collection),
        collection_field_type(key)?,
        collection_field_type(value)?,
    )
    .map_err(collection_schema_error)?;
    layouts
        .encoded
        .insert(encode_collection_layout(&descriptor).map_err(collection_schema_error)?);
    Ok(())
}

/// Inserts one canonical set schema.
fn insert_set(
    collection: &CoreType,
    element: &CoreType,
    layouts: &mut CollectionInventory<'_>,
) -> Result<(), String> {
    let descriptor = ManagedCollectionDescriptor::set(
        &managed_semantic_contract(collection),
        collection_field_type(element)?,
    )
    .map_err(collection_schema_error)?;
    layouts
        .encoded
        .insert(encode_collection_layout(&descriptor).map_err(collection_schema_error)?);
    Ok(())
}

/// Converts one concrete collection slot through the canonical NativeIR type map.
fn collection_field_type(ty: &CoreType) -> Result<ManagedFieldType, String> {
    NativeType::from_core(ty)
        .ok_or_else(|| {
            format!(
                "error[native_ir.collection_type]: `{}` is not a concrete managed collection field",
                ty.contract_text()
            )
        })
        .and_then(managed_field_type)
}

/// Adds compiler ownership to one managed-schema validation failure.
fn collection_schema_error(error: impl std::fmt::Display) -> String {
    format!("error[native_ir.collection_schema]: {error}")
}

#[cfg(test)]
#[path = "collections_test.rs"]
#[cfg(test)]
mod collections_test;
