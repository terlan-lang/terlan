//! Public aliases retain their source identity and callable instance surface.
use super::super::ts_dom_module_mapping::namespace_to_source_dir;
use super::*;
use crate::support::js_binding_registry::{BindingLiteral, BindingShape};
use std::collections::BTreeSet;

pub(super) fn expand(mapping: &mut DomModuleMapping) {
    let inventory = mapping
        .modules
        .iter()
        .map(|module| (module.module_path.clone(), module.clone()))
        .collect::<BTreeMap<_, _>>();
    let source_aliases = mapping.receiver_method_aliases.clone();
    let mut invalid = BTreeSet::new();
    for module in &mut mapping.modules {
        if module.alias_target.is_none() {
            continue;
        }
        match members(module, &inventory, &mut BTreeSet::new()) {
            Ok(members) => {
                module.members = members;
                let aliases = inherited_receiver_aliases(module, &inventory, &source_aliases);
                if !aliases.is_empty() {
                    mapping
                        .receiver_method_aliases
                        .entry(module.module_path.clone())
                        .or_default()
                        .extend(aliases);
                }
                if module.record_variants.is_empty() {
                    expose_record_variants(module, &inventory, &mapping.alias_record_bounds);
                }
            }
            Err((reason, detail)) => {
                invalid.insert(module.module_path.clone());
                mapping
                    .skipped
                    .push(super::super::ts_dom_module_mapping::DomSkippedDeclaration {
                        source: module.module_path.clone(),
                        reason,
                        detail,
                    });
            }
        }
    }
    mapping
        .modules
        .retain(|module| !invalid.contains(&module.module_path));
}

fn inherited_receiver_aliases(
    module: &DomModulePlan,
    inventory: &BTreeMap<String, DomModulePlan>,
    source: &BTreeMap<String, BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut aliases = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut current = module;
    while let Some((name, _)) = current.alias_target.as_deref().and_then(alias_reference) {
        if !seen.insert(name) {
            break;
        }
        let Some(target) = inventory.get(name) else {
            break;
        };
        if let Some(projected) = source.get(name) {
            for (adapter, original) in projected {
                if module.members.iter().any(|entry| {
                    matches!(entry, DomMemberPlan::Method(method)
                        if &method.terlan_name == adapter && method.fixed_key.is_none())
                }) {
                    aliases
                        .entry(adapter.clone())
                        .or_insert_with(|| original.clone());
                }
            }
        }
        current = target;
    }
    aliases
}

fn expose_record_variants(
    module: &mut DomModulePlan,
    inventory: &BTreeMap<String, DomModulePlan>,
    alias_record_bounds: &BTreeMap<String, Option<Vec<String>>>,
) {
    let mut current = &*module;
    let mut seen = BTreeSet::new();
    let mut replacements = BTreeMap::new();
    let mut inherited_bounds = Some(BTreeSet::new());
    while seen.insert(&current.module_path) {
        if let Some(bounds) = &mut inherited_bounds {
            if let Some(Some(parameters)) = alias_record_bounds.get(&current.module_path) {
                bounds.extend(parameters.iter().map(|name| replace(name, &replacements)));
            } else {
                inherited_bounds = None;
            }
        }
        let Some((name, args)) = current.alias_target.as_deref().and_then(alias_reference) else {
            break;
        };
        let Some(target) = inventory.get(name) else {
            break;
        };
        let args = args.map(split_arguments).unwrap_or_default();
        if args.len() != target.type_params.len() {
            break;
        }
        replacements = target
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().map(|arg| replace(arg, &replacements)))
            .collect();
        if !target.record_variants.is_empty() {
            let bounded = target
                .record_variants
                .iter()
                .any(|variant| !variant.record_bounds.is_empty());
            if bounded && inherited_bounds.is_none() {
                return;
            }
            if target
                .record_variants
                .iter()
                .all(|variant| match &variant.shape {
                    None => true,
                    Some(
                        BindingShape::Literal(
                            BindingLiteral::String(_)
                            | BindingLiteral::Number(_)
                            | BindingLiteral::Bool(_),
                        )
                        | BindingShape::Object(_),
                    ) => !variant.partial,
                    _ => false,
                })
            {
                module.record_variants.clone_from(&target.record_variants);
                for variant in &mut module.record_variants {
                    for field in &mut variant.fields {
                        field.terlan_type = replace(&field.terlan_type, &replacements);
                    }
                    for bound in variant
                        .object_bounds
                        .iter_mut()
                        .chain(&mut variant.record_bounds)
                    {
                        *bound = replace(bound, &replacements);
                    }
                    if bounded {
                        let inherited_bounds = inherited_bounds
                            .as_ref()
                            .expect("bounded forwarding checked");
                        for bound in inherited_bounds {
                            if !variant.record_bounds.contains(bound) {
                                variant.record_bounds.push(bound.clone());
                            }
                        }
                    }
                }
            }
            return;
        }
        current = target;
    }
}

