//! Resolves generated signatures against the actual generated type inventory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use super::super::ts_dom_module_mapping::DomSkippedDeclaration;
use super::super::ts_dom_module_mapping::MethodApplicationPlan;
use super::*;
use crate::support::js_binding_registry::MethodApplicationArgument;

/// Qualifies foreign types and refuses members that refer to unavailable types.
pub(super) fn qualify(mapping: &mut DomModuleMapping) {
    let owned = mapping
        .modules
        .iter()
        .map(|module| crate::terlan_hir::public_type_path(&module.module_path, &module.type_name))
        .collect::<BTreeSet<_>>();
    // Removing an unresolved alias can invalidate aliases that refer to it.
    loop {
        let types = inventory(mapping, &owned);
        let before = mapping.modules.len();
        mapping.modules.retain_mut(|module| {
            let Some(alias) = &module.alias_target else {
                return true;
            };
            let mut unknown = Vec::new();
            let qualified = qualify_type(alias, module, &[], &types, &mut unknown);
            let constraints = module
                .type_constraints
                .iter()
                .map(|bound| {
                    bound
                        .as_ref()
                        .map(|ty| qualify_type(ty, module, &[], &types, &mut unknown))
                })
                .collect();
            if unknown.is_empty() {
                module.alias_target = Some(qualified);
                module.type_constraints = constraints;
                return true;
            }
            mapping.skipped.push(DomSkippedDeclaration {
                source: module.module_path.clone(),
                reason: "ts_bindgen.unresolved_type_reference",
                detail: format!("alias references unavailable types {}", unknown.join(", ")),
            });
            false
        });
        if mapping.modules.len() == before {
            break;
        }
    }
    let types = inventory(mapping, &owned);
    for module in &mut mapping.modules {
        module.host_parents = std::mem::take(&mut module.host_parents)
            .into_iter()
            .filter_map(|parent| {
                let mut unavailable = Vec::new();
                let parent = qualify_type(&parent, module, &[], &types, &mut unavailable);
                unavailable.is_empty().then_some(parent)
            })
            .collect();
        let mut members = std::mem::take(&mut module.members);
        let original_count = members.len();
        members.retain_mut(|member| {
            let mut unknown = Vec::new();
            let (name, retained) = match member {
                DomMemberPlan::Property(property) => {
                    let mut parameters = Vec::new();
                    if let Some(projection) = &mut property.field_projection {
                        parameters = projection.type_parameters();
                        for field in &mut projection.fields {
                            if let Some(bound) = &mut field.shape_bound {
                                *bound =
                                    qualify_type(bound, module, &parameters, &types, &mut unknown);
                            }
                        }
                        for (_, bound) in &mut projection.type_bounds {
                            *bound = qualify_type(bound, module, &parameters, &types, &mut unknown);
                        }
                    }
                    property.terlan_type = qualify_type(
                        &property.terlan_type,
                        module,
                        &parameters,
                        &types,
                        &mut unknown,
                    );
                    (&property.js_name, unknown.is_empty())
                }
                DomMemberPlan::Method(method) => {
                    let retained = qualify_method(method, module, &types, &mut unknown);
                    (&method.js_name, retained)
                }
            };
            unknown.sort();
            unknown.dedup();
            for missing in &unknown {
                mapping.skipped.push(DomSkippedDeclaration {
                    source: format!("{}.{}", module.source_interface, name),
                    reason: "ts_bindgen.unresolved_type_reference",
                    detail: format!("member {name} references unavailable type {missing}"),
                });
            }
            retained
        });
        module.constructible &= members.len() == original_count;
        module.members = members;
        let mut variants = std::mem::take(&mut module.record_variants);
        variants.retain_mut(|variant| {
            let mut constructible = true;
            let shape = variant.shape.is_some();
            variant.fields.retain_mut(|field| {
                let mut unknown = Vec::new();
                field.terlan_type =
                    qualify_type(&field.terlan_type, module, &[], &types, &mut unknown);
                if unknown.is_empty() {
                    return true;
                }
                if shape {
                    for missing in unknown {
                        mapping.skipped.push(DomSkippedDeclaration {
                            source: format!("{}.{}", module.module_path, variant.name),
                            reason: "ts_bindgen.unresolved_type_reference",
                            detail: format!(
                                "constructor input {} references unavailable type {missing}",
                                field.terlan_name
                            ),
                        });
                    }
                }
                constructible &= field.optional && !shape;
                variant.partial = true;
                false
            });
            constructible
        });
        module.record_variants = variants;
        let mut names = BTreeMap::<String, usize>::new();
        let mut base_methods = BTreeMap::new();
        for member in &mut module.members {
            let eligible = match member {
                DomMemberPlan::Method(method)
                    if matches!(
                        method.call_kind,
                        super::super::ts_parser_adapter::TsCallKind::Method
                            | super::super::ts_parser_adapter::TsCallKind::Call
                    ) && method.fixed_key.is_none()
                        && method.application.is_none() =>
                {
                    Some((
                        method.call_kind,
                        method.js_name.clone(),
                        method.params.len(),
                        method.explicit_receiver.clone(),
                    ))
                }
                _ => None,
            };
            let name = match member {
                DomMemberPlan::Property(property) => &mut property.terlan_name,
                DomMemberPlan::Method(method) => &mut method.terlan_name,
            };
            let count = names.entry(name.clone()).or_default();
            *count += 1;
            if *count > 1 {
                let unique = format!("{name}_overload_{count}");
                if eligible.is_some() && base_methods.get(name) == eligible.as_ref() {
                    mapping
                        .receiver_method_overloads
                        .entry(module.module_path.clone())
                        .or_default()
                        .insert(unique.clone(), name.clone());
                }
                *name = unique;
            } else if let Some(base) = eligible {
                base_methods.insert(name.clone(), base);
            }
        }
    }
    let operations = mapping
        .modules
        .iter()
        .flat_map(|module| &module.members)
        .filter_map(|member| {
            let DomMemberPlan::Method(method) = member else {
                return None;
            };
            match &method.application {
                Some(MethodApplicationPlan::Open {
                    operation,
                    argument,
                }) => Some((operation.as_str(), *argument)),
                _ => None,
            }
        })
        .collect::<BTreeMap<_, _>>();
    let inputs = mapping
        .modules
        .iter()
        .map(|module| (module.module_path.as_str(), module))
        .collect::<BTreeMap<_, _>>();
    mapping.method_applications.retain_mut(|application| {
        let Some(argument) = operations.get(application.operation.as_str()) else {
            return false;
        };
        let Some(module) = inputs.get(application.input.as_str()) else {
            return false;
        };
        if *argument == MethodApplicationArgument::Value
            && !module
                .record_variants
                .iter()
                .any(|variant| variant.shape.is_some())
        {
            return false;
        }
        let mut unknown = Vec::new();
        application.receiver =
            qualify_type(&application.receiver, module, &[], &types, &mut unknown);
        application.output = qualify_type(&application.output, module, &[], &types, &mut unknown);
        unknown.is_empty()
    });
}

