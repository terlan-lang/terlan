//! Checked JavaScript object construction for record-union method arguments.

use super::*;
use crate::commands::bind::ts_parser_adapter::combine_union_types;
use crate::commands::bind::ts_type_mapping::{TsPrimitiveType, TsRecordField};
use crate::support::js_binding_registry::{BindingLiteral, BindingShape};

#[path = "ts_record_variants/recursive_unions.rs"]
pub(super) mod recursive_unions;

#[path = "ts_record_variants/discriminated_records.rs"]
mod discriminated_records;

pub(super) use discriminated_records::discriminated_constructors;
pub(super) use discriminated_records::getter_type as discriminated_getter_type;
pub(super) use discriminated_records::literal as discriminant_literal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct RecordVariant {
    pub(in crate::commands::bind) object_bounds: Vec<String>,
    pub(in crate::commands::bind) record_bounds: Vec<String>,
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) fields: Vec<DomPropertyPlan>,
    pub(in crate::commands::bind) partial: bool,
    pub(in crate::commands::bind) shape: Option<BindingShape>,
}

pub(super) struct RecordParameterModules<'a> {
    pub(super) declarations: &'a BTreeMap<String, &'a TsDeclaration>,
    pub(super) occupied: BTreeSet<String>,
    pub(super) modules: Vec<DomModulePlan>,
}

impl<'a> RecordParameterModules<'a> {
    pub(super) fn new(declarations: &'a BTreeMap<String, &'a TsDeclaration>) -> Self {
        let occupied = declarations.keys().cloned().collect();
        Self {
            declarations,
            occupied,
            modules: Vec::new(),
        }
    }

    pub(super) fn project(
        &mut self,
        namespace: &str,
        owner: &str,
        this_type: &TsTypeRef,
        method: &TsMethodDeclaration,
    ) -> Option<(DomMethodPlan, TsMethodDeclaration)> {
        if method.call_kind != TsCallKind::Method {
            return None;
        }
        let mut projected = method.clone();
        let mut modules: Vec<DomModulePlan> = Vec::new();
        let namespace = format!(
            "{}.{}",
            binding_namespace(namespace),
            terlan_type_name(owner)
        );
        for parameter in &mut projected.params {
            if parameter.optional || parameter.rest || !parameter.ty.is_record_union() {
                continue;
            }
            let TsTypeRef::Union(variants) = &parameter.ty else {
                unreachable!()
            };
            let plans = map_variants(variants, self.declarations);
            if plans.is_empty() {
                return None;
            }
            let base = [&method.name, &parameter.name]
                .iter()
                .flat_map(|name| {
                    source_name_to_terlan_identifier(name)
                        .split('_')
                        .map(terlan_type_name)
                        .collect::<Vec<_>>()
                })
                .collect::<String>();
            let type_name = std::iter::once(base.clone())
                .chain((2..).map(|suffix| format!("{base}{suffix}")))
                .find(|candidate| {
                    let path = format!("{namespace}.{candidate}");
                    !self.occupied.contains(&path)
                        && !modules.iter().any(|item| item.module_path == path)
                })?;
            let module_path = format!("{namespace}.{type_name}");
            let source_dir = namespace_to_source_dir(&namespace);
            parameter.ty = TsTypeRef::Named(module_path.clone());
            modules.push(DomModulePlan {
                object_type: false,
                constructible: false,
                callback_mixin: false,
                record_parameter: true,
                record_variants: plans,
                module_path: module_path.clone(),
                source_interface: format!("{owner}.{}.{}", method.name, parameter.name),
                doc: None,
                type_name: type_name.clone(),
                type_params: Vec::new(),
                type_constraints: Vec::new(),
                host_parents: Vec::new(),
                alias_target: None,
                source_path: format!("{source_dir}/{type_name}.terl"),
                interface_path: format!("{source_dir}/{type_name}.terli"),
                summary_path: format!("std/summaries/{module_path}.typi"),
                test_path: format!("{source_dir}/{type_name}Test.terl"),
                members: Vec::new(),
            });
        }
        if modules.is_empty() {
            return None;
        }
        projected.partial = true;
        let plan = map_method(owner, this_type, &projected, false, &mut Vec::new())?;
        self.occupied
            .extend(modules.iter().map(|item| item.module_path.clone()));
        self.modules.extend(modules);
        Some((plan, projected))
    }
}

