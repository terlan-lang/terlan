//! Checked construction and mutation of application-owned TypeScript data records.

use std::collections::BTreeSet;

use super::ts_dom_module_mapping::{
    DomMemberPlan, DomModulePlan, DomPropertyPlan, PropertyProjection,
};
use crate::support::js_binding_registry::BindingShape;
use serde_json::{json, Value};

pub(super) struct RecordOperation {
    name: String,
    receiver: Option<String>,
    type_parameters: Vec<String>,
    object_bounds: Vec<String>,
    record_bounds: Vec<String>,
    string_key_bound: Option<[String; 2]>,
    fields: Vec<DomPropertyPlan>,
    result: String,
    omit_absent_fields: bool,
    partial: bool,
    shape: Option<BindingShape>,
}

/// Getter-only DOM contracts stay unchanged. Direct declaration bindings gain
/// setters for supported writable fields and constructors for complete records.
pub(super) fn operations(module: &DomModulePlan) -> Vec<RecordOperation> {
    let forwards_record = module.alias_target.is_none()
        || module.record_parameter
        || module.constructible
        || !module.record_variants.is_empty();
    let mut names = module
        .members
        .iter()
        .map(|member| match member {
            DomMemberPlan::Property(property) => property.terlan_name.clone(),
            DomMemberPlan::Method(method) => method.terlan_name.clone(),
        })
        .collect::<BTreeSet<_>>();
    let reference = format!("{}{}", module.type_name, generics(&module.type_params));
    let type_parameters = module
        .type_params
        .iter()
        .enumerate()
        .map(
            |(index, name)| match module.type_constraints.get(index).and_then(Option::as_ref) {
                Some(bound) => format!("{name} => {bound}"),
                None => name.clone(),
            },
        )
        .collect::<Vec<_>>();
    let properties = module
        .members
        .iter()
        .filter_map(|member| match member {
            DomMemberPlan::Property(property) => Some(property),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut operations = Vec::new();
    if module.constructible {
        operations.push(RecordOperation {
            name: unique("construct", &mut names),
            receiver: None,
            type_parameters: type_parameters.clone(),
            object_bounds: Vec::new(),
            record_bounds: Vec::new(),
            string_key_bound: None,
            fields: properties
                .iter()
                .map(|property| (*property).clone())
                .collect(),
            result: reference.clone(),
            omit_absent_fields: false,
            partial: false,
            shape: None,
        });
    }
    operations.extend(
        module
            .record_variants
            .iter()
            .map(|variant| RecordOperation {
                name: unique(&variant.name, &mut names),
                receiver: None,
                type_parameters: type_parameters.clone(),
                object_bounds: variant.object_bounds.clone(),
                record_bounds: variant.record_bounds.clone(),
                string_key_bound: None,
                fields: variant.fields.clone(),
                result: reference.clone(),
                omit_absent_fields: true,
                partial: variant.partial,
                shape: variant.shape.clone(),
            }),
    );
    for property in properties {
        if !property.readonly && property.write_supported {
            let mut field = property.clone();
            let string_key_bound = property
                .terlan_type
                .strip_prefix("std.js.StringKeys[")
                .and_then(|ty| ty.strip_suffix(']'))
                .map(|shape| {
                    let mut key = "TKey".to_owned();
                    while module.type_params.contains(&key) {
                        key.push('_');
                    }
                    field.terlan_type.clone_from(&key);
                    [shape.to_owned(), key]
                });
            if !forwards_record && string_key_bound.is_none() && property.field_projection.is_none()
            {
                continue;
            }
            let type_parameters = string_key_bound
                .iter()
                .map(|[_, key]| key.clone())
                .collect();
            operations.push(RecordOperation {
                name: unique(&format!("set_{}", property.terlan_name), &mut names),
                receiver: Some(reference.clone()),
                type_parameters,
                object_bounds: Vec::new(),
                record_bounds: Vec::new(),
                string_key_bound,
                fields: vec![field],
                result: "std.core.Unit.Unit".into(),
                omit_absent_fields: false,
                partial: false,
                shape: None,
            });
        }
    }
    operations
}

impl RecordOperation {
    fn projection(&self) -> Option<&PropertyProjection> {
        self.receiver.as_ref()?;
        self.fields.first()?.field_projection.as_ref()
    }

    fn render_generics(&self, generics: &[String]) -> String {
        if let Some(projection) = self.projection() {
            return projection.render_generics(generics);
        }
        let mut bounds = self
            .object_bounds
            .iter()
            // The checker admits std.js.Record[V] as ObjectLike for every V.
            // A specialized alias has no binder for this proven constraint.
            // Keep the original bound on the operation for the manifest.
            .filter(|ty| {
                !matches!(
                    crate::terlan_typeck::core_type_from_text(ty),
                    Some(crate::terlan_typeck::CoreType::Apply { constructor, args })
                        if matches!(constructor.as_str(), "std.js.Record" | "std.js.Record.Record")
                            && args.len() == 1
                )
            })
            .map(|ty| format!("std.js.Record.ObjectLike[{ty}]"))
            .collect::<Vec<_>>();
        for ty in &self.record_bounds {
            bounds.push(format!("std.js.Record.StringKeyed[{ty}]"));
            bounds.push(format!("std.js.Record.RawValue[{ty}]"));
        }
        if let Some([shape, key]) = &self.string_key_bound {
            bounds.push(format!("std.js.Record.StringKey[{shape}, {key}]"));
        }
        crate::terlan_hir::render_callable_type_params(&bounds, generics)
    }

    fn arguments(&self) -> Vec<(String, String)> {
        if let Some(receiver) = &self.receiver {
            vec![
                ("receiver".into(), receiver.clone()),
                ("value".into(), self.fields[0].terlan_type.clone()),
            ]
        } else {
            self.fields
                .iter()
                .map(|field| (field.terlan_name.clone(), field.terlan_type.clone()))
                .collect()
        }
    }

    pub(super) fn source(&self) -> String {
        let arguments = self.arguments();
        let parameters = arguments
            .iter()
            .skip(usize::from(self.receiver.is_some()))
            .map(|(name, ty)| format!("{name}: {ty}"))
            .collect::<Vec<_>>()
            .join(", ");
        let receiver = self
            .receiver
            .as_ref()
            .map(|ty| format!("(receiver: {ty}) "))
            .unwrap_or_default();
        let type_parameters = self.projection().map_or_else(
            || self.render_generics(&self.type_parameters),
            |projection| projection.render_generics(&projection.generic_declarations()),
        );
        format!(
            "@compiler.intrinsic\npub {receiver}{}{}({parameters}): {}.\n",
            self.name, type_parameters, self.result
        )
    }

    pub(super) fn manifest(&self) -> Value {
        let mut manifest = json!({
            "name": self.name,
            "js_name": self.fields.first().map(|field| field.js_name.as_str()).unwrap_or(""),
            "kind": if self.receiver.is_some() { "setter" } else { "record" },
            "arity": self.fields.len() + usize::from(self.receiver.is_some()),
            "return_type": self.result,
            "js_names": self.fields.iter().map(|field| &field.js_name).collect::<Vec<_>>(),
            "parameters": self.fields.iter().map(|field| {
                let optional = self.omit_absent_fields && field.optional;
                let ty = if optional {
                    field.terlan_type.strip_prefix("Option[")
                        .or_else(|| field.terlan_type.strip_prefix("std.core.Option["))
                        .or_else(|| field.terlan_type.strip_prefix("std.core.Option.Option["))
                        .and_then(|ty| ty.strip_suffix(']'))
                        .expect("optional record fields have an Option type")
                } else {
                    &field.terlan_type
                };
                json!({
                    "optional": optional,
                    "undefined_only": field.optional || field.undefined_only,
                    "type": ty,
                })
            }).collect::<Vec<_>>(),
        });
        if self.partial {
            manifest["partial"] = json!(true);
        }
        if !self.object_bounds.is_empty() {
            manifest["object_bounds"] = json!(self.object_bounds);
        }
        if !self.record_bounds.is_empty() {
            manifest["record_bounds"] = json!(self.record_bounds);
        }
        if let Some(projection) = self.projection() {
            manifest["type_parameters"] = json!(projection.type_parameters());
        }
        if let Some(shape) = &self.shape {
            manifest["kind"] = json!("shape_construct");
            manifest["js_name"] = json!("");
            manifest["js_names"] = json!([]);
            manifest["shape"] = json!(shape);
        }
        manifest
    }

    pub(super) fn signature_test(&self, module: &DomModulePlan) -> String {
        let arguments = self.arguments();
        let parameters = arguments
            .iter()
            .map(|(name, ty)| format!("{name}: {ty}"))
            .collect::<Vec<_>>()
            .join(", ");
        let values = arguments
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let mut type_parameters = Vec::new();
        if self.string_key_bound.is_some() {
            type_parameters.extend_from_slice(&module.type_params);
        }
        if let Some(projection) = self.projection() {
            type_parameters.extend(
                module
                    .type_params
                    .iter()
                    .filter(|name| !projection.owners().any(|(owner, _)| *name == owner))
                    .cloned(),
            );
            type_parameters.extend(projection.generic_declarations());
        }
        type_parameters.extend_from_slice(&self.type_parameters);
        format!(
            "pub {}_typechecks{}({parameters}): {} ->\n    {}.{}{}({values}).\n",
            self.name,
            self.render_generics(&type_parameters),
            self.result,
            module.module_path,
            self.name,
            if self.object_bounds.is_empty() && self.record_bounds.is_empty() {
                String::new()
            } else {
                generics(&module.type_params)
            },
        )
    }
}

fn generics(parameters: &[String]) -> String {
    if parameters.is_empty() {
        String::new()
    } else {
        format!("[{}]", parameters.join(", "))
    }
}

fn unique(base: &str, names: &mut BTreeSet<String>) -> String {
    if names.insert(base.into()) {
        return base.into();
    }
    for suffix in 2.. {
        let candidate = format!("{base}_{suffix}");
        if names.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!()
}
