//! Checked views of record unions indexed by a generic map's string keys.

use super::super::ts_type_mapping::TsMappedOptionality;
use super::*;

#[path = "ts_keyed_record_views/conditional.rs"]
mod conditional;

struct RecordPattern<'a> {
    shape: &'a String,
    fields: &'a [TsRecordField],
    tag: &'a TsRecordField,
    indexed: TsTypeRef,
}

fn record_pattern<'a>(
    alias: &'a TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<RecordPattern<'a>> {
    let ([shape], [Some(bound)]) = (
        alias.type_params.as_slice(),
        alias.type_constraints.as_slice(),
    ) else {
        return None;
    };
    if !object_bound(bound) {
        return None;
    }
    let TsTypeRef::Indexed { object, index } = &alias.ty else {
        return None;
    };
    let TsTypeRef::MappedRecord {
        key,
        keys,
        remap: None,
        value,
        inherits_optional,
        optionality,
        ..
    } = object.as_ref()
    else {
        return None;
    };
    if *optionality == TsMappedOptionality::Add
        || (*inherits_optional && *optionality != TsMappedOptionality::Remove)
        || !matches!(string_key_object(keys, declarations), Some(TsTypeRef::Named(name)) if name == shape)
        || string_key_object(index, declarations) != string_key_object(keys, declarations)
    {
        return None;
    }
    let fields = value.record_fields()?;
    let key_type = TsTypeRef::Named(key.clone());
    let mut tags = fields.iter().filter(|field| field.ty == key_type);
    let tag = tags.next()?;
    if tag.optional || tags.next().is_some() {
        return None;
    }
    tag.string_name()?;
    let indexed = TsTypeRef::Indexed {
        object: Box::new(TsTypeRef::Named(shape.clone())),
        index: Box::new(key_type),
    };
    fields
        .iter()
        .any(|field| field.ty == indexed)
        .then_some(RecordPattern {
            shape,
            fields,
            tag,
            indexed,
        })
}

fn object_bound(bound: &TsTypeRef) -> bool {
    matches!(bound, TsTypeRef::Object | TsTypeRef::ObjectBound)
        || matches!(bound, TsTypeRef::Named(name) if name == "std.js.Object")
}

pub(super) fn object_constraints(constraints: &[Option<TsTypeRef>]) -> Option<Vec<Option<String>>> {
    if !constraints.iter().any(Option::is_some) {
        return None;
    }
    constraints
        .iter()
        .map(|bound| match bound {
            None => Some(None),
            Some(bound) if object_bound(bound) => Some(Some("std.js.Object".into())),
            Some(_) => None,
        })
        .collect()
}

pub(super) fn references_view(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    fn visit(
        ty: &mut TsTypeRef,
        declarations: &BTreeMap<String, &TsDeclaration>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        if conditional::is_context(ty, declarations) {
            return true;
        }
        if let TsTypeRef::Generic { name, .. } | TsTypeRef::Named(name) = ty {
            if let Some(TsDeclaration::TypeAlias(alias)) = declarations.get(name) {
                if seen.insert(name.clone())
                    && (record_pattern(alias, declarations).is_some()
                        || visit(&mut alias.ty.clone(), declarations, seen))
                {
                    return true;
                }
            }
        }
        let mut found = false;
        ty.for_each_child_mut(|child| found = found || visit(child, declarations, seen));
        found
    }
    visit(&mut ty.clone(), declarations, &mut BTreeSet::new())
}

pub(super) fn bind_receiver_bounds(
    members: &mut [DomMemberPlan],
    parameters: &[String],
    constraints: &[Option<String>],
) {
    for (name, bound) in parameters.iter().zip(constraints) {
        let Some(bound) = bound else { continue };
        for member in members.iter_mut() {
            match member {
                DomMemberPlan::Property(property) => {
                    let projection =
                        property
                            .field_projection
                            .get_or_insert_with(|| PropertyProjection {
                                fields: Vec::new(),
                                type_bounds: Vec::new(),
                            });
                    if !projection.owners().any(|(owner, _)| owner == name) {
                        projection.type_bounds.push((name.clone(), bound.clone()));
                    }
                }
                DomMemberPlan::Method(method)
                    if method.has_receiver() && !method.type_params.contains(name) =>
                {
                    method.type_params.push(name.clone());
                    method.type_constraints.push(Some(bound.clone()));
                }
                _ => {}
            }
        }
    }
}

pub(super) fn map(
    alias: &TsTypeAliasDeclaration,
    records: &mut RecordParameterModules<'_>,
) -> Option<DomModulePlan> {
    if let Some(view) = conditional::map(alias, records) {
        return Some(view);
    }
    let RecordPattern {
        shape,
        fields,
        tag,
        indexed,
    } = record_pattern(alias, records.declarations)?;
    let tag_name = tag.string_name()?;
    let namespace = binding_namespace(&alias.namespace);
    let name = terlan_type_name(&alias.name);
    let path = format!("{namespace}.{name}");
    let parameter_key = view_parameter(alias, "TKey");
    let payload = view_parameter(alias, "TPayload");
    let mut common = Vec::new();
    let mut selected = Vec::new();
    for field in fields {
        let field_name = field.string_name()?;
        let ty = if field.same_key(tag) {
            TsTypeRef::Primitive(TsPrimitiveType::String)
        } else if field.ty == indexed {
            TsTypeRef::Named(payload.clone())
        } else {
            raw_host_value(&field.ty, records.declarations, &alias.type_params)?
        };
        let property = TsPropertyDeclaration {
            name: field_name.into(),
            computed_key: None,
            doc: None,
            readonly: true,
            optional: field.optional,
            ty,
        };
        let plan = DomMemberPlan::Property(map_property(
            &name,
            &alias.type_params,
            &TsTypeRef::Named(path.clone()),
            &property,
            records.declarations,
            &mut Vec::new(),
        )?);
        if field.ty != indexed {
            common.push(plan.clone());
        }
        selected.push(plan);
    }
    Some(render_view(
        alias,
        View {
            shape,
            tag_name,
            parameter_key,
            payload,
            common,
            selected,
            type_constraints: vec![Some("std.js.Object".into())],
        },
        records,
    ))
}