/// Exposes nested binding types beside the public alias of their owner.
pub(super) fn expose_record_children(mapping: &mut DomModuleMapping) {
    let mut occupied = mapping
        .modules
        .iter()
        .flat_map(|module| {
            [
                module.module_path.clone(),
                module.source_path.clone(),
                module.test_path.clone(),
            ]
        })
        .collect::<BTreeSet<_>>();
    expose_receiver_records(mapping, &mut occupied);
    let views = mapping
        .modules
        .iter()
        .flat_map(|module| {
            module.members.iter().filter_map(|member| {
                let path = match member {
                    DomMemberPlan::Method(method) => narrowed_record(method)?.0,
                    DomMemberPlan::Property(property) => property_record(property)?.0,
                };
                (path.rsplit_once('.')?.0 == module.module_path).then_some(path)
            })
        })
        .collect::<BTreeSet<_>>();
    let records = mapping
        .modules
        .iter()
        .filter(|module| {
            (module.record_parameter && !module.record_variants.is_empty())
                || views.contains(module.module_path.as_str())
        })
        .map(|module| (module.module_path.clone(), module.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut generated = Vec::new();
    for module in &mut mapping.modules {
        if module.alias_target.is_none() {
            continue;
        }
        let namespace = &module.module_path;
        let mut aliases = BTreeMap::new();
        let mut expose = |record: &DomModulePlan| {
            aliases
                .entry(record.module_path.clone())
                .or_insert_with(|| {
                    let alias = record_child_alias(namespace, record, &mut occupied);
                    let path = alias.module_path.clone();
                    generated.push(alias);
                    path
                })
                .clone()
        };
        for member in &mut module.members {
            let method = match member {
                DomMemberPlan::Method(method) => method,
                DomMemberPlan::Property(property) => {
                    if let Some((path, optional)) = property_record(property) {
                        if let Some(record) = records.get(path).filter(|record| record.object_type)
                        {
                            let path = expose(record);
                            property.terlan_type = if optional {
                                format!("std.core.Option[{path}]")
                            } else {
                                path
                            };
                        }
                    }
                    continue;
                }
            };
            if let Some((path, arguments)) = narrowed_record(method) {
                if let Some(record) = records.get(path) {
                    let path = expose(record);
                    method.return_type = if let Some(arguments) = arguments {
                        format!("std.core.Option[{path}[{arguments}]]")
                    } else {
                        format!("std.core.Option[{path}]")
                    };
                }
            }
            for parameter in &mut method.params {
                let Some(record) = records.get(&parameter.terlan_type).filter(|record| {
                    record.record_parameter
                        && record.module_path.rsplit_once('.').map(|(owner, _)| owner)
                            != Some(namespace.as_str())
                }) else {
                    continue;
                };
                parameter.terlan_type = expose(record);
            }
        }
    }
    mapping.modules.extend(generated);
}

/// Exposes signature types from the declaration file that defines a public receiver.
fn expose_receiver_records(mapping: &mut DomModuleMapping, occupied: &mut BTreeSet<String>) {
    let public_targets = mapping
        .modules
        .iter()
        .filter(|module| declaration_namespace(&module.module_path).is_none())
        .filter_map(|module| {
            let (path, _) = alias_reference(module.alias_target.as_deref()?)?;
            let (root, _) = path.rsplit_once(".declarations.")?;
            module
                .module_path
                .strip_prefix(root)
                .is_some_and(|suffix| suffix.starts_with('.'))
                .then_some(path)
        })
        .collect::<BTreeSet<_>>();
    let records = mapping
        .modules
        .iter()
        .filter(|module| {
            declaration_namespace(&module.module_path).is_some()
                && !public_targets.contains(module.module_path.as_str())
                && (module.object_type
                    || !module.record_variants.is_empty()
                    || (module.type_constraints.iter().any(Option::is_some)
                        && module.alias_target.as_ref().is_some_and(|target| target.contains(" | ")))
                    || module.members.iter().any(|member| {
                        matches!(member, DomMemberPlan::Method(method) if narrowed_record(method).is_some())
                    }))
        })
        .map(|module| (module.module_path.clone(), module.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut generated = Vec::new();
    for module in &mut mapping.modules {
        if declaration_namespace(&module.module_path).is_some() {
            continue;
        }
        let Some((target, _)) = module.alias_target.as_deref().and_then(alias_reference) else {
            continue;
        };
        let Some(source) = declaration_namespace(target) else {
            continue;
        };
        let mut aliases = BTreeMap::new();
        let mut rewrite = |ty: &mut String| {
            if !ty.contains(source) {
                return;
            }
            *ty = super::type_resolution::map_type_names(ty, |name, output| {
                if let Some(record) = records
                    .get(name)
                    .filter(|record| declaration_namespace(&record.module_path) == Some(source))
                {
                    let path = aliases.entry(record.module_path.clone()).or_insert_with(|| {
                        let alias = record_child_alias(&module.module_path, record, occupied);
                        let path = alias.module_path.clone();
                        if let Some(target) = &record.alias_target {
                            let prefix = format!("{}.", record.module_path);
                            for view in records.range(prefix.clone()..).map(|(_, view)| view)
                                .take_while(|view| view.module_path.starts_with(&prefix))
                                .filter(|view| {
                                    target.contains(&view.module_path)
                                        && view.members.iter().any(|member| matches!(
                                            member, DomMemberPlan::Method(method)
                                                if method.call_kind == super::super::ts_parser_adapter::TsCallKind::RecordKeyNarrow
                                        ))
                                })
                            {
                                generated.push(record_child_alias(&path, view, occupied));
                            }
                        }
                        generated.push(alias);
                        path
                    });
                    output.push_str(path);
                } else {
                    output.push_str(name);
                }
            });
        };
        for member in &mut module.members {
            match member {
                DomMemberPlan::Method(method) => {
                    rewrite(&mut method.return_type);
                    for parameter in &mut method.params {
                        rewrite(&mut parameter.terlan_type);
                    }
                }
                DomMemberPlan::Property(property) if property.field_projection.is_some() => {
                    rewrite(&mut property.terlan_type);
                }
                _ => {}
            }
        }
    }
    mapping.modules.extend(generated);
}

fn declaration_namespace(path: &str) -> Option<&str> {
    let (namespace, _) = path.rsplit_once('.')?;
    let (_, imported) = namespace.rsplit_once(".declarations.")?;
    (!imported.is_empty()).then_some(namespace)
}

fn property_record(property: &DomPropertyPlan) -> Option<(&str, bool)> {
    let source = property.terlan_type.as_str();
    if let Some(inner) = source
        .strip_prefix("std.core.Option[")
        .and_then(|inner| inner.strip_suffix(']'))
    {
        let (path, None) = alias_reference(inner)? else {
            return None;
        };
        return Some((path, true));
    }
    let (path, None) = alias_reference(source)? else {
        return None;
    };
    Some((path, false))
}

fn narrowed_record(method: &DomMethodPlan) -> Option<(&str, Option<&str>)> {
    use super::super::ts_parser_adapter::TsCallKind;
    if !matches!(
        method.call_kind,
        TsCallKind::RecordNarrow | TsCallKind::RecordKeyNarrow
    ) {
        return None;
    }
    alias_reference(
        method
            .return_type
            .strip_prefix("std.core.Option[")?
            .strip_suffix(']')?,
    )
}

fn record_child_alias(
    namespace: &str,
    record: &DomModulePlan,
    occupied: &mut BTreeSet<String>,
) -> DomModulePlan {
    let source_dir = namespace_to_source_dir(namespace);
    let base = &record.type_name;
    let (type_name, path, source_path, test_path) = std::iter::once(base.clone())
        .chain((2..).map(|suffix| format!("{base}{suffix}")))
        .map(|name| {
            let module = format!("{namespace}.{name}");
            let source = format!("{source_dir}/{name}.terl");
            let test = format!("{source_dir}/{name}Test.terl");
            (name, module, source, test)
        })
        .find(|(_, module, source, test)| {
            [module, source, test]
                .into_iter()
                .all(|path| !occupied.contains(path))
        })
        .expect("record alias needs an available module path");
    occupied.extend([path.clone(), source_path.clone(), test_path.clone()]);
    let target = if record.type_params.is_empty() {
        record.module_path.clone()
    } else {
        format!("{}[{}]", record.module_path, record.type_params.join(", "))
    };
    DomModulePlan {
        module_path: path.clone(),
        alias_target: Some(target),
        interface_path: format!("{source_dir}/{type_name}.terli"),
        summary_path: format!("std/summaries/{path}.typi"),
        source_path,
        test_path,
        type_name,
        ..record.clone()
    }
}

fn members(
    module: &DomModulePlan,
    inventory: &BTreeMap<String, DomModulePlan>,
    seen: &mut BTreeSet<String>,
) -> Result<Vec<DomMemberPlan>, (&'static str, String)> {
    if !seen.insert(module.module_path.clone()) {
        return Err((
            "ts_bindgen.cyclic_type_alias",
            "type alias cycle has no concrete declaration".into(),
        ));
    }
    if module
        .members
        .iter()
        .any(|member| matches!(member, DomMemberPlan::Method(_)) && lookup_key(member).is_none())
    {
        return Ok(module.members.clone());
    }
    let Some(alias) = &module.alias_target else {
        return Ok(module.members.clone());
    };
    let Some((name, arguments)) = alias_reference(alias) else {
        // Keep operations projected directly on the alias. A union does not
        // inherit the operations of any one constituent.
        return Ok(module.members.clone());
    };
    let Some(target) = inventory.get(name) else {
        return Ok(module.members.clone());
    };
    let mut result = members(target, inventory, seen)?;
    let args = arguments.map(split_arguments).unwrap_or_default();
    if args.len() != target.type_params.len() {
        return Err((
            "ts_bindgen.unresolved_generic_arguments",
            format!(
                "alias target {name} requires {} generic arguments; found {}",
                target.type_params.len(),
                args.len()
            ),
        ));
    }
    let replacements = target
        .type_params
        .iter()
        .cloned()
        .zip(args)
        .collect::<BTreeMap<_, _>>();
    result.retain_mut(|member| {
        match member {
            DomMemberPlan::Property(property) => {
                if let Some(projection) = &mut property.field_projection {
                    for (owner, bound) in &mut projection.type_bounds {
                        *owner = replace(owner, &replacements);
                        if !module.type_params.contains(owner) {
                            return false;
                        }
                        *bound = replace(bound, &replacements);
                    }
                    let originals = projection
                        .fields
                        .iter()
                        .map(|field| field.value.clone())
                        .collect::<BTreeSet<_>>();
                    let mut used = module.type_params.iter().cloned().collect::<BTreeSet<_>>();
                    let mut renamed = BTreeMap::new();
                    for field in &mut projection.fields {
                        field.shape = replace(&field.shape, &replacements);
                        if !module.type_params.contains(&field.shape) {
                            return false;
                        }
                        if let Some(bound) = &mut field.shape_bound {
                            *bound = replace(bound, &replacements);
                        }
                        let original = field.value.clone();
                        while used.contains(&field.value)
                            || (original != field.value && originals.contains(&field.value))
                        {
                            field.value.push('_');
                        }
                        used.insert(field.value.clone());
                        if original != field.value {
                            renamed.insert(original, field.value.clone());
                        }
                    }
                    property.terlan_type = replace(&property.terlan_type, &renamed);
                }
                property.terlan_type = replace(&property.terlan_type, &replacements);
            }
            DomMemberPlan::Method(method) => {
                let indexed_callback = method.call_kind
                    == super::super::ts_parser_adapter::TsCallKind::Call
                    && !method.field_projections.is_empty();
                if indexed_callback
                    && target.type_params.iter().any(|param| {
                        !replacements
                            .get(param)
                            .is_some_and(|arg| module.type_params.contains(arg))
                    })
                {
                    return false;
                }
                let mut replacements: BTreeMap<_, _> = replacements
                    .iter()
                    .filter(|(name, _)| {
                        !method.type_params.contains(name)
                            || indexed_callback
                            || method
                                .field_projections
                                .iter()
                                .any(|projection| &projection.shape == *name)
                    })
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                for name in method
                    .field_projections
                    .iter_mut()
                    .map(|field| &mut field.value)
                    .chain(method.string_key_bounds.iter_mut().map(|[_, key]| key))
                {
                    let original = name.clone();
                    while module.type_params.contains(name)
                        || (*name != original
                            && (method.type_params.contains(name)
                                || replacements.values().any(|value| value == name)))
                    {
                        name.push('_');
                    }
                    if *name != original {
                        replacements.insert(original, name.clone());
                    }
                }
                if !method.field_projections.is_empty() {
                    for name in &mut method.type_params {
                        *name = replace(name, &replacements);
                    }
                }
                for projection in &mut method.field_projections {
                    let receiver_parameter = target.type_params.contains(&projection.shape);
                    projection.shape = replace(&projection.shape, &replacements);
                    if (receiver_parameter || projection.shape_bound.is_some())
                        && !module.type_params.contains(&projection.shape)
                    {
                        return false;
                    }
                    if let Some(bound) = &mut projection.shape_bound {
                        *bound = replace(bound, &replacements);
                    }
                    if let super::super::ts_dom_module_mapping::FieldKey::Parameter(key) =
                        &mut projection.key
                    {
                        *key = replace(key, &replacements);
                    }
                }
                if let Some(receiver) = &mut method.explicit_receiver {
                    *receiver = replace(receiver, &replacements);
                }
                for param in &mut method.params {
                    param.terlan_type = replace(&param.terlan_type, &replacements);
                    for arm in &mut param.optional_alternatives {
                        *arm = replace(arm, &replacements);
                    }
                }
                for constraint in method.type_constraints.iter_mut().flatten() {
                    *constraint = replace(constraint, &replacements);
                }
                for [shape, _] in &mut method.string_key_bounds {
                    *shape = replace(shape, &replacements);
                }
                if let Some(payload) = &mut method.payload_bound {
                    payload.value = replace(&payload.value, &replacements);
                }
                for bound in &mut method.callable_bounds {
                    *bound = replace(bound, &replacements);
                }
                for bound in method
                    .record_bounds
                    .iter_mut()
                    .chain(&mut method.property_key_bounds)
                    .chain(&mut method.object_bounds)
                    .chain(&mut method.raw_value_bounds)
                {
                    *bound = replace(bound, &replacements);
                }
                if method.call_kind == super::super::ts_parser_adapter::TsCallKind::RecordEntries {
                    method.return_type.clone_from(&module.type_name);
                } else {
                    method.return_type = replace(&method.return_type, &replacements);
                }
            }
        }
        true
    });
    let specialized = module
        .members
        .iter()
        .filter_map(lookup_key)
        .collect::<BTreeSet<_>>();
    let properties = module
        .members
        .iter()
        .filter_map(|member| match member {
            DomMemberPlan::Property(property) => Some(property.js_name.as_str()),
            DomMemberPlan::Method(_) => None,
        })
        .collect::<BTreeSet<_>>();
    result.retain(|member| match member {
        DomMemberPlan::Property(property) => !properties.contains(property.js_name.as_str()),
        DomMemberPlan::Method(_) => {
            lookup_key(member).is_none_or(|key| !specialized.contains(&key))
        }
    });
    result.extend_from_slice(&module.members);
    Ok(result)
}

fn lookup_key(member: &DomMemberPlan) -> Option<(&str, &str)> {
    match member {
        DomMemberPlan::Method(method) => Some((
            &method.js_name,
            method.fixed_key.as_deref().or_else(|| {
                method
                    .index_template
                    .as_ref()
                    .map(|_| method.terlan_name.as_str())
            })?,
        )),
        DomMemberPlan::Property(_) => None,
    }
}

fn alias_reference(source: &str) -> Option<(&str, Option<&str>)> {
    let source = source.trim();
    let end = source
        .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.'))
        .unwrap_or(source.len());
    if end == 0 {
        return None;
    }
    let (name, arguments) = source.split_at(end);
    let arguments = arguments.trim();
    if arguments.is_empty() {
        return Some((name, None));
    }
    if !arguments.starts_with('[') {
        return None;
    }
    let mut depth = 0;
    for (index, c) in arguments.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (index + 1 == arguments.len())
                        .then_some((name, Some(&arguments[1..index])));
                }
            }
            _ => {}
        }
    }
    None
}

fn split_arguments(source: &str) -> Vec<String> {
    let mut depth = 0;
    let mut start = 0;
    let mut result = Vec::new();
    for (index, c) in source.char_indices() {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ',' if depth == 0 => {
                result.push(source[start..index].trim().into());
                start = index + 1;
            }
            _ => {}
        }
    }
    result.push(source[start..].trim().into());
    result
}

fn replace(source: &str, replacements: &BTreeMap<String, String>) -> String {
    let mut result = String::new();
    let mut start = 0;
    for (index, c) in source.char_indices() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') {
            continue;
        }
        let token = &source[start..index];
        result.push_str(replacements.get(token).map(String::as_str).unwrap_or(token));
        result.push(c);
        start = index + c.len_utf8();
    }
    let token = &source[start..];
    result.push_str(replacements.get(token).map(String::as_str).unwrap_or(token));
    result
}
