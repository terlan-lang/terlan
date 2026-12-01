//! Maps rest parameters whose presence depends on an indexed record value.

use super::super::ts_parser_adapter::specialize_type_arguments;
use super::super::ts_type_mapping::TsConditionalType;
use super::*;

pub(super) fn map(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method || method.explicit_this || method.optional {
        return None;
    }
    let ([key], [Some(key_constraint)], [key_argument, payload]) = (
        method.type_params.as_slice(),
        method.type_constraints.as_slice(),
        method.params.as_slice(),
    ) else {
        return None;
    };
    if key_argument.optional
        || key_argument.rest
        || !payload.rest
        || !matches!(&key_argument.ty, TsTypeRef::Named(name) if name == key)
        || interface.type_params.contains(key)
        || method.type_defaults.iter().any(Option::is_some)
    {
        return None;
    }
    let record = string_key_object(key_constraint, declarations)?;
    let root = field_projection(
        &interface.type_params,
        &interface.type_constraints,
        record,
        declarations,
    )?;
    let selected = TsTypeRef::Indexed {
        object: Box::new(record.clone()),
        index: Box::new(key_argument.ty.clone()),
    };
    let mut projections = KeyedProjections {
        interface,
        declarations,
        key,
        selected,
        fields: vec![root.clone()],
        raw_results: Vec::new(),
    };
    let payload_type = projections.conditional_payload(&payload.ty)?;
    let mut result = method.return_type.clone();
    projections.project_result(&mut result)?;
    let value = projections.project_selected(&payload_type, "TPayload")?;
    if projections.fields.iter().any(|field| field.value == *key) {
        return None;
    }

    let mut signature = method.clone();
    signature.return_type = result;
    signature.type_constraints[0] = None;
    signature.params[1].rest = false;
    signature.params[1].ty = TsTypeRef::Named(value.clone());
    let mut supplied = map_method(
        &interface.name,
        receiver,
        &signature,
        false,
        &mut Vec::new(),
    )?;
    supplied.type_params.push(root.shape);
    supplied.type_constraints.push(root.shape_bound);
    for projection in &projections.fields {
        supplied.type_params.push(projection.value.clone());
        supplied.type_constraints.push(None);
    }
    supplied.field_projections = projections.fields;
    supplied.string_key_bounds.push([root.value, key.clone()]);
    supplied.raw_value_bounds = projections.raw_results;
    supplied.partial = true;
    supplied.payload_bound = Some(PayloadBound {
        value,
        omitted: false,
    });
    Some(supplied)
}

struct KeyedProjections<'a> {
    interface: &'a TsInterfaceDeclaration,
    declarations: &'a BTreeMap<String, &'a TsDeclaration>,
    key: &'a str,
    selected: TsTypeRef,
    fields: Vec<FieldProjection>,
    raw_results: Vec<String>,
}