fn qualify_method(
    method: &mut DomMethodPlan,
    module: &DomModulePlan,
    types: &BTreeMap<String, Vec<String>>,
    unknown: &mut Vec<String>,
) -> bool {
    if let Some(receiver) = &mut method.explicit_receiver {
        *receiver = qualify_type(receiver, module, &method.type_params, types, unknown);
    }
    let required = method
        .params
        .iter()
        .rposition(|parameter| !parameter.optional)
        .map_or(0, |index| index + 1);
    method.return_type = qualify_type(
        &method.return_type,
        module,
        &method.type_params,
        types,
        unknown,
    );
    for constraint in method.type_constraints.iter_mut().flatten() {
        *constraint = qualify_type(constraint, module, &method.type_params, types, unknown);
    }
    for bound in method
        .callable_bounds
        .iter_mut()
        .chain(&mut method.record_bounds)
        .chain(&mut method.property_key_bounds)
        .chain(&mut method.object_bounds)
    {
        *bound = qualify_type(bound, module, &method.type_params, types, unknown);
    }
    let mut retained = unknown.is_empty();
    for (index, parameter) in method.params.iter_mut().enumerate() {
        let before = unknown.len();
        parameter.terlan_type = qualify_type(
            &parameter.terlan_type,
            module,
            &method.type_params,
            types,
            unknown,
        );
        if unknown.len() == before {
            continue;
        }
        let mut available = parameter
            .optional_alternatives
            .iter()
            .filter_map(|arm| {
                let mut unavailable = Vec::new();
                let qualified =
                    qualify_type(arm, module, &method.type_params, types, &mut unavailable);
                unavailable.is_empty().then_some(qualified)
            })
            .collect::<Vec<_>>();
        if !available.is_empty() {
            available.sort();
            available.dedup();
            parameter.terlan_type = available.join(" | ");
            method.partial = true;
            continue;
        }
        if index < required {
            retained = false;
        } else {
            // This prefix is a valid JavaScript call because the whole suffix is optional.
            method.params.truncate(index);
            method.partial = true;
            break;
        }
    }
    retained
}

fn inventory(
    mapping: &DomModuleMapping,
    owned: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut types = BTreeMap::<String, Vec<String>>::new();
    for module in mapping
        .modules
        .iter()
        .filter(|module| !module.is_esm_module())
    {
        types.entry(module.type_name.clone()).or_default().push(
            crate::terlan_hir::public_type_path(&module.module_path, &module.type_name),
        );
    }
    for (name, provider) in [
        ("JsString", "std.js.String.JsString"),
        ("JsNumber", "std.js.Number.JsNumber"),
        ("Array", "std.js.Array"),
        ("Promise", "std.js.Promise"),
        ("Option", "std.core.Option"),
        ("Unit", "std.core.Unit"),
    ] {
        types.insert(name.into(), vec![provider.into()]);
    }
    // Qualified ownership markers survive alias pruning. A removed declaration
    // must not be reintroduced through a bundled contract with the same name.
    for name in owned {
        types.entry(name.clone()).or_default();
    }
    types
}

