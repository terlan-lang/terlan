//! Projects the shared record in a conditional between open and finite key domains.

use super::super::super::ts_type_mapping::TsConditionalType;
use super::*;

struct ConditionalRecord<'a> {
    events: &'a str,
    tag: &'a str,
    carrier: &'a str,
    arguments: &'a [TsTypeRef],
    payload_position: usize,
}

fn conditional_record<'a>(
    condition: &'a TsConditionalType,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<ConditionalRecord<'a>> {
    if condition.check != TsTypeRef::Primitive(TsPrimitiveType::String)
        || condition.distribute_over.is_some()
    {
        return None;
    }
    let TsTypeRef::KeyOf(events) = &condition.constraint else {
        return None;
    };
    let TsTypeRef::Named(shape) = events.as_ref() else {
        return None;
    };
    let TsTypeRef::Indexed { object, index } = &condition.else_type else {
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
        || string_key_object(keys, declarations) != Some(events.as_ref())
        || string_key_object(index, declarations) != Some(events.as_ref())
    {
        return None;
    }
    let TsTypeRef::Intersection(parts) = value.as_ref() else {
        return None;
    };
    let [left, right] = parts.as_slice() else {
        return None;
    };
    let (name, arguments, tag) =
        [(left, right), (right, left)]
            .into_iter()
            .find_map(|(base, record)| {
                let TsTypeRef::Generic { name, args } = base else {
                    return None;
                };
                let [tag] = record.record_fields()? else {
                    return None;
                };
                (!tag.optional && matches!(&tag.ty, TsTypeRef::Named(name) if name == key))
                    .then(|| (name.as_str(), args.as_slice(), tag.string_name()))
            })?;
    let TsTypeRef::Generic {
        name: open,
        args: open_args,
    } = &condition.then_type
    else {
        return None;
    };
    if name != open || arguments.len() != open_args.len() {
        return None;
    }
    let indexed = TsTypeRef::Indexed {
        object: events.clone(),
        index: Box::new(TsTypeRef::Named(key.clone())),
    };
    let mut payload_position = None;
    for (position, (closed, open)) in arguments.iter().zip(open_args).enumerate() {
        if closed == &indexed && open_index_value(open, events) && payload_position.is_none() {
            payload_position = Some(position);
        } else if closed != open {
            return None;
        }
    }
    Some(ConditionalRecord {
        events: shape,
        tag: tag?,
        carrier: name,
        arguments,
        payload_position: payload_position?,
    })
}

fn open_index_value(ty: &TsTypeRef, events: &TsTypeRef) -> bool {
    let TsTypeRef::Conditional(condition) = ty else {
        return false;
    };
    let TsTypeRef::StringRecord(value) = &condition.constraint else {
        return false;
    };
    let TsTypeRef::Infer { name, bound: None } = value.as_ref() else {
        return false;
    };
    &condition.check == events
        && matches!(&condition.then_type, TsTypeRef::Named(result) if result == name)
        && matches!(&condition.else_type, TsTypeRef::Unknown)
}

pub(super) fn is_context(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    matches!(ty, TsTypeRef::Conditional(condition) if conditional_record(condition, declarations).is_some())
}

fn checked_bounds(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<Option<String>>> {
    alias.type_constraints.iter().map(|bound| {
        let Some(bound) = bound else { return Some(None) };
        if object_bound(bound) {
            return Some(Some("std.js.Object".into()));
        }
        let mut operand = bound;
        let mut seen = BTreeSet::new();
        while let TsTypeRef::Named(name) = operand {
            if !seen.insert(name) { return None; }
            let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else { return None };
            if !alias.type_params.is_empty() { return None; }
            operand = &alias.ty;
        }
        matches!(operand, TsTypeRef::Primitive(primitive) if *primitive != TsPrimitiveType::Void)
            .then(|| map_ts_type_to_terlan(bound).terlan_type)?
            .map(Some)
    }).collect()
}

pub(super) fn map(
    alias: &TsTypeAliasDeclaration,
    records: &mut RecordParameterModules<'_>,
) -> Option<DomModulePlan> {
    let (condition, callback) = match &alias.ty {
        TsTypeRef::Conditional(condition) => (condition, false),
        TsTypeRef::Callback { params, .. } | TsTypeRef::MethodCallback { params, .. } => {
            let [TsTypeRef::Conditional(condition)] = params.as_slice() else {
                return None;
            };
            (condition, true)
        }
        _ => return None,
    };
    let pattern = conditional_record(condition, records.declarations)?;
    let events_bound = alias
        .type_params
        .iter()
        .position(|parameter| parameter == pattern.events)?;
    if !object_bound(alias.type_constraints.get(events_bound)?.as_ref()?) {
        return None;
    }
    let bounds = checked_bounds(alias, records.declarations)?;
    let mut context = alias.clone();
    let callback_plan = if callback {
        let mut plan = empty_module(alias, bounds.clone());
        context.namespace = plan.module_path.clone();
        context.name = record_narrowing::fresh_name("Context", |name| {
            let path = format!("{}.{name}", context.namespace);
            !records.occupied.contains(&path) && !records.occupied.contains(&format!("{path}Test"))
        });
        context.doc = None;
        let mut ty = alias.ty.clone();
        let (TsTypeRef::Callback { params, .. } | TsTypeRef::MethodCallback { params, .. }) =
            &mut ty
        else {
            unreachable!("matched a callback");
        };
        params[0] = TsTypeRef::Generic {
            name: format!("{}.{}", context.namespace, context.name),
            args: alias
                .type_params
                .iter()
                .cloned()
                .map(TsTypeRef::Named)
                .collect(),
        };
        plan.alias_target = Some(map_ts_type_to_terlan(&ty).terlan_type?);
        plan.object_type = false;
        Some(plan)
    } else {
        None
    };
    let view = plan_context(&context, pattern, bounds, records)?;
    if let Some(plan) = callback_plan {
        records.occupied.extend([
            view.module_path.clone(),
            format!("{}Test", view.module_path),
        ]);
        records.modules.push(view);
        Some(plan)
    } else {
        Some(view)
    }
}

fn plan_context(
    context: &TsTypeAliasDeclaration,
    pattern: ConditionalRecord<'_>,
    type_constraints: Vec<Option<String>>,
    records: &mut RecordParameterModules<'_>,
) -> Option<DomModulePlan> {
    use super::super::super::ts_parser_adapter::specialize_type_arguments;
    let TsDeclaration::Interface(carrier) = records.declarations.get(pattern.carrier)? else {
        return None;
    };
    if carrier.type_params.len() != pattern.arguments.len() {
        return None;
    }
    let payload = view_parameter(context, "TPayload");
    let mut selected_arguments = pattern.arguments.to_vec();
    selected_arguments[pattern.payload_position] = TsTypeRef::Named(payload.clone());
    if !carrier.members.iter().any(|member| matches!(member, TsInterfaceMember::Property(property)
        if property.name == pattern.tag && property.ty == TsTypeRef::Primitive(TsPrimitiveType::String)
            && !property.optional))
    {
        return None;
    }
    let mut common = Vec::new();
    let mut selected = Vec::new();
    for member in &carrier.members {
        let TsInterfaceMember::Property(property) = member else {
            return None;
        };
        let mut property = property.clone();
        specialize_type_arguments(&mut property.ty, &carrier.type_params, &selected_arguments);
        let dependent = {
            let mut marked = property.ty.clone();
            specialize_type_arguments(
                &mut marked,
                std::slice::from_ref(&payload),
                &[TsTypeRef::Never],
            );
            marked != property.ty
        };
        property.readonly = true;
        let plan = DomMemberPlan::Property(
            map_indexed_property(
                &context.type_params,
                &context.type_constraints,
                &property,
                records.declarations,
            )
            .or_else(|| {
                map_property(
                    &context.name,
                    &context.type_params,
                    &TsTypeRef::Named(context.name.clone()),
                    &property,
                    records.declarations,
                    &mut Vec::new(),
                )
            })?,
        );
        if !dependent {
            common.push(plan.clone())
        }
        selected.push(plan);
    }
    Some(render_view(
        context,
        View {
            shape: pattern.events,
            tag_name: pattern.tag,
            parameter_key: view_parameter(context, "TKey"),
            payload,
            common,
            selected,
            type_constraints,
        },
        records,
    ))
}