impl KeyedProjections<'_> {
    fn project_result(&mut self, ty: &mut TsTypeRef) -> Option<()> {
        if *ty == self.selected || conditional_field_shape(ty) {
            if let Some(value) = self.project_selected(ty, "TOutput") {
                if !self.raw_results.contains(&value) {
                    self.raw_results.push(value.clone());
                }
                *ty = TsTypeRef::Named(value);
                return Some(());
            }
        }
        if matches!(ty, TsTypeRef::Indexed { .. }) {
            let value =
                project_indexed_type(self.interface, ty, self.declarations, &mut self.fields)?;
            *ty = TsTypeRef::Named(value);
            return Some(());
        }
        let mut valid = true;
        ty.for_each_child_mut(|element| valid &= self.project_result(element).is_some());
        valid.then_some(())
    }

    fn conditional_payload(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let conditional = self.conditional(ty, true)?;
        if conditional.distribute_over.is_some()
            || !(conditional.check == TsTypeRef::Undefined
                || matches!(&conditional.check, TsTypeRef::Named(name) if name == "std.js.Undefined"))
        {
            return None;
        }
        let payload = conditional.constraint;
        (single_payload(&conditional.then_type, &payload, true)
            && single_payload(&conditional.else_type, &payload, false))
        .then_some(payload)
    }

    fn conditional(&self, ty: &TsTypeRef, allow_unbounded: bool) -> Option<TsConditionalType> {
        let mut resolved = ty.clone();
        if let TsTypeRef::Generic { name, args } = ty {
            let TsDeclaration::TypeAlias(alias) = self.declarations.get(name)? else {
                return None;
            };
            if !matches!(&alias.ty, TsTypeRef::Conditional(_)) {
                return None;
            }
            match (
                args.as_slice(),
                alias.type_params.as_slice(),
                alias.type_constraints.as_slice(),
            ) {
                ([_], [_], [None]) if allow_unbounded => {}
                ([record, key], [record_param, _], [Some(record_bound), Some(key_bound)]) => {
                    let TsTypeRef::Indexed { object, index } = &self.selected else {
                        return None;
                    };
                    if record != object.as_ref()
                        || key != index.as_ref()
                        || !(matches!(record_bound, TsTypeRef::Object | TsTypeRef::ObjectBound)
                            || matches!(record_bound, TsTypeRef::Named(name) if name == "std.js.Object"))
                        || !matches!(string_key_object(key_bound, self.declarations), Some(TsTypeRef::Named(name)) if name == record_param)
                    {
                        return None;
                    }
                }
                _ => return None,
            }
            resolved = alias.ty.clone();
            specialize_type_arguments(&mut resolved, &alias.type_params, args);
        }
        let TsTypeRef::Conditional(conditional) = resolved else {
            return None;
        };
        Some(*conditional)
    }

    fn project_selected(&mut self, ty: &TsTypeRef, prefix: &str) -> Option<String> {
        let record = self.fields.first()?.value.clone();
        let key = FieldKey::Parameter(self.key.into());
        if *ty == self.selected {
            return Some(self.add(&record, key, prefix));
        }
        let conditional = self.conditional(ty, false)?;
        let TsTypeRef::Indexed { object, index } = &conditional.then_type else {
            return None;
        };
        let TsTypeRef::StringLiteral(field) = index.as_ref() else {
            return None;
        };
        if conditional.distribute_over.is_some()
            || conditional.check != self.selected
            || object.as_ref() != &self.selected
            || !is_unknown(&conditional.else_type)
        {
            return None;
        }
        let guard_fields = required_unknown_fields(&conditional.constraint, self.declarations)?;
        if !guard_fields.contains(&field.as_str()) {
            return None;
        }

        let entry = self.add(&record, key, "TEntry");
        let required = guard_fields
            .into_iter()
            .filter(|required| *required != field)
            .map(str::to_owned)
            .collect();
        let selected = field.clone();
        Some(self.add(&entry, FieldKey::Conditional { selected, required }, prefix))
    }

    fn add(&mut self, shape: &str, key: FieldKey, prefix: &str) -> String {
        if let Some(projection) = self
            .fields
            .iter()
            .find(|field| field.shape == shape && field.key == key)
        {
            return projection.value.clone();
        }
        let value = record_narrowing::fresh_name(prefix, |name| {
            name != self.key
                && !self
                    .interface
                    .type_params
                    .iter()
                    .any(|parameter| parameter == name)
                && !self
                    .fields
                    .iter()
                    .any(|projection| projection.value == name)
        });
        let kind = if matches!(key, FieldKey::Conditional { .. }) {
            RecordFieldBound::Conditional
        } else {
            RecordFieldBound::Required
        };
        self.fields.push(FieldProjection {
            kind,
            shape: shape.into(),
            shape_bound: None,
            key,
            value: value.clone(),
        });
        value
    }
}

fn conditional_field_shape(ty: &TsTypeRef) -> bool {
    matches!(ty, TsTypeRef::Conditional(_) | TsTypeRef::Generic { .. })
}

fn required_unknown_fields<'a>(
    ty: &'a TsTypeRef,
    declarations: &'a BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<&'a str>> {
    match ty {
        TsTypeRef::Record(fields)
        | TsTypeRef::HostRecord(fields)
        | TsTypeRef::ProjectedRecord(fields) => fields
            .iter()
            .map(|field| {
                if field.optional || !is_unknown(&field.ty) {
                    return None;
                }
                field.string_name()
            })
            .collect(),
        TsTypeRef::Named(name) => {
            let TsDeclaration::Interface(guard) = declarations.get(name)? else {
                return None;
            };
            if !guard.structural_record
                || !guard.parents.is_empty()
                || !guard.type_params.is_empty()
            {
                return None;
            }
            guard
                .members
                .iter()
                .map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    (!property.optional
                        && property.computed_key.is_none()
                        && is_unknown(&property.ty))
                    .then_some(property.name.as_str())
                })
                .collect()
        }
        _ => None,
    }
}

fn is_unknown(ty: &TsTypeRef) -> bool {
    *ty == TsTypeRef::Unknown || matches!(ty, TsTypeRef::Named(name) if name == "std.js.Unknown")
}

fn single_payload(ty: &TsTypeRef, payload: &TsTypeRef, optional: bool) -> bool {
    matches!(ty, TsTypeRef::Tuple(items)
        if matches!(items.as_slice(), [argument]
            if !argument.rest && argument.optional == optional && argument.ty == *payload))
}
