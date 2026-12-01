//! Preserves typed access to selected JavaScript record union branches.

use super::*;
use crate::commands::bind::ts_type_mapping::TsRecordField;
use crate::support::js_binding_registry::{BindingLiteral, BindingTypeCheck};

pub(super) fn project(
    alias: &TsTypeAliasDeclaration,
    module_path: &str,
    records: &mut RecordParameterModules<'_>,
    members: &mut Vec<DomMemberPlan>,
) {
    let TsTypeRef::Union(arms) = &alias.ty else {
        return;
    };
    let Some(discriminator) = alias.ty.record_constructor_discriminant() else {
        return;
    };
    let Some(arms) = arms
        .iter()
        .map(TsTypeRef::record_fields)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let closed = alias.ty.record_discriminant().is_some();
    let optional_tags = arms
        .iter()
        .flat_map(|fields| fields.iter())
        .filter(|field| field.name == discriminator && field.optional)
        .count();
    let mut operation_names = member_names(members);
    for fields in &arms {
        let Some(tag) = fields.iter().find(|field| field.name == discriminator) else {
            continue;
        };
        let Some(literal) = record_variants::discriminant_literal(&tag.ty) else {
            continue;
        };
        let mut guard = vec![BindingFieldCheck {
            key: tag.name.clone(),
            optional: tag.optional && optional_tags == 1,
            check: BindingTypeCheck::Literal(literal.clone()),
        }];
        if !closed {
            let Some(extra) = fields
                .iter()
                .filter(|field| field.name != discriminator)
                .map(|field| field_check(field, records.declarations, &mut BTreeSet::new()))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            guard.extend(extra);
        }
        let fields = getters(fields, &arms, tag, alias, records.declarations);
        if fields.is_empty() {
            continue;
        }

        let label = match &literal {
            BindingLiteral::String(value) => value.clone(),
            _ => serde_json::to_string(&literal).expect("serializable discriminant"),
        };
        let operation = source_name_to_terlan_identifier(&format!("as_{discriminator}_{label}"));
        let operation = fresh_name(&operation, |name| !operation_names.contains(name));
        operation_names.insert(operation.clone());
        let base = source_name_to_terlan_identifier(&format!("{discriminator}_{label}"));
        let base = base.split('_').map(terlan_type_name).collect::<String>();
        let name = fresh_name(&base, |name| {
            !records.occupied.contains(&format!("{module_path}.{name}"))
                && !records
                    .occupied
                    .contains(&format!("{module_path}.{name}Test"))
        });
        let path = format!("{module_path}.{name}");
        records
            .occupied
            .extend([path.clone(), format!("{path}Test")]);
        let result = if alias.type_params.is_empty() {
            path.clone()
        } else {
            format!("{path}[{}]", alias.type_params.join(", "))
        };
        let directory = namespace_to_source_dir(module_path);
        records.modules.push(DomModulePlan {
            object_type: true,
            source_path: format!("{directory}/{name}.terl"),
            interface_path: format!("{directory}/{name}.terli"),
            summary_path: format!("std/summaries/{path}.typi"),
            test_path: format!("{directory}/{name}Test.terl"),
            module_path: path,
            type_name: name,
            source_interface: alias.name.clone(),
            type_params: alias.type_params.clone(),
            type_constraints: Vec::new(),
            host_parents: Vec::new(),
            alias_target: None,
            constructible: false,
            callback_mixin: false,
            record_parameter: false,
            record_variants: Vec::new(),
            doc: Some(format!(
                "Checked view of the `{discriminator}` case `{label}`."
            )),
            members: fields,
        });
        members.push(narrowing_method(
            operation,
            &result,
            format!("Returns the original record when it matches the `{label}` case."),
            guard,
        ));
    }
}

pub(super) fn narrowing_method(
    name: String,
    result: &str,
    doc: String,
    guard: Vec<BindingFieldCheck>,
) -> DomMemberPlan {
    DomMemberPlan::Method(Box::new(DomMethodPlan {
        partial: false,
        explicit_receiver: None,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::RecordNarrow,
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
        record_guard: Some(guard),
        string_templates: None,
        js_name: String::new(),
        terlan_name: name,
        doc: Some(doc),
        optional: false,
        params: Vec::new(),
        return_type: format!("std.core.Option[{result}]"),
        undefined_only: true,
    }))
}

