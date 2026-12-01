//! Preserves arguments that are valid in either branch of a dependent rest tuple.

use super::super::ts_parser_adapter::specialize_type_arguments;
use super::super::ts_type_mapping::TsMappedOptionality;
use super::*;

pub(super) fn record_property_alias(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(String, Vec<Option<String>>)> {
    let [shape, key] = alias.type_params.as_slice() else {
        return None;
    };
    let [Some(bound), Some(_)] = alias.type_constraints.as_slice() else {
        return None;
    };
    let field = record_property_field(alias, declarations, &mut BTreeSet::new())?;
    let shape_bound = map_ts_type_to_terlan(bound).terlan_type?;
    let field = serde_json::to_string(&field).ok()?;
    let projection = crate::support::js_binding_registry::RECORD_PROPERTY_AT;
    Some((
        format!("{projection}[{shape}, {key}, Atom[{field}]]"),
        vec![
            Some(shape_bound),
            Some(format!("std.js.StringKeys[{shape}]")),
        ],
    ))
}

fn record_property_field(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
    seen: &mut BTreeSet<String>,
) -> Option<String> {
    let ([shape, key], [Some(shape_bound), Some(key_bound)]) = (
        alias.type_params.as_slice(),
        alias.type_constraints.as_slice(),
    ) else {
        return None;
    };
    let record = TsTypeRef::Named(shape.clone());
    let key = TsTypeRef::Named(key.clone());
    if alias.imported
        || alias.type_defaults.iter().any(Option::is_some)
        || string_key_object(key_bound, declarations) != Some(&record)
    {
        return None;
    }
    let shape_bound = plain_alias_target(shape_bound, declarations)?;
    if let TsTypeRef::Generic { name, args } = &alias.ty {
        let [shape, route] = args.as_slice() else {
            return None;
        };
        if shape != &record || route != &key || !seen.insert(name.clone()) {
            return None;
        }
        let TsDeclaration::TypeAlias(target) = declarations.get(name)? else {
            return None;
        };
        let [Some(target_bound), Some(_)] = target.type_constraints.as_slice() else {
            return None;
        };
        if plain_alias_target(target_bound, declarations)? != shape_bound {
            return None;
        }
        return record_property_field(target, declarations, seen);
    }
    let application = KeyApplication {
        record: &record,
        key: &key,
        record_bound: Some(shape_bound),
        declarations,
    };
    let (field, RecordFieldBound::RecordProperty) =
        application.projected_record_field(&alias.ty)?
    else {
        return None;
    };
    let entry = match shape_bound {
        TsTypeRef::StringRecord(entry) => entry.as_ref(),
        TsTypeRef::Generic { name, args } if name == "std.js.Record" => {
            let [entry] = args.as_slice() else {
                return None;
            };
            entry
        }
        _ => return None,
    };
    // A checked entry bound guarantees that a present value satisfies the
    // inner conditional. Only absence can select the empty dictionary branch.
    let entry = plain_alias_target(entry, declarations)?;
    let present = if let Some(fields) = entry.record_fields() {
        fields.iter().any(|candidate| {
            candidate.string_name() == Some(field.as_str()) && candidate.ty.is_string_record_bound()
        })
    } else if let TsTypeRef::Named(name) = entry {
        matches!(declarations.get(name), Some(TsDeclaration::Interface(entry))
            if entry.type_params.is_empty() && entry.parents.is_empty()
                && entry.members.iter().any(|member| matches!(member,
                    TsInterfaceMember::Property(property)
                        if property.name == field && property.computed_key.is_none()
                            && property.ty.is_string_record_bound())))
    } else {
        false
    };
    present.then_some(field)
}

fn plain_alias_target<'a>(
    mut ty: &'a TsTypeRef,
    declarations: &'a BTreeMap<String, &TsDeclaration>,
) -> Option<&'a TsTypeRef> {
    let mut visited = BTreeSet::new();
    while let TsTypeRef::Named(name) = ty {
        let Some(TsDeclaration::TypeAlias(alias)) = declarations.get(name) else {
            break;
        };
        if !alias.type_params.is_empty() || alias.imported || !visited.insert(name) {
            return None;
        }
        ty = &alias.ty;
    }
    Some(ty)
}

