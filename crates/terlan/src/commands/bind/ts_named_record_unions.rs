//! Recovers common fields and disjoint literal domains through named union arms.

use super::*;
use crate::commands::bind::ts_parser_adapter::{combine_union_types, specialize_type_arguments};
use crate::commands::bind::ts_type_mapping::TsRecordField;
use crate::support::js_binding_registry::{BindingLiteral, BindingTypeCheck};

type Declarations<'a> = BTreeMap<String, &'a TsDeclaration>;

pub(super) fn project_exclusive(
    alias: &TsTypeAliasDeclaration,
    module_path: &str,
    declarations: &Declarations<'_>,
    members: &mut Vec<DomMemberPlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) {
    let ty = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
    let Some(cases) = ty.exclusive_record_cases() else {
        return;
    };
    for field in cases[0].0 {
        let Some(name) = field.string_name() else {
            continue;
        };
        if let Some(common) = cases
            .iter()
            .map(|(fields, _)| find_field(fields, name))
            .collect::<Option<Vec<_>>>()
        {
            // These inline fields have already been normalized as host
            // properties. Use the ordinary property result mapping.
            add_common_getter(
                alias,
                module_path,
                &common,
                declarations,
                Some,
                members,
                skipped,
            );
        }
    }
}

pub(super) fn project(
    alias: &TsTypeAliasDeclaration,
    module_path: &str,
    declarations: &Declarations<'_>,
    members: &mut Vec<DomMemberPlan>,
) {
    let TsTypeRef::Union(arms) = &alias.ty else {
        return;
    };
    if arms.len() < 2 || arms.iter().any(|arm| reference(arm).is_none()) {
        return;
    }
    let Some(records) = arms
        .iter()
        .map(|arm| record_shapes(arm, declarations, &mut BTreeSet::new()))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let leaves = records.iter().flatten().collect::<Vec<_>>();
    let Some(first) = leaves.first() else {
        return;
    };

    let mut guards = vec![None; arms.len()];
    for field in *first {
        let common = leaves
            .iter()
            .map(|fields| find_field(fields, &field.name))
            .collect::<Option<Vec<_>>>();
        let Some(common) = common else {
            continue;
        };
        if !common.iter().any(|field| field.optional) {
            prove_disjoint_domains(&field.name, &records, declarations, &mut guards);
        }
        add_common_getter(
            alias,
            module_path,
            &common,
            declarations,
            |ty| record_variants::discriminated_getter_type(&ty, declarations, &alias.type_params),
            members,
            &mut Vec::new(),
        );
    }

    let mut names = record_narrowing::member_names(members);
    for (arm, guard) in arms.iter().zip(guards) {
        let Some(guard) = guard else {
            continue;
        };
        let Some(result) = map_ts_type_to_terlan(arm).terlan_type else {
            continue;
        };
        let (path, _) = reference(arm).expect("named union arm");
        let label = path.rsplit('.').next().unwrap_or(path);
        let base = source_name_to_terlan_identifier(&format!("as_{label}"));
        let operation = record_narrowing::fresh_name(&base, |name| !names.contains(name));
        names.insert(operation.clone());
        members.push(record_narrowing::narrowing_method(
            operation,
            &result,
            format!("Returns the original record when it belongs to `{label}`."),
            vec![guard],
        ));
    }
}