fn view_parameter(alias: &TsTypeAliasDeclaration, base: &str) -> String {
    record_narrowing::fresh_name(base, |name| {
        !alias.type_params.iter().any(|param| param == name)
    })
}

struct View<'a> {
    shape: &'a str,
    tag_name: &'a str,
    parameter_key: String,
    payload: String,
    common: Vec<DomMemberPlan>,
    selected: Vec<DomMemberPlan>,
    type_constraints: Vec<Option<String>>,
}

fn render_view(
    alias: &TsTypeAliasDeclaration,
    view: View<'_>,
    records: &mut RecordParameterModules<'_>,
) -> DomModulePlan {
    let View {
        shape,
        tag_name,
        parameter_key,
        payload,
        mut common,
        mut selected,
        type_constraints,
    } = view;
    let mut module = empty_module(alias, type_constraints);
    let path = &module.module_path;
    let case_name = record_narrowing::fresh_name("Case", |name| {
        !records.occupied.contains(&format!("{path}.{name}"))
            && !records.occupied.contains(&format!("{path}.{name}Test"))
    });
    let case_path = format!("{path}.{case_name}");
    let case_dir = namespace_to_source_dir(path);
    let mut case_parameters = alias.type_params.clone();
    case_parameters.extend([parameter_key.clone(), payload.clone()]);
    let result = format!("{case_path}[{}]", case_parameters.join(", "));
    let method = source_name_to_terlan_identifier(&format!("as_{tag_name}"));
    let names = record_narrowing::member_names(&common);
    let mut narrow = record_narrowing::narrowing_method(
        record_narrowing::fresh_name(&method, |name| !names.contains(name)),
        &result,
        format!("Returns the original record when `{tag_name}` matches the supplied key."),
        Vec::new(),
    );
    let DomMemberPlan::Method(method) = &mut narrow else {
        unreachable!("narrowing plans are methods");
    };
    method.call_kind = TsCallKind::RecordKeyNarrow;
    method.record_guard = None;
    method.js_name = tag_name.into();
    method.type_params = vec![parameter_key.clone(), payload.clone()];
    method.type_constraints = vec![None, None];
    method.string_key_bounds = vec![[shape.to_owned(), parameter_key.clone()]];
    method.raw_value_bounds = vec![payload.clone()];
    method.field_projections = vec![FieldProjection {
        kind: RecordFieldBound::Required,
        shape: shape.into(),
        shape_bound: None,
        key: FieldKey::Parameter(parameter_key.clone()),
        value: payload,
    }];
    method.params = vec![DomParamPlan {
        js_name: "key".into(),
        terlan_name: "key".into(),
        optional: false,
        rest: false,
        skip_inference: false,
        terlan_type: parameter_key,
        optional_alternatives: Vec::new(),
    }];
    common.push(narrow);
    bind_receiver_bounds(&mut common, &alias.type_params, &module.type_constraints);
    bind_receiver_bounds(&mut selected, &case_parameters, &module.type_constraints);
    module.members = common;
    records
        .occupied
        .extend([case_path.clone(), format!("{case_path}Test")]);
    records.modules.push(DomModulePlan {
        module_path: case_path.clone(),
        type_name: case_name.clone(),
        type_params: case_parameters,
        type_constraints: module
            .type_constraints
            .iter()
            .cloned()
            .chain([None, None])
            .collect(),
        doc: None,
        source_path: format!("{case_dir}/{case_name}.terl"),
        interface_path: format!("{case_dir}/{case_name}.terli"),
        summary_path: format!("std/summaries/{case_path}.typi"),
        test_path: format!("{case_dir}/{case_name}Test.terl"),
        members: selected,
        ..module.clone()
    });
    module
}

fn empty_module(
    alias: &TsTypeAliasDeclaration,
    type_constraints: Vec<Option<String>>,
) -> DomModulePlan {
    let namespace = binding_namespace(&alias.namespace);
    let name = terlan_type_name(&alias.name);
    let path = format!("{namespace}.{name}");
    let directory = namespace_to_source_dir(namespace);
    DomModulePlan {
        object_type: true,
        constructible: false,
        callback_mixin: false,
        record_parameter: false,
        record_variants: Vec::new(),
        module_path: path.clone(),
        source_interface: alias.name.clone(),
        doc: alias.doc.clone(),
        type_name: name.clone(),
        type_params: alias.type_params.clone(),
        type_constraints,
        host_parents: Vec::new(),
        alias_target: None,
        source_path: format!("{directory}/{name}.terl"),
        interface_path: format!("{directory}/{name}.terli"),
        summary_path: format!("std/summaries/{path}.typi"),
        test_path: format!("{directory}/{name}Test.terl"),
        members: Vec::new(),
    }
}