pub(super) fn map(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method
        || method.explicit_this
        || method.optional
        || method.type_defaults.iter().any(Option::is_some)
    {
        return None;
    }
    let ([key], [Some(key_constraint)], [key_argument, rest]) = (
        method.type_params.as_slice(),
        method.type_constraints.as_slice(),
        method.params.as_slice(),
    ) else {
        return None;
    };
    let record = string_key_object(key_constraint, declarations)?;
    let TsTypeRef::Named(shape) = record else {
        return None;
    };
    let position = interface
        .type_params
        .iter()
        .position(|parameter| parameter == shape)?;
    if key_argument.optional
        || key_argument.rest
        || !rest.rest
        || interface.type_params.contains(key)
        || !matches!(&key_argument.ty, TsTypeRef::Named(name) if name == key)
    {
        return None;
    }
    let application = KeyApplication {
        record,
        key: &key_argument.ty,
        record_bound: interface.type_constraints.get(position)?.as_ref(),
        declarations,
    };
    let rest = application.expand(&rest.ty)?;
    let mut tuple = shared_tuple(&rest)?;
    let trailing_optional = tuple.iter().skip(1).all(|argument| argument.optional);
    let required = tuple.first_mut()?;
    let (field, field_bound) = application.projected_record_field(&required.ty)?;
    let omittable = trailing_optional && permits_empty_record(&rest, &required.ty, declarations);

    let mut occupied = interface
        .type_params
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    occupied.insert(key.clone());
    let entry = record_narrowing::fresh_name("TEntry", |name| !occupied.contains(name));
    occupied.insert(entry.clone());
    let value = record_narrowing::fresh_name("TValue", |name| !occupied.contains(name));
    required.ty = TsTypeRef::Named(value.clone());
    required.optional = false;

    let mut signature = method.clone();
    signature.type_constraints[0] = None;
    signature.params.truncate(1);
    for (index, argument) in tuple.into_iter().enumerate() {
        signature.params.push(TsParameterDeclaration {
            name: argument
                .label
                .unwrap_or_else(|| format!("argument_{}", index + 1)),
            ty: argument.ty,
            optional: argument.optional,
            rest: false,
        });
    }
    let mut plan = map_method(
        &interface.name,
        receiver,
        &signature,
        false,
        &mut Vec::new(),
    )?;
    plan.type_params.extend([entry.clone(), value.clone()]);
    plan.type_constraints.extend([None, None]);
    plan.field_projections.extend([
        FieldProjection {
            kind: RecordFieldBound::Required,
            shape: shape.clone(),
            shape_bound: None,
            key: FieldKey::Parameter(key.clone()),
            value: entry.clone(),
        },
        FieldProjection {
            kind: field_bound,
            shape: entry,
            shape_bound: None,
            key: FieldKey::Literal(field),
            value: value.clone(),
        },
    ]);
    plan.string_key_bounds.push([shape.clone(), key.clone()]);
    plan.record_bounds.push(value.clone());
    plan.raw_value_bounds.push(value.clone());
    plan.omittable_record = omittable.then_some(value);
    plan.partial = true;
    Some(plan)
}

/// Matches a tuple whose optional branch is selected by the absence of required keys.
fn permits_empty_record(
    rest: &TsTypeRef,
    record: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> bool {
    let TsTypeRef::Conditional(test) = rest else {
        return false;
    };
    let TsTypeRef::Tuple(omitted) = &test.then_type else {
        return false;
    };
    let TsTypeRef::Generic { name, args } = &test.check else {
        return false;
    };
    let Some(TsDeclaration::TypeAlias(alias)) = declarations.get(name) else {
        return false;
    };
    let ([argument], [parameter], [Some(bound)]) = (
        args.as_slice(),
        alias.type_params.as_slice(),
        alias.type_constraints.as_slice(),
    ) else {
        return false;
    };
    test.constraint == TsTypeRef::Never
        && test.distribute_over.is_none()
        && argument == record
        && bound.is_string_record_bound()
        && omitted.iter().all(|parameter| parameter.optional)
        && is_required_key_query(&alias.ty, parameter)
}

fn is_required_key_query(ty: &TsTypeRef, parameter: &str) -> bool {
    let TsTypeRef::Conditional(index_signature) = ty else {
        return false;
    };
    let TsTypeRef::Indexed { object, index } = &index_signature.else_type else {
        return false;
    };
    let TsTypeRef::MappedRecord {
        key,
        keys,
        remap: None,
        value,
        optionality: TsMappedOptionality::Remove,
        ..
    } = object.as_ref()
    else {
        return false;
    };
    let TsTypeRef::Conditional(field) = value.as_ref() else {
        return false;
    };
    let TsTypeRef::Pick {
        object: picked,
        keys: picked_key,
    } = &field.constraint
    else {
        return false;
    };
    let record = TsTypeRef::Named(parameter.into());
    let key_type = TsTypeRef::Named(key.clone());
    let all_keys = TsTypeRef::KeyOf(Box::new(record.clone()));
    index_signature.check == TsTypeRef::Primitive(TsPrimitiveType::String)
        && index_signature.constraint == all_keys
        && index_signature.then_type == TsTypeRef::Never
        && index_signature.distribute_over.is_none()
        && keys.as_ref() == &all_keys
        && index.as_ref() == &all_keys
        && empty_key_record(&field.check)
        && picked.as_ref() == &record
        && picked_key.as_ref() == &key_type
        && field.then_type == TsTypeRef::Never
        && field.else_type == key_type
        && field.distribute_over.is_none()
}

fn empty_key_record(ty: &TsTypeRef) -> bool {
    ty.record_fields().is_some_and(<[_]>::is_empty)
        || matches!(ty, TsTypeRef::KeyedRecord { keys, .. } if keys.as_ref() == &TsTypeRef::Never)
}

struct KeyApplication<'a> {
    record: &'a TsTypeRef,
    key: &'a TsTypeRef,
    record_bound: Option<&'a TsTypeRef>,
    declarations: &'a BTreeMap<String, &'a TsDeclaration>,
}