fn prove_disjoint_domains(
    key: &str,
    records: &[Vec<Vec<TsRecordField>>],
    declarations: &Declarations<'_>,
    guards: &mut [Option<BindingFieldCheck>],
) {
    if guards.iter().all(Option::is_some) {
        return;
    }
    let Some(domains) = records
        .iter()
        .map(|leaves| {
            let values = leaves
                .iter()
                .map(|fields| {
                    let field = find_field(fields, key)?;
                    finite_literals(&field.ty, declarations, &mut BTreeSet::new())
                })
                .collect::<Option<Vec<_>>>()?;
            Some(distinct_literals(values.into_iter().flatten()))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };

    for (index, (domain, guard)) in domains.iter().zip(guards).enumerate() {
        let overlaps = domains.iter().enumerate().any(|(other, values)| {
            other != index && values.iter().any(|value| domain.contains(value))
        });
        if guard.is_none() && !overlaps && !domain.is_empty() {
            let check = match domain.as_slice() {
                [value] => BindingTypeCheck::Literal(value.clone()),
                values => BindingTypeCheck::Union(
                    values
                        .iter()
                        .cloned()
                        .map(BindingTypeCheck::Literal)
                        .collect(),
                ),
            };
            *guard = Some(BindingFieldCheck {
                key: key.into(),
                optional: false,
                check,
            });
        }
    }
}

fn add_common_getter(
    alias: &TsTypeAliasDeclaration,
    module_path: &str,
    fields: &[&TsRecordField],
    declarations: &Declarations<'_>,
    project_type: impl FnOnce(TsTypeRef) -> Option<TsTypeRef>,
    members: &mut Vec<DomMemberPlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) {
    let Some(first) = fields.first() else {
        return;
    };
    if members.iter().any(|member| matches!(member, DomMemberPlan::Property(property) if property.js_name == first.name)) {
        return;
    }
    let ty = combine_union_types(fields.iter().map(|field| field.ty.clone()).collect());
    if ty == TsTypeRef::Never {
        return;
    }
    let ty = project_literals(ty, declarations);
    let Some(ty) = project_type(ty) else {
        return;
    };
    let property = TsPropertyDeclaration {
        name: first.name.clone(),
        computed_key: None,
        doc: None,
        readonly: true,
        optional: fields.iter().any(|field| field.optional),
        ty,
    };
    if let Some(plan) = map_property(
        &alias.name,
        &alias.type_params,
        &TsTypeRef::Named(module_path.into()),
        &property,
        declarations,
        skipped,
    ) {
        members.push(DomMemberPlan::Property(plan));
    }
}

fn project_literals(ty: TsTypeRef, declarations: &Declarations<'_>) -> TsTypeRef {
    if let Some(values) = finite_literals(&ty, declarations, &mut BTreeSet::new()) {
        if values.contains(&BindingLiteral::Bool(true))
            && values.contains(&BindingLiteral::Bool(false))
            && values.len() == 2
        {
            return TsTypeRef::Primitive(TsPrimitiveType::Boolean);
        }
        if let Some(name) = exact_string_alias(&values, declarations) {
            return TsTypeRef::Named(name);
        }
    }
    if let TsTypeRef::Union(arms) = ty {
        return combine_union_types(
            arms.into_iter()
                .map(|arm| project_literals(arm, declarations))
                .collect(),
        );
    }
    ty
}

fn exact_string_alias(
    values: &[BindingLiteral],
    declarations: &Declarations<'_>,
) -> Option<String> {
    let strings = values
        .iter()
        .map(|value| match value {
            BindingLiteral::String(value) => Some(value.as_str()),
            _ => None,
        })
        .collect::<Option<BTreeSet<_>>>()?;
    declarations.iter().find_map(|(path, declaration)| {
        let TsDeclaration::TypeAlias(alias) = declaration else {
            return None;
        };
        (!alias.imported
            && alias.type_params.is_empty()
            && alias.ty.string_literals().as_ref() == Some(&strings))
        .then(|| path.clone())
    })
}

fn find_field<'a>(fields: &'a [TsRecordField], key: &str) -> Option<&'a TsRecordField> {
    let mut matching = fields.iter().filter(|field| field.name == key);
    let field = matching.next()?;
    matching.next().is_none().then_some(field)
}

fn distinct_literals(values: impl IntoIterator<Item = BindingLiteral>) -> Vec<BindingLiteral> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

fn reference(ty: &TsTypeRef) -> Option<(&str, &[TsTypeRef])> {
    match ty {
        TsTypeRef::Named(name) => Some((name, &[])),
        TsTypeRef::Generic { name, args } => Some((name, args)),
        _ => None,
    }
}

fn finite_literals(
    ty: &TsTypeRef,
    declarations: &Declarations<'_>,
    seen: &mut BTreeSet<String>,
) -> Option<Vec<BindingLiteral>> {
    if let Some(value) = record_variants::discriminant_literal(ty) {
        return Some(vec![value]);
    }
    if let TsTypeRef::Union(arms) = ty {
        return Some(distinct_literals(
            arms.iter()
                .map(|arm| finite_literals(arm, declarations, seen))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .flatten(),
        ));
    }
    let (name, arguments) = reference(ty)?;
    let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
        return None;
    };
    if alias.imported || alias.type_params.len() != arguments.len() || !seen.insert(name.into()) {
        return None;
    }
    let mut target = alias.ty.clone();
    specialize_type_arguments(&mut target, &alias.type_params, arguments);
    let result = finite_literals(&target, declarations, seen);
    seen.remove(name);
    result
}

fn record_shapes(
    ty: &TsTypeRef,
    declarations: &Declarations<'_>,
    seen: &mut BTreeSet<String>,
) -> Option<Vec<Vec<TsRecordField>>> {
    match ty {
        TsTypeRef::Record(fields)
        | TsTypeRef::HostRecord(fields)
        | TsTypeRef::ProjectedRecord(fields) => return Some(vec![fields.clone()]),
        TsTypeRef::Union(arms) if !arms.is_empty() => {
            return Some(
                arms.iter()
                    .map(|arm| record_shapes(arm, declarations, seen))
                    .collect::<Option<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect(),
            )
        }
        _ => {}
    }
    let (name, arguments) = reference(ty)?;
    if !seen.insert(name.into()) {
        return None;
    }
    let result = match declarations.get(name) {
        Some(TsDeclaration::TypeAlias(alias))
            if !alias.imported && alias.type_params.len() == arguments.len() =>
        {
            let mut target = alias.ty.clone();
            specialize_type_arguments(&mut target, &alias.type_params, arguments);
            record_shapes(&target, declarations, seen)
        }
        Some(TsDeclaration::Interface(interface))
            if interface.type_params.len() == arguments.len() =>
        {
            let fields = interface
                .members
                .iter()
                .filter_map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    let mut ty = property.ty.clone();
                    specialize_type_arguments(&mut ty, &interface.type_params, arguments);
                    Some(TsRecordField {
                        private_symbol: false,
                        name: property.name.clone(),
                        optional: property.optional,
                        readonly: property.readonly,
                        ty,
                    })
                })
                .collect();
            Some(vec![fields])
        }
        _ => None,
    };
    seen.remove(name);
    result
}