/// External platform declarations come from the compiler's reviewed contracts.
/// They remain available when a binding fixture generates only its own modules.
fn platform_types() -> &'static BTreeSet<String> {
    static TYPES: OnceLock<BTreeSet<String>> = OnceLock::new();
    TYPES.get_or_init(|| {
        let mut interfaces = std::collections::HashMap::new();
        crate::formal_pipeline::load_embedded_std_interfaces(&mut interfaces, None);
        for (path, source) in [
            (
                "std/js/Record.terl",
                include_str!("../../../../../../std/js/Record.terl"),
            ),
            (
                "std/js/Unknown.terl",
                include_str!("../../../../../../std/js/Unknown.terl"),
            ),
            (
                "std/js/Null.terl",
                include_str!("../../../../../../std/js/Null.terl"),
            ),
            (
                "std/js/Undefined.terl",
                include_str!("../../../../../../std/js/Undefined.terl"),
            ),
            (
                "std/js/BigInt.terl",
                include_str!("../../../../../../std/js/BigInt.terl"),
            ),
            (
                "std/js/Symbol.terl",
                include_str!("../../../../../../std/js/Symbol.terl"),
            ),
            (
                "std/js/Intersection.terl",
                include_str!("../../../../../../std/js/Intersection.terl"),
            ),
            (
                "std/js/Iterable.terl",
                include_str!("../../../../../../std/js/Iterable.terl"),
            ),
            (
                "std/js/ReadonlyRecord.terl",
                include_str!("../../../../../../std/js/ReadonlyRecord.terl"),
            ),
            (
                "std/js/StringKeys.terl",
                include_str!("../../../../../../std/js/StringKeys.terl"),
            ),
            (
                "std/js/PropertyKey.terl",
                include_str!("../../../../../../std/js/PropertyKey.terl"),
            ),
            (
                "std/js/TypeScript.terl",
                include_str!("../../../../../../std/js/TypeScript.terl"),
            ),
        ] {
            let syntax = crate::formal_pipeline::parse_source_as_syntax_output(path, source)
                .expect("valid platform source");
            let name = syntax.module_name.clone();
            let interface = crate::terlan_hir::syntax_module_output_to_interface(&syntax);
            interfaces.insert(name, interface);
        }
        interfaces
            .values()
            .flat_map(|interface| {
                interface
                    .public_types
                    .iter()
                    .chain(interface.traits.keys())
                    .flat_map(|name| {
                        [
                            crate::terlan_hir::public_type_path(&interface.module, name),
                            format!("{}.{name}", interface.module),
                        ]
                    })
            })
            .collect()
    })
}

fn qualify_type(
    source: &str,
    module: &DomModulePlan,
    bound: &[String],
    types: &BTreeMap<String, Vec<String>>,
    unknown: &mut Vec<String>,
) -> String {
    map_type_names(source, |name, result| {
        if name == module.type_name
            || module.type_params.iter().any(|parameter| parameter == name)
            || bound.iter().any(|parameter| parameter == name)
            || matches!(
                name,
                "Bool" | "Int" | "Float" | "String" | "Atom" | "List" | "Dynamic" | "Never"
            )
            || (!name.contains('.') && !name.as_bytes()[0].is_ascii_uppercase())
        {
            result.push_str(name);
        } else if name.contains('.') {
            let external = !types.contains_key(name)
                && (platform_types().contains(name)
                    || crate::support::js_binding_registry::bundled_type(name));
            if !external && !types.values().flatten().any(|value| value == name) {
                unknown.push(name.into());
            }
            result.push_str(name);
        } else if let Some(candidates) = types.get(name) {
            let namespace = module.module_path.rsplit_once('.').unwrap().0;
            let selected = candidates
                .iter()
                .find(|candidate| candidate.starts_with(&format!("{namespace}.")))
                .or_else(|| (candidates.len() == 1).then(|| &candidates[0]));
            if let Some(selected) = selected {
                result.push_str(selected);
            } else {
                unknown.push(name.into());
                result.push_str(name);
            }
        } else {
            unknown.push(name.into());
            result.push_str(name);
        }
    })
}

pub(super) fn map_type_names(
    source: &str,
    mut write_name: impl FnMut(&str, &mut String),
) -> String {
    let mut result = String::new();
    let mut cursor = 0;
    let bytes = source.as_bytes();
    while cursor < bytes.len() {
        let start = cursor;
        if bytes[cursor] == b'"' {
            cursor += 1;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'\\' => cursor = (cursor + 2).min(bytes.len()),
                    b'"' => {
                        cursor += 1;
                        break;
                    }
                    _ => cursor += 1,
                }
            }
            result.push_str(&source[start..cursor]);
        } else if bytes[cursor].is_ascii_alphabetic() || bytes[cursor] == b'_' {
            cursor += 1;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'_' | b'.'))
            {
                cursor += 1;
            }
            write_name(&source[start..cursor], &mut result);
        } else {
            let character = source[cursor..].chars().next().unwrap();
            result.push(character);
            cursor += character.len_utf8();
        }
    }
    result
}