pub(super) fn member_names(members: &[DomMemberPlan]) -> BTreeSet<String> {
    members
        .iter()
        .map(|member| match member {
            DomMemberPlan::Property(property) => property.terlan_name.clone(),
            DomMemberPlan::Method(method) => method.terlan_name.clone(),
        })
        .collect()
}

fn getters(
    fields: &[TsRecordField],
    arms: &[&[TsRecordField]],
    tag: &TsRecordField,
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Vec<DomMemberPlan> {
    let mut names = BTreeSet::new();
    fields
        .iter()
        .filter_map(|field| {
            if field.name == tag.name
                || arms
                    .iter()
                    .all(|arm| arm.iter().any(|other| other == field))
            {
                return None;
            }
            let ty = record_variants::discriminated_getter_type(
                &field.ty,
                declarations,
                &alias.type_params,
            )?;
            let identifier = source_name_to_terlan_identifier(&field.name);
            let identifier = fresh_name(&identifier, |name| !names.contains(name));
            names.insert(identifier.clone());
            let property = TsPropertyDeclaration {
                name: field.name.clone(),
                computed_key: None,
                doc: None,
                readonly: true,
                optional: field.optional,
                ty,
            };
            let mut plan = map_property(
                &alias.name,
                &alias.type_params,
                &TsTypeRef::Named(alias.name.clone()),
                &property,
                declarations,
                &mut Vec::new(),
            )?;
            plan.terlan_name = identifier;
            plan.write_supported = false;
            Some(DomMemberPlan::Property(plan))
        })
        .collect()
}

pub(super) fn fresh_name(base: &str, available: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_owned())
        .chain((2..).map(|index| format!("{base}_{index}")))
        .find(|name| available(name))
        .expect("record views have unbounded suffixes")
}

fn field_check(
    field: &TsRecordField,
    declarations: &BTreeMap<String, &TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Option<BindingFieldCheck> {
    Some(BindingFieldCheck {
        key: field.name.clone(),
        optional: field.optional,
        check: value_check(&field.ty, declarations, seen)?,
    })
}

fn value_check(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Option<BindingTypeCheck> {
    use BindingTypeCheck as Check;
    if let Some(literal) = record_variants::discriminant_literal(ty) {
        return Some(Check::Literal(literal));
    }
    Some(match ty {
        TsTypeRef::Primitive(primitive) => match primitive {
            TsPrimitiveType::String => Check::String,
            TsPrimitiveType::Number => Check::Number,
            TsPrimitiveType::Boolean => Check::Boolean,
            TsPrimitiveType::BigInt => Check::BigInt,
            TsPrimitiveType::Void => Check::Undefined,
        },
        TsTypeRef::Null => Check::Null,
        TsTypeRef::Undefined => Check::Undefined,
        TsTypeRef::Unknown | TsTypeRef::Any => Check::Unknown,
        TsTypeRef::Never => Check::Never,
        TsTypeRef::Object => Check::Object(Vec::new()),
        TsTypeRef::Union(arms) if !arms.is_empty() => Check::Union(
            arms.iter()
                .map(|arm| value_check(arm, declarations, seen))
                .collect::<Option<_>>()?,
        ),
        TsTypeRef::Record(fields)
        | TsTypeRef::HostRecord(fields)
        | TsTypeRef::ProjectedRecord(fields) => Check::Object(
            fields
                .iter()
                .map(|field| field_check(field, declarations, seen))
                .collect::<Option<_>>()?,
        ),
        TsTypeRef::Named(name) if name == "std.js.Unknown" => Check::Unknown,
        TsTypeRef::Named(name) if name == "std.js.Null" => Check::Null,
        TsTypeRef::Named(name) if name == "std.js.Undefined" => Check::Undefined,
        TsTypeRef::Named(name) => {
            let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
                return None;
            };
            if alias.imported || !alias.type_params.is_empty() || !seen.insert(name.clone()) {
                return None;
            }
            let result = value_check(&alias.ty, declarations, seen);
            seen.remove(name);
            return result;
        }
        _ => return None,
    })
}