fn map_variants(
    types: &[TsTypeRef],
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Vec<RecordVariant> {
    let variants = types
        .iter()
        .map(|ty| ty.record_fields().expect("closed record alternative"))
        .collect::<Vec<_>>();
    let mut counts = BTreeMap::<&str, usize>::new();
    for fields in &variants {
        for field in *fields {
            if field.ty != TsTypeRef::Never {
                *counts.entry(&field.name).or_default() += 1;
            }
        }
    }
    variants
        .into_iter()
        .filter_map(|fields| {
            let mut discriminants = fields
                .iter()
                .filter(|field| field.ty != TsTypeRef::Never && counts[field.name.as_str()] == 1);
            let name = match (discriminants.next(), discriminants.next()) {
                (Some(field), None) => {
                    source_name_to_terlan_identifier(&format!("from_{}", field.name))
                }
                _ => "construct".to_owned(),
            };
            map_record_case(name, fields, declarations)
        })
        .collect()
}

pub(super) fn exclusive_constructors(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<RecordVariant>> {
    let cases = ty.exclusive_record_cases()?;
    let cases_count = cases.len();
    let mut names = BTreeSet::new();
    let mut variants = Vec::new();
    for (fields, field) in cases {
        let name = source_name_to_terlan_identifier(&format!("from_{field}"));
        if !names.insert(name.clone()) {
            return None;
        }
        if let Some(variant) = map_record_case(name, fields, declarations) {
            variants.push(variant);
        }
    }
    if variants.len() < cases_count {
        for variant in &mut variants {
            variant.partial = true;
        }
    }
    (!variants.is_empty()).then_some(variants)
}

fn map_record_case(
    name: String,
    fields: &[TsRecordField],
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<RecordVariant> {
    map_variant(name, fields, |field| {
        let original = field_input_type(&field.ty, field.optional, false);
        if matches!(original, Some((_, false))) {
            return original;
        }
        let value = match &field.ty {
            TsTypeRef::Union(arms) if field.optional => combine_union_types(
                arms.iter()
                    .filter(|arm| **arm != TsTypeRef::Undefined)
                    .cloned()
                    .collect(),
            ),
            _ => field.ty.clone(),
        };
        (packed_tuple_input(&value, declarations) || dependent_record_input(&value, declarations))
            .then(|| recursive_unions::raw_value_preserving_aliases(&value, declarations))
            .flatten()
            .filter(|ty| map_ts_type_to_terlan(ty).terlan_type.is_some())
            .map(|ty| (ty, false))
            .or(original)
            .or_else(|| {
                recursive_unions::raw_callback(&field.ty, declarations)
                    .or_else(|| recursive_unions::raw_record(&field.ty, declarations))
                    .map(|callback| (callback, false))
            })
    })
}

fn dependent_record_input(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    let TsTypeRef::Generic { name, .. } = ty else {
        return false;
    };
    matches!(declarations.get(name), Some(TsDeclaration::TypeAlias(alias))
        if alias.dependent_record && alias.ty.record_fields().is_none())
}

fn packed_tuple_input(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    match ty {
        TsTypeRef::Union(arms) => arms.iter().any(|arm| packed_tuple_input(arm, declarations)),
        TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => matches!(
            declarations.get(name),
            Some(TsDeclaration::TypeAlias(alias))
                if matches!(&alias.ty, TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements)
                    if elements.iter().any(|element| element.rest))
        ),
        _ => false,
    }
}

pub(super) fn host_record(fields: &[TsRecordField]) -> Option<(RecordVariant, Vec<DomMemberPlan>)> {
    let variant = map_variant("construct".into(), fields, |field| {
        field_input_type(&field.ty, field.optional, true)
    })?;
    let members = variant
        .fields
        .iter()
        .filter(|property| {
            fields
                .iter()
                .find(|field| field.name == property.js_name)
                .is_some_and(|field| {
                    matches!(
                        field_input_type(&field.ty, field.optional, true),
                        Some((_, false))
                    )
                })
        })
        .cloned()
        .map(DomMemberPlan::Property)
        .collect();
    Some((variant, members))
}

pub(super) fn mapped_field_constructors(
    fields: &[TsRecordField],
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Vec<RecordVariant> {
    fields
        .iter()
        .filter_map(|field| {
            let ty = mapped_field_input(field, declarations)?;
            let terlan_type = map_ts_type_to_terlan(&ty).terlan_type?;
            Some(RecordVariant {
                name: source_name_to_terlan_identifier(&format!("with_{}", field.name)),
                object_bounds: Vec::new(),
                record_bounds: Vec::new(),
                fields: vec![DomPropertyPlan {
                    field_projection: None,
                    js_name: field.name.clone(),
                    terlan_name: "value".into(),
                    doc: None,
                    readonly: true,
                    write_supported: false,
                    optional: false,
                    undefined_only: false,
                    terlan_type,
                }],
                partial: false,
                shape: Some(BindingShape::Object(vec![(
                    field.name.clone(),
                    BindingShape::Argument(0),
                )])),
            })
        })
        .collect()
}

pub(super) fn mapped_field_input(
    field: &TsRecordField,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<TsTypeRef> {
    recursive_unions::raw_value(&raw_nullish(&field.ty), declarations, &[])
}

pub(super) fn readonly_record_entries(
    interface: &TsInterfaceDeclaration,
    type_name: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if !interface.type_params.is_empty() || !interface.parents.is_empty() {
        return None;
    }
    let [TsInterfaceMember::Method(method)] = interface.members.as_slice() else {
        return None;
    };
    if method.call_kind != (TsCallKind::Index { readonly: true }) || method.name != "[string]" {
        return None;
    }
    let raw = recursive_unions::raw_value(&method.return_type, declarations, &[])?;
    let value = map_ts_type_to_terlan(&raw).terlan_type?;
    Some(DomMethodPlan {
        partial: false,
        explicit_receiver: None,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::RecordEntries,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        callable_bounds: Vec::new(),
        record_bounds: Vec::new(),
        property_key_bounds: Vec::new(),
        object_bounds: Vec::new(),
        field_projections: Vec::new(),
        string_key_bounds: Vec::new(),
        raw_value_bounds: Vec::new(),
        omittable_record: None,
        payload_bound: None,
        application: None,
        record_guard: None,
        string_templates: None,
        js_name: String::new(),
        terlan_name: "from_entries".into(),
        doc: Some("Constructs a JavaScript record from key-value pairs.".into()),
        optional: false,
        params: vec![DomParamPlan {
            js_name: "entries".into(),
            terlan_name: "entries".into(),
            optional: false,
            rest: false,
            skip_inference: false,
            terlan_type: format!("List[{{std.js.String.JsString, {value}}}]"),
            optional_alternatives: Vec::new(),
        }],
        return_type: type_name.into(),
        undefined_only: false,
    })
}

pub(super) fn mapped_record_constructor(
    fields: &[TsRecordField],
    declarations: &BTreeMap<String, &TsDeclaration>,
    partial_domain: bool,
) -> Option<RecordVariant> {
    let mut variant = map_variant("construct".into(), fields, |field| {
        recursive_unions::raw_value(&raw_nullish(&field.ty), declarations, &[])
            .map(|ty| (ty, false))
    })?;
    if partial_domain {
        variant.partial = true;
        return Some(variant);
    }
    (!variant.partial).then_some(variant)
}

pub(super) fn raw_nullish(ty: &TsTypeRef) -> TsTypeRef {
    match ty {
        TsTypeRef::Null => TsTypeRef::Named("std.js.Null".into()),
        TsTypeRef::Undefined => TsTypeRef::Named("std.js.Undefined".into()),
        TsTypeRef::Union(arms) => TsTypeRef::Union(arms.iter().map(raw_nullish).collect()),
        _ => ty.clone(),
    }
}

/// A structural interface can be constructed with its required fields and the
/// supported optional fields. The declaration graph has already checked its bases.
pub(super) fn interface_constructors(
    interface: &TsInterfaceDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Vec<RecordVariant> {
    let indexed_record = optional_string_index_record(interface);
    let projected_generic_record = interface.raw_record_constructor
        && interface.type_params.len() == interface.type_constraints.len();
    if !(interface.structural_record || indexed_record)
        || (!interface.type_params.is_empty()
            && interface.constructor_object_bounds.is_empty()
            && !projected_generic_record)
    {
        return Vec::new();
    }
    let mut fields = Vec::new();
    let mut partial = false;
    for member in &interface.members {
        match member {
            TsInterfaceMember::Property(property) => fields.push(TsRecordField {
                private_symbol: false,
                name: property.name.clone(),
                optional: property.optional,
                readonly: property.readonly,
                ty: property.ty.clone(),
            }),
            TsInterfaceMember::Unsupported(member) if member.optional_property => partial = true,
            TsInterfaceMember::Method(method)
                if indexed_record && matches!(method.call_kind, TsCallKind::Index { .. }) => {}
            _ => return Vec::new(),
        }
    }
    partial |= interface.partial_projection.unwrap_or(false);
    let complete = || {
        map_variant("construct".into(), &fields, |field| {
            recursive_unions::raw_value(
                &raw_nullish(&field.ty),
                declarations,
                &interface.type_params,
            )
            .map(|ty| (ty, false))
        })
    };
    if !interface.type_params.is_empty() || interface.raw_record_constructor || indexed_record {
        return complete()
            .into_iter()
            .map(|mut variant| {
                variant
                    .object_bounds
                    .clone_from(&interface.constructor_object_bounds);
                variant.partial |= partial;
                variant
            })
            .collect();
    }
    let legacy = map_variant("construct".into(), &fields, |field| {
        if interface.partial_projection.is_some() && partial_value_type(&field.ty) {
            Some((field.ty.clone(), false))
        } else {
            field_input_type(&field.ty, field.optional, true).or_else(|| {
                let TsTypeRef::Named(name) = &field.ty else {
                    return None;
                };
                let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
                    return None;
                };
                alias
                    .ty
                    .string_literals()
                    .is_some()
                    .then(|| (field.ty.clone(), false))
            })
        }
    })
    .or_else(|| {
        map_variant("construct".into(), &fields, |field| {
            let declared_input = matches!(&field.ty, TsTypeRef::Named(name)
                if declarations.contains_key(name));
            if field.optional || declared_input {
                if let Some(raw) = recursive_unions::raw_value(&field.ty, declarations, &[]) {
                    return Some((raw, false));
                }
            }
            field_input_type(&field.ty, field.optional, true)
        })
    });
    let Some(mut variant) = legacy else {
        return Vec::new();
    };
    variant.partial |= partial;
    let additional = if variant.partial && !partial {
        complete()
            .filter(|complete| !complete.partial && complete.fields.len() > variant.fields.len())
    } else {
        None
    };
    std::iter::once(variant).chain(additional).collect()
}

fn optional_string_index_record(interface: &TsInterfaceDeclaration) -> bool {
    if !interface.plain_record || !interface.type_params.is_empty() || interface.members.len() < 2 {
        return false;
    }
    let mut indexes = interface.members.iter().filter_map(|member| match member {
        TsInterfaceMember::Method(method)
            if matches!(method.call_kind, TsCallKind::Index { .. }) =>
        {
            Some(method)
        }
        _ => None,
    });
    let Some(index) = indexes.next() else {
        return false;
    };
    if index.name != "[string]" || indexes.next().is_some() {
        return false;
    }
    let values = match &index.return_type {
        TsTypeRef::Union(items) => items.as_slice(),
        ty => std::slice::from_ref(ty),
    };
    interface.members.iter().all(|member| match member {
        TsInterfaceMember::Property(property) => {
            property.optional && property.computed_key.is_none() && values.contains(&property.ty)
        }
        TsInterfaceMember::Method(method) => matches!(method.call_kind, TsCallKind::Index { .. }),
        TsInterfaceMember::Unsupported(_) => false,
    })
}

fn map_variant(
    name: String,
    fields: &[TsRecordField],
    input_type: impl Fn(&TsRecordField) -> Option<(TsTypeRef, bool)>,
) -> Option<RecordVariant> {
    if fields.iter().any(|field| field.private_symbol) {
        return None;
    }
    let mut properties = Vec::new();
    let mut identifiers = BTreeSet::new();
    let mut partial = false;
    for field in fields {
        if field.ty == TsTypeRef::Never && field.optional {
            continue;
        }
        let (ty, narrowed) = match input_type(field) {
            Some(result) => result,
            None if field.optional => {
                partial = true;
                continue;
            }
            None => return None,
        };
        partial |= narrowed;
        let mut terlan_type = map_ts_type_to_terlan(&ty).terlan_type?;
        if field.optional {
            terlan_type = format!("Option[{terlan_type}]");
        }
        let terlan_name = source_name_to_terlan_identifier(&field.name);
        if !identifiers.insert(terlan_name.clone()) {
            return None;
        }
        properties.push(DomPropertyPlan {
            field_projection: None,
            js_name: field.name.clone(),
            terlan_name,
            doc: None,
            readonly: true,
            write_supported: false,
            optional: field.optional,
            undefined_only: field.optional,
            terlan_type,
        });
    }
    Some(RecordVariant {
        name,
        object_bounds: Vec::new(),
        record_bounds: Vec::new(),
        fields: properties,
        partial,
        shape: None,
    })
}

fn partial_value_type(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => {
            params.iter().all(partial_value_type)
                && (partial_value_type(return_type)
                    || **return_type == TsTypeRef::Primitive(TsPrimitiveType::Void))
        }
        TsTypeRef::Union(types) => types.iter().all(partial_value_type),
        _ => shape_parameter(ty),
    }
}

/// A concrete tree can supply its exact literals while taking the remaining
/// JavaScript values as checked parameters in declaration order.
pub(super) fn literal_tree(ty: &TsTypeRef) -> Option<RecordVariant> {
    if !matches!(
        ty,
        TsTypeRef::Record(_) | TsTypeRef::Tuple(_) | TsTypeRef::ReadonlyTuple(_)
    ) {
        return None;
    }
    let mut fields = Vec::new();
    let mut fixed = false;
    let shape = build_shape(ty, &mut Vec::new(), &mut fields, &mut fixed)?;
    if !fixed {
        return None;
    }
    Some(RecordVariant {
        name: "construct".into(),
        object_bounds: Vec::new(),
        record_bounds: Vec::new(),
        fields,
        partial: false,
        shape: Some(shape),
    })
}

pub(super) fn string_literals(ty: &TsTypeRef) -> Option<Vec<RecordVariant>> {
    Some(
        ty.string_literals()?
            .into_iter()
            .map(|value| RecordVariant {
                name: source_name_to_terlan_identifier(value),
                object_bounds: Vec::new(),
                record_bounds: Vec::new(),
                fields: Vec::new(),
                partial: false,
                shape: Some(BindingShape::Literal(BindingLiteral::String(value.into()))),
            })
            .collect(),
    )
}

fn build_shape(
    ty: &TsTypeRef,
    path: &mut Vec<String>,
    fields: &mut Vec<DomPropertyPlan>,
    fixed: &mut bool,
) -> Option<BindingShape> {
    use TsTypeRef::*;
    let literal = match ty {
        Record(record) if record.iter().all(|field| !field.optional) => {
            let mut keys = BTreeSet::new();
            let mut entries = Vec::new();
            for field in record {
                if !keys.insert(&field.name) {
                    return None;
                }
                path.push(field.name.clone());
                let value = build_shape(&field.ty, path, fields, fixed)?;
                path.pop();
                entries.push((field.name.clone(), value));
            }
            return Some(BindingShape::Object(entries));
        }
        Tuple(elements) | ReadonlyTuple(elements)
            if elements.iter().all(|item| !item.rest && !item.optional) =>
        {
            let mut entries = Vec::new();
            for (index, element) in elements.iter().enumerate() {
                path.push(
                    element
                        .label
                        .clone()
                        .unwrap_or_else(|| format!("item_{}", index + 1)),
                );
                entries.push(build_shape(&element.ty, path, fields, fixed)?);
                path.pop();
            }
            return Some(BindingShape::Tuple(entries));
        }
        ty if shape_parameter(ty) => {
            let name = source_name_to_terlan_identifier(&path.join("_"));
            if fields.iter().any(|field| field.terlan_name == name) {
                return None;
            }
            let index = fields.len();
            fields.push(DomPropertyPlan {
                field_projection: None,
                js_name: name.clone(),
                terlan_name: name,
                doc: None,
                readonly: true,
                write_supported: false,
                optional: false,
                undefined_only: false,
                terlan_type: map_ts_type_to_terlan(ty).terlan_type?,
            });
            return Some(BindingShape::Argument(index));
        }
        ty => discriminated_records::literal(ty)?,
    };
    *fixed = true;
    Some(BindingShape::Literal(literal))
}

fn shape_parameter(ty: &TsTypeRef) -> bool {
    use TsTypeRef::*;
    match ty {
        Primitive(
            TsPrimitiveType::Boolean
            | TsPrimitiveType::String
            | TsPrimitiveType::Number
            | TsPrimitiveType::BigInt,
        )
        | BrandedPrimitive { .. } => true,
        Named(name) => name.starts_with("std.js."),
        Generic { name, args } => {
            (name == "Promise" || name.starts_with("std.js.")) && args.iter().all(shape_parameter)
        }
        Array(element) => shape_parameter(element),
        Callback {
            params,
            return_type,
        }
        | MethodCallback {
            params,
            return_type,
        } => {
            params.iter().all(shape_parameter)
                && (shape_parameter(return_type)
                    || **return_type == Primitive(TsPrimitiveType::Void))
        }
        _ => false,
    }
}

/// Only emit value types with a checked JavaScript representation. Missing
/// optional fields can be omitted. A required field must have a usable arm.
fn field_input_type(ty: &TsTypeRef, optional: bool, callbacks: bool) -> Option<(TsTypeRef, bool)> {
    fn scalar(ty: &TsTypeRef) -> bool {
        matches!(
            ty,
            TsTypeRef::Primitive(
                TsPrimitiveType::String
                    | TsPrimitiveType::Number
                    | TsPrimitiveType::Boolean
                    | TsPrimitiveType::BigInt
            )
        )
    }

    fn supported(ty: &TsTypeRef) -> bool {
        scalar(ty)
            || matches!(ty, TsTypeRef::Generic { name, args }
            if name == "std.js.Callable.VariadicFunction"
                && matches!(args.as_slice(), [_, result] if scalar(result)))
            || matches!(ty, TsTypeRef::Generic { name, args }
                if name == "std.js.Record" && matches!(args.as_slice(), [value] if shape_parameter(value)))
            || matches!(ty, TsTypeRef::Generic { name, args }
                if name == "std.js.ReadonlyArray" && args.len() == 1)
    }
    match ty {
        TsTypeRef::Union(variants) => {
            let mut values = variants
                .iter()
                .filter(|ty| supported(ty))
                .cloned()
                .collect::<Vec<_>>();
            let narrowed = variants.iter().any(|ty| {
                !supported(ty)
                    && *ty != TsTypeRef::Never
                    && !(optional && *ty == TsTypeRef::Undefined)
            });
            let selected = match values.len() {
                0 => return None,
                1 => values.pop().unwrap(),
                _ => TsTypeRef::Union(values),
            };
            Some((selected, narrowed))
        }
        TsTypeRef::Callback {
            params,
            return_type,
        } if callbacks
            && params.iter().all(|param| scalar(param) || matches!(param, TsTypeRef::Generic { name, args } if name == "std.js.Record" && args.len() == 1))
            && matches!(
                return_type.as_ref(),
                TsTypeRef::Primitive(TsPrimitiveType::Void)
            ) =>
        {
            Some((ty.clone(), false))
        }
        ty if supported(ty) => Some((ty.clone(), false)),
        _ => None,
    }
}
