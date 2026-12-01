//! Lowers checked TypeScript indexed access aliases without erasing their key constraints.

use super::super::ts_parser_adapter::specialize_type_arguments;
use super::*;
use crate::support::js_binding_registry::{RECORD_INDEX, RECORD_INFER_REQUIRED, RECORD_KEY_OF};

pub(super) fn map(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<(String, Vec<Option<String>>)> {
    if alias.type_params.is_empty()
        || alias.type_defaults.iter().any(Option::is_some)
        || alias.type_constraints.iter().any(Option::is_none)
    {
        return None;
    }
    let mapper = IndexAlias {
        parameters: &alias.type_params,
        declarations,
    };
    let body = mapper.resolve_alias(&alias.ty)?;
    let target = match &body {
        TsTypeRef::Indexed { .. } => mapper.index(&body)?,
        TsTypeRef::KeyOf(record) => format!("{RECORD_KEY_OF}[{}]", mapper.index(record)?),
        TsTypeRef::Conditional(condition) => {
            let (name, checked) = mapper.required_property(condition)?;
            format!(
                "{RECORD_INFER_REQUIRED}[{checked}, Atom[{}]]",
                serde_json::to_string(name).ok()?
            )
        }
        _ => return None,
    };
    let constraints = alias
        .type_constraints
        .iter()
        .map(|bound| {
            let target = mapper.resolve_alias(bound.as_ref()?)?;
            let record = match target {
                TsTypeRef::KeyOf(record) | TsTypeRef::StringKeys(record) => {
                    mapper.record(&record)?
                }
                _ => {
                    let fields = target
                        .string_literals()?
                        .into_iter()
                        .map(|key| Some(format!("{}: Unit", serde_json::to_string(key).ok()?)))
                        .collect::<Option<Vec<_>>>()?;
                    format!("{{{}}}", fields.join(", "))
                }
            };
            Some(Some(format!("std.js.StringKeys[{record}]")))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((target, constraints))
}

struct IndexAlias<'a> {
    parameters: &'a [String],
    declarations: &'a BTreeMap<String, &'a TsDeclaration>,
}

impl IndexAlias<'_> {
    fn required_property<'a>(
        &self,
        condition: &'a super::super::ts_type_mapping::TsConditionalType,
    ) -> Option<(&'a str, String)> {
        let [field] = condition.constraint.record_fields()? else {
            return None;
        };
        let TsTypeRef::Infer { name, bound: None } = &field.ty else {
            return None;
        };
        if field.optional
            || condition.then_type != TsTypeRef::Named(name.clone())
            || condition.else_type != TsTypeRef::Never
        {
            return None;
        }
        let checked = self.resolve_alias(&condition.check)?;
        Some((field.string_name()?, self.index(&checked)?))
    }

    fn resolve_alias(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let mut ty = ty.clone();
        let mut seen = BTreeSet::new();
        loop {
            let (name, args) = match &ty {
                TsTypeRef::Named(name) => (name, &[][..]),
                TsTypeRef::Generic { name, args } => (name, args.as_slice()),
                _ => return Some(ty),
            };
            let Some(TsDeclaration::TypeAlias(alias)) = self.declarations.get(name) else {
                return Some(ty);
            };
            if !seen.insert(name.clone()) || alias.type_params.len() != args.len() {
                return None;
            }
            let mut target = alias.ty.clone();
            specialize_type_arguments(&mut target, &alias.type_params, args);
            ty = target;
        }
    }

    fn index(&self, ty: &TsTypeRef) -> Option<String> {
        let TsTypeRef::Indexed { object, index } = ty else {
            return None;
        };
        let TsTypeRef::Named(parameter) = index.as_ref() else {
            return None;
        };
        if !self.parameters.contains(parameter) {
            return None;
        }
        Some(format!(
            "{RECORD_INDEX}[{}, {parameter}]",
            self.record(object)?
        ))
    }

    fn record(&self, ty: &TsTypeRef) -> Option<String> {
        match ty {
            TsTypeRef::Indexed { .. } => self.index(ty),
            TsTypeRef::Named(name) if name.contains('.') => {
                let declaration = self.declarations.get(name)?;
                match declaration {
                    TsDeclaration::Interface(record) if record.type_params.is_empty()
                        && record.parents.is_empty()
                        && record.members.iter().all(|member| matches!(member,
                            TsInterfaceMember::Property(field) if field.computed_key.is_none()
                                && field.name.parse::<f64>().is_err()
                        )) => {}
                    TsDeclaration::TypeAlias(alias) if alias.type_params.is_empty()
                        && alias.ty.record_fields().is_some_and(|fields| fields.iter().all(|field|
                            field.string_name().is_some_and(|name| name.parse::<f64>().is_err()))) => {}
                    _ => return None,
                }
                map_ts_type_to_terlan(ty).terlan_type
            }
            _ => None,
        }
    }
}
