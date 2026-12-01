//! Preserves literal discriminants and checked fields in named record unions.

use super::*;

pub(in crate::commands::bind) fn discriminated_constructors(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<RecordVariant>> {
    let shape = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
    let presence = shape.record_constructor_discriminant().is_none()
        && shape.record_presence_discriminant().is_some();
    constructors_with(alias, |ty| {
        if presence {
            recursive_unions::raw_value_preserving_aliases(ty, declarations)
        } else {
            recursive_unions::raw_value(ty, declarations, &alias.type_params)
        }
    })
}

pub(in crate::commands::bind) fn getter_type(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    type_parameters: &[String],
) -> Option<TsTypeRef> {
    let field = |ty: &TsTypeRef| match ty {
        TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never => Some(ty.clone()),
        _ => recursive_unions::raw_value(ty, declarations, type_parameters),
    };
    match ty {
        TsTypeRef::Union(arms) => Some(TsTypeRef::Union(
            arms.iter().map(field).collect::<Option<_>>()?,
        )),
        _ => field(ty),
    }
}

pub(super) fn constructors_with(
    alias: &TsTypeAliasDeclaration,
    mut raw: impl FnMut(&TsTypeRef) -> Option<TsTypeRef>,
) -> Option<Vec<RecordVariant>> {
    let ty = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
    let TsTypeRef::Union(arms) = ty else {
        return None;
    };
    let record_bounds = alias.checked_record_bounds()?;
    if !record_bounds.is_empty() && ty.record_discriminant().is_none() {
        return None;
    }
    let Some(discriminator) = ty.record_constructor_discriminant() else {
        return if alias.type_params.is_empty() {
            presence_constructors(ty, &mut raw)
        } else {
            None
        };
    };
    let records = arms
        .iter()
        .map(TsTypeRef::record_fields)
        .collect::<Option<Vec<_>>>()?;
    let mut variants = Vec::new();
    for fields in records {
        let field = fields.iter().find(|field| field.name == discriminator)?;
        let name = match literal(&field.ty) {
            Some(BindingLiteral::String(value)) => format!("from_{discriminator}_{value}"),
            Some(value) => format!(
                "from_{discriminator}_{}",
                serde_json::to_string(&value).ok()?
            ),
            None => format!("from_{discriminator}"),
        };
        variants.push(constructor(&name, fields, field, false, &mut raw)?);
        if field.optional {
            variants.push(constructor(
                &format!("without_{discriminator}"),
                fields,
                field,
                true,
                &mut raw,
            )?);
        }
    }
    for variant in &mut variants {
        variant.record_bounds.clone_from(&record_bounds);
    }
    Some(variants)
}

fn presence_constructors(
    ty: &TsTypeRef,
    raw: &mut impl FnMut(&TsTypeRef) -> Option<TsTypeRef>,
) -> Option<Vec<RecordVariant>> {
    let (absent, present, key) = ty.record_presence_discriminant()?;
    let mut variants = Vec::new();
    let mut names = BTreeSet::new();
    for (fields, omit_key) in [(absent, true), (present, false)] {
        if fields
            .iter()
            .any(|field| field.private_symbol && !field.optional)
        {
            continue;
        }
        // Optional singleton properties may be omitted. The generated
        // constructors describe the supported subset of the declaration.
        let fields = fields
            .iter()
            .filter(|field| {
                !field.optional
                    || (!field.private_symbol
                        && !matches!(field.ty, TsTypeRef::Undefined | TsTypeRef::Never)
                        && literal(&field.ty).is_none())
            })
            .cloned()
            .collect::<Vec<_>>();
        if omit_key {
            let name = format!("without_{}", key.name);
            if let Some(variant) = constructor(&name, &fields, key, true, raw) {
                variants.push(variant);
            }
            continue;
        }
        let index = fields.iter().position(|field| field.same_key(key))?;
        let required = &fields[index];
        let alternatives = match &required.ty {
            TsTypeRef::Union(arms) => arms.as_slice(),
            ty => std::slice::from_ref(ty),
        };
        for (alternative_index, alternative) in alternatives.iter().enumerate() {
            let name = presence_constructor_name(key, alternative, alternative_index);
            if !names.insert(name.clone()) {
                continue;
            }
            let mut fields = fields.clone();
            fields[index].ty = alternative.clone();
            if let Some(variant) = constructor(&name, &fields, required, false, raw) {
                variants.push(variant);
            }
        }
    }
    for variant in &mut variants {
        variant.partial = true;
    }
    (!variants.is_empty()).then_some(variants)
}

fn presence_constructor_name(key: &TsRecordField, value: &TsTypeRef, index: usize) -> String {
    let label = match value {
        TsTypeRef::StringLiteral(value) => Some(value.as_str()),
        TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => name.rsplit('.').next(),
        _ => None,
    };
    let prefix = format!("from_{}", key.name);
    source_name_to_terlan_identifier(&label.map_or_else(
        || format!("{prefix}_{}", index + 1),
        |label| format!("{prefix}_{label}"),
    ))
}

fn constructor(
    name: &str,
    fields: &[TsRecordField],
    discriminator: &TsRecordField,
    omit_discriminator: bool,
    raw: &mut impl FnMut(&TsTypeRef) -> Option<TsTypeRef>,
) -> Option<RecordVariant> {
    let mut arguments = Vec::new();
    let mut entries = Vec::new();
    let mut identifiers = BTreeSet::new();
    for field in fields {
        let discriminant = field.name == discriminator.name;
        if (discriminant && omit_discriminator) || (field.optional && field.ty == TsTypeRef::Never)
        {
            continue;
        }
        let value = if let Some(value) = literal(&field.ty) {
            // The discriminator gets a separate constructor when it may be
            // omitted. Other optional literals need their own presence slots.
            if field.optional && !discriminant {
                return None;
            }
            BindingShape::Literal(value)
        } else {
            let value = argument_type(&field.ty, raw)?;
            let mut ty = map_ts_type_to_terlan(&value).terlan_type?;
            if field.optional {
                ty = format!("Option[{ty}]");
            }
            let identifier = source_name_to_terlan_identifier(&field.name);
            if !identifiers.insert(identifier.clone()) {
                return None;
            }
            let index = arguments.len();
            arguments.push(DomPropertyPlan {
                field_projection: None,
                js_name: field.name.clone(),
                terlan_name: identifier,
                doc: None,
                readonly: true,
                write_supported: false,
                optional: field.optional,
                undefined_only: field.optional,
                terlan_type: ty,
            });
            BindingShape::Argument(index)
        };
        entries.push((field.name.clone(), value));
    }
    Some(RecordVariant {
        name: source_name_to_terlan_identifier(name),
        object_bounds: Vec::new(),
        record_bounds: Vec::new(),
        fields: arguments,
        partial: false,
        shape: Some(BindingShape::Object(entries)),
    })
}

fn argument_type(
    ty: &TsTypeRef,
    raw: &mut impl FnMut(&TsTypeRef) -> Option<TsTypeRef>,
) -> Option<TsTypeRef> {
    use TsTypeRef::*;
    match ty {
        Null => Some(Named("std.js.Null".into())),
        Undefined => Some(Named("std.js.Undefined".into())),
        Union(arms) => Some(Union(
            arms.iter()
                .map(|arm| argument_type(arm, raw))
                .collect::<Option<_>>()?,
        )),
        _ => raw(ty),
    }
}

pub(in crate::commands::bind) fn literal(ty: &TsTypeRef) -> Option<BindingLiteral> {
    match ty {
        TsTypeRef::StringLiteral(value) => Some(BindingLiteral::String(value.clone())),
        TsTypeRef::BooleanLiteral(value) => Some(BindingLiteral::Bool(*value)),
        TsTypeRef::NumberLiteral(value) => value.json_number().map(BindingLiteral::Number),
        _ => None,
    }
}