impl KeyApplication<'_> {
    fn expand(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let TsTypeRef::Generic { name, args } = ty else {
            return Some(ty.clone());
        };
        let TsDeclaration::TypeAlias(alias) = self.declarations.get(name)? else {
            return None;
        };
        if args.len() != alias.type_params.len() || !matches!(&alias.ty, TsTypeRef::Conditional(_))
        {
            return None;
        }
        for (argument, bound) in args.iter().zip(&alias.type_constraints) {
            let Some(bound) = bound else { continue };
            let mut bound = bound.clone();
            specialize_type_arguments(&mut bound, &alias.type_params, args);
            let established = (argument == self.record && self.record_bound == Some(&bound))
                || (argument == self.key
                    && string_key_object(&bound, self.declarations) == Some(self.record));
            if !established {
                return None;
            }
        }
        let mut body = alias.ty.clone();
        specialize_type_arguments(&mut body, &alias.type_params, args);
        Some(body)
    }

    fn projected_record_field(&self, ty: &TsTypeRef) -> Option<(String, RecordFieldBound)> {
        let TsTypeRef::Conditional(conditional) = self.expand(ty)? else {
            return None;
        };
        let TsTypeRef::Indexed { object, index } = &conditional.check else {
            return None;
        };
        if conditional.distribute_over.is_some()
            || object.as_ref() != self.record
            || index.as_ref() != self.key
        {
            return None;
        }
        let [field] = conditional.constraint.record_fields()? else {
            return None;
        };
        let TsTypeRef::Infer { name, bound: None } = &field.ty else {
            return None;
        };
        let inferred = TsTypeRef::Named(name.clone());
        let TsTypeRef::Conditional(test) = &conditional.then_type else {
            return None;
        };
        if test.check != inferred
            || test.then_type != inferred
            || !test.constraint.is_string_record_bound()
        {
            return None;
        }
        // An absent field has the dictionary fallback only when both false
        // branches declare it. Other projections still require the field.
        let bound = if field.optional
            && empty_string_dictionary(&conditional.else_type)
            && empty_string_dictionary(&test.else_type)
        {
            RecordFieldBound::RecordProperty
        } else {
            RecordFieldBound::Required
        };
        Some((field.string_name()?.to_owned(), bound))
    }
}

fn empty_string_dictionary(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::StringRecord(value) => value.as_ref() == &TsTypeRef::Never,
        TsTypeRef::Generic { name, args } => name == "std.js.Record" && args == &[TsTypeRef::Never],
        _ => false,
    }
}

fn shared_tuple(ty: &TsTypeRef) -> Option<Vec<TsTupleElement>> {
    let TsTypeRef::Conditional(conditional) = ty else {
        return None;
    };
    if conditional.distribute_over.is_some() {
        return None;
    }
    let (TsTypeRef::Tuple(left), TsTypeRef::Tuple(right)) =
        (&conditional.then_type, &conditional.else_type)
    else {
        return None;
    };
    if left.len() != right.len() || left.is_empty() {
        return None;
    }
    left.iter()
        .zip(right)
        .map(|(left, right)| {
            if left.rest || right.rest || left.ty != right.ty || left.label != right.label {
                return None;
            }
            Some(TsTupleElement {
                optional: left.optional && right.optional,
                ..left.clone()
            })
        })
        .collect()
}
