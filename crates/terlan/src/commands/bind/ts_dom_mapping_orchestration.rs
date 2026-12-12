use super::*;

/// Maps parsed TypeScript declarations into DOM module plans.
///
/// Inputs:
/// - `declarations`: neutral TypeScript declaration file from the Oxc adapter.
///
/// Output:
/// - `DomModuleMapping` containing generated module plans and skipped members.
///
/// Transformation:
/// - Creates one `std.js.Dom.<Interface>` module per TypeScript interface and
///   maps supported members through the T0.3 type mapper.
pub(in crate::commands::bind) fn map_ts_declarations_to_dom_modules(
    declarations: &TsDeclarationFile,
) -> DomModuleMapping {
    map_declarations(declarations, false)
}

pub(in crate::commands::bind) fn map_declarations(
    declarations: &TsDeclarationFile,
    direct_calls: bool,
) -> DomModuleMapping {
    let mut modules = Vec::new();
    let mut skipped = Vec::new();
    let type_declarations = declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::Interface(interface) => Some((
                format!(
                    "{}.{}",
                    binding_namespace(&interface.namespace),
                    terlan_type_name(&interface.name)
                ),
                entry,
            )),
            TsDeclaration::TypeAlias(alias) => Some((qualified_alias_source(alias), entry)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut record_parameters = RecordParameterModules::new(&type_declarations);
    let opaque_types = declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::Interface(interface) => Some(format!(
                "{}.{}",
                binding_namespace(&interface.namespace),
                terlan_type_name(&interface.name)
            )),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let (method_queries, mut witnesses) = if direct_calls {
        map_method_queries(
            declarations,
            &opaque_types,
            &mut record_parameters,
            &mut skipped,
        )
    } else {
        (BTreeMap::new(), BTreeSet::new())
    };
    let closed_receivers = if direct_calls {
        name_closed_receivers(declarations, &mut witnesses)
    } else {
        BTreeMap::new()
    };
    let (method_applications, computed_types) =
        method_applications::map_applications(declarations, &opaque_types, &mut witnesses);

    let mut receiver_method_aliases = BTreeMap::new();
    for declaration in &declarations.declarations {
        match declaration {
            TsDeclaration::Interface(interface) => {
                if let Some(module) = map_interface_to_module(
                    interface,
                    direct_calls,
                    &mut skipped,
                    &mut record_parameters,
                    &opaque_types,
                    &declarations.type_programs,
                    &mut receiver_method_aliases,
                ) {
                    if !declarations
                        .module_specifiers
                        .contains_key(&module.module_path)
                        || module.is_esm_module()
                    {
                        modules.push(module);
                    }
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                let path = qualified_alias_source(alias);
                if let (Some(module), Some(program)) = (
                    declarations.computed_aliases.get(&path),
                    declarations.type_programs.get(&path),
                ) {
                    modules.extend(type_program_modules(
                        alias,
                        module,
                        program.returns_record(),
                        program.returns_writable_record(),
                    ));
                    continue;
                }
                let alias = closed_receivers.get(&path).unwrap_or(alias);
                if let Some(mut module) = map_type_alias_to_module(
                    alias,
                    direct_calls,
                    method_queries.get(&path),
                    witnesses.contains(&path),
                    &mut record_parameters,
                    &mut skipped,
                ) {
                    document_record_fields(&mut module, &alias.record_field_docs);
                    modules.push(module);
                }
            }
            TsDeclaration::Unsupported(unsupported) => {
                skipped.push(map_unsupported_declaration(unsupported));
            }
        }
    }

    modules.extend(record_parameters.modules);
    modules.extend(computed_types);
    modules.extend(
        declarations
            .primitive_literals
            .iter()
            .map(map_primitive_literal),
    );
    let modules = merge_duplicate_modules(modules, &mut skipped);
    let indexed_receiver_lookups = declarations
        .indexed_receiver_lookups
        .iter()
        .filter(|rule| {
            modules
                .iter()
                .any(|module| module.module_path == rule.receiver)
        })
        .cloned()
        .map(|mut rule| {
            if let Some(program) = &mut rule.result_program {
                if let Some(name) = declarations.computed_aliases.get(program) {
                    program.clone_from(name);
                }
            }
            rule
        })
        .collect();

    DomModuleMapping {
        modules,
        skipped,
        type_programs: declarations
            .type_programs
            .iter()
            .map(|(path, program)| {
                (
                    declarations
                        .computed_aliases
                        .get(path)
                        .unwrap_or(path)
                        .clone(),
                    program.clone(),
                )
            })
            .collect(),
        method_applications,
        method_programs: declarations.method_programs.clone(),
        indexed_receiver_lookups,
        receiver_method_aliases,
        receiver_method_overloads: BTreeMap::new(),
        module_specifiers: declarations.module_specifiers.clone(),
        record_keys: if direct_calls {
            type_declarations
                .iter()
                .filter_map(|(path, declaration)| {
                    let TsDeclaration::TypeAlias(alias) = declaration else {
                        return None;
                    };
                    if !alias.type_params.is_empty() {
                        return None;
                    }
                    let keys = alias
                        .ty
                        .record_fields()?
                        .iter()
                        .filter_map(|field| field.string_name().map(str::to_owned))
                        .collect();
                    Some((path.clone(), keys))
                })
                .collect()
        } else {
            BTreeMap::new()
        },
        record_shapes: if direct_calls {
            record_shapes::closed_records(&type_declarations)
        } else {
            BTreeMap::new()
        },
        dictionary_shapes: if direct_calls {
            record_shapes::dictionaries(&type_declarations)
        } else {
            BTreeMap::new()
        },
        property_key_records: if direct_calls {
            record_shapes::property_key_records(&type_declarations)
        } else {
            BTreeSet::new()
        },
        constructor_signatures: if direct_calls {
            constructor_aliases::constructor_signatures(&type_declarations)
        } else {
            BTreeMap::new()
        },
        alias_record_bounds: type_declarations
            .iter()
            .filter_map(|(path, declaration)| match declaration {
                TsDeclaration::TypeAlias(alias) => {
                    Some((path.clone(), alias.checked_record_bounds()))
                }
                _ => None,
            })
            .collect(),
    }
}

pub(in crate::commands::bind) fn type_program_modules(
    alias: &TsTypeAliasDeclaration,
    path: &str,
    indexes: bool,
    writable: bool,
) -> Vec<DomModulePlan> {
    let Some((namespace, type_name)) = path.rsplit_once('.') else {
        return Vec::new();
    };
    let source_dir = namespace_to_source_dir(namespace);
    let program = format!(
        "Atom[{}]",
        serde_json::to_string(path).expect("serialize binding path")
    );
    let first_default = alias
        .type_defaults
        .iter()
        .position(Option::is_some)
        .unwrap_or(alias.type_params.len());
    (first_default..=alias.type_params.len())
        .filter_map(|count| {
            if alias.type_defaults.iter().skip(count).any(Option::is_none) {
                return None;
            }
            let name = match alias.type_params.len() - count {
                0 => type_name.to_owned(),
                1 => format!("{type_name}Default"),
                omitted => format!("{type_name}Default{omitted}"),
            };
            let module_path = format!("{namespace}.{name}");
            let parameters = alias.type_params[..count].to_vec();
            let arguments = format!("{{{}}}", parameters.join(", "));
            let type_constraints: Vec<_> =
                parameters
                    .iter()
                    .zip(&alias.type_constraints)
                    .map(|(parameter, constraint)| {
                        constraint.as_ref().map(|_| {
                let parameter = serde_json::to_string(parameter).expect("serialize type parameter");
                format!("std.js.TypeScript.Argument[{program}, Atom[{parameter}], {arguments}]")
            })
                    })
                    .collect();
            let members = if indexes {
                projected_index_members(&module_path, &parameters, &type_constraints, writable)
            } else {
                Vec::new()
            };
            Some(DomModulePlan {
                object_type: false,
                constructible: false,
                callback_mixin: false,
                record_parameter: false,
                record_variants: Vec::new(),
                module_path: module_path.clone(),
                source_interface: alias.name.clone(),
                doc: alias.doc.clone(),
                type_name: name.clone(),
                type_params: parameters,
                type_constraints,
                host_parents: Vec::new(),
                alias_target: Some(format!(
                    "std.js.TypeScript.Evaluate[{program}, {arguments}]"
                )),
                source_path: format!("{source_dir}/{name}.terl"),
                test_path: format!("{source_dir}/{name}Test.terl"),
                members,
            })
        })
        .collect()
}

pub(in crate::commands::bind) fn map_primitive_literal(
    literal: &TsPrimitiveLiteral,
) -> DomModulePlan {
    use crate::support::js_binding_registry::{BindingLiteral, BindingShape};
    let (primitive, value, source_interface, doc) = match &literal.value {
        TsPrimitiveLiteralValue::Number(value) => (
            TsPrimitiveType::Number,
            BindingLiteral::Number(value.clone()),
            "number.literal",
            format!("JavaScript number literal {value}."),
        ),
        TsPrimitiveLiteralValue::Boolean(value) => (
            TsPrimitiveType::Boolean,
            BindingLiteral::Bool(*value),
            "boolean.literal",
            format!("JavaScript boolean literal {value}."),
        ),
    };
    let type_name = &literal.name;
    let module_path = format!("{}.{type_name}", literal.namespace);
    let source_dir = namespace_to_source_dir(&literal.namespace);
    DomModulePlan {
        object_type: false,
        constructible: false,
        callback_mixin: false,
        record_parameter: false,
        record_variants: vec![RecordVariant {
            name: "value".into(),
            object_bounds: Vec::new(),
            record_bounds: Vec::new(),
            fields: Vec::new(),
            partial: false,
            shape: Some(BindingShape::Literal(value)),
        }],
        source_interface: source_interface.into(),
        doc: Some(doc),
        type_name: type_name.clone(),
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        host_parents: Vec::new(),
        alias_target: None,
        source_path: format!("{source_dir}/{type_name}.terl"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        module_path,
        members: primitive_identity(primitive).into_iter().collect(),
    }
}

/// Give the receiver of a checked fixed-key method the same computed type
/// identity used by explicit method queries.
pub(in crate::commands::bind) fn name_closed_receivers(
    declarations: &TsDeclarationFile,
    witnesses: &mut BTreeSet<String>,
) -> BTreeMap<String, TsTypeAliasDeclaration> {
    let aliases = closed_aliases(declarations);
    aliases
        .iter()
        .filter_map(|alias| {
            if !matches!(alias.ty, TsTypeRef::Generic { .. })
                || !alias
                    .indexed_methods
                    .iter()
                    .any(|method| method.fixed_key.is_some())
            {
                return None;
            }
            let mut receiver = alias.ty.clone();
            let mut receiver_witnesses = BTreeSet::new();
            name_computed_records(
                &mut receiver,
                &alias.namespace,
                &aliases,
                &mut receiver_witnesses,
            );
            if receiver_witnesses.is_empty()
                || map_ts_type_to_terlan(&receiver).terlan_type.is_none()
            {
                return None;
            }
            witnesses.extend(receiver_witnesses);
            let mut alias = (*alias).clone();
            alias.ty = receiver;
            Some((qualified_alias_source(&alias), alias))
        })
        .collect()
}

pub(in crate::commands::bind) fn closed_aliases(
    declarations: &TsDeclarationFile,
) -> Vec<&TsTypeAliasDeclaration> {
    declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::TypeAlias(alias) if !alias.imported && alias.type_params.is_empty() => {
                Some(alias.as_ref())
            }
            _ => None,
        })
        .collect()
}

pub(in crate::commands::bind) fn map_method_queries(
    declarations: &TsDeclarationFile,
    opaque_types: &BTreeSet<String>,
    record_parameters: &mut RecordParameterModules<'_>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> (BTreeMap<String, (String, DomMethodPlan)>, BTreeSet<String>) {
    let aliases = closed_aliases(declarations);
    let mut methods = BTreeMap::new();
    let mut witnesses = BTreeSet::new();
    for alias in &aliases {
        let Some(query) = &alias.method_query else {
            continue;
        };
        if query.method.params.iter().any(|parameter| {
            !parameter.optional && !parameter.rest && parameter.ty == TsTypeRef::Never
        }) {
            skipped.push(DomSkippedDeclaration {
                source: qualified_alias_source(alias),
                reason: "ts_bindgen.uninhabited_method_parameter",
                detail: "the specialized signature requires an argument of type never".into(),
            });
            continue;
        }
        let mut query = query.clone();
        let mut method_witnesses = BTreeSet::new();
        name_computed_records(
            &mut query.receiver,
            &alias.namespace,
            &aliases,
            &mut method_witnesses,
        );
        name_computed_records(
            &mut query.method.return_type,
            &alias.namespace,
            &aliases,
            &mut method_witnesses,
        );
        let Some(receiver) = map_ts_type_to_terlan(&query.receiver).terlan_type else {
            continue;
        };
        let mut method = if let Some(method) = map_method(
            &alias.name,
            &query.receiver,
            &query.method,
            false,
            &mut Vec::new(),
        ) {
            method
        } else if let Some((method, projected)) = record_parameters.project(
            &alias.namespace,
            &alias.name,
            &query.receiver,
            &query.method,
        ) {
            query.method = projected;
            method
        } else {
            continue;
        };
        let Some(callback) = map_ts_type_to_terlan(&query.callback_type()).terlan_type else {
            continue;
        };
        method.terlan_name = "invoke".into();
        method.explicit_receiver = Some(receiver);
        if let [parameter] = query.method.params.as_slice() {
            if query.method.call_kind == TsCallKind::Method
                && matches!(parameter.ty, TsTypeRef::Named(_))
                && !parameter.optional
                && has_opaque_generic_result(&query.method, opaque_types)
            {
                if let TsTypeRef::Named(owner) | TsTypeRef::Generic { name: owner, .. } =
                    &query.receiver
                {
                    method.application = Some(MethodApplicationPlan::Specialization {
                        operation: format!("{owner}.{}", query.method.name),
                    });
                }
            }
        }
        methods.insert(qualified_alias_source(alias), (callback, method));
        witnesses.extend(method_witnesses);
    }
    (methods, witnesses)
}

pub(in crate::commands::bind) fn name_computed_records(
    ty: &mut TsTypeRef,
    namespace: &str,
    aliases: &[&TsTypeAliasDeclaration],
    witnesses: &mut BTreeSet<String>,
) {
    if matches!(ty, TsTypeRef::ProjectedRecord(_)) {
        let mut candidates = aliases
            .iter()
            .filter(|alias| alias.namespace == namespace && alias.ty == *ty);
        if let Some(alias) = candidates.next() {
            if candidates.next().is_none() {
                witnesses.insert(qualified_alias_source(alias));
                *ty = TsTypeRef::Named(format!(
                    "{}.{}",
                    binding_namespace(&alias.namespace),
                    terlan_type_name(&alias.name)
                ));
            }
        }
        return;
    }
    ty.for_each_child_mut(|child| name_computed_records(child, namespace, aliases, witnesses));
}

/// Merges TypeScript declaration-merged modules into one Terlan module plan.
///
/// Inputs:
/// - `modules`: module plans produced in declaration order.
/// - `skipped`: shared skipped declaration accumulator.
///
/// Output:
/// - One module plan per generated Terlan module path.
///
/// Transformation:
/// - Models TypeScript interface declaration merging at the binding boundary
///   while refusing duplicate Terlan member shapes that would render ambiguous
///   functions.
pub(in crate::commands::bind) fn merge_duplicate_modules(
    modules: Vec<DomModulePlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Vec<DomModulePlan> {
    let mut merged = Vec::new();
    let mut indexes = BTreeMap::new();
    for module in modules {
        let Some(index) = indexes.get(&module.module_path).copied() else {
            indexes.insert(module.module_path.clone(), merged.len());
            merged.push(module);
            continue;
        };
        let existing: &mut DomModulePlan = &mut merged[index];
        if !compatible_module_merge(existing, &module) {
            skipped.push(DomSkippedDeclaration {
                source: module.module_path.clone(),
                reason: "ts_bindgen.duplicate_module_conflict",
                detail:
                    "duplicate TypeScript declarations mapped to incompatible Terlan module outputs"
                        .to_string(),
            });
            continue;
        }
        if existing.doc.is_none() {
            existing.doc = module.doc.clone();
        }
        existing.constructible &= module.constructible;
        existing.object_type &= module.object_type;
        existing.callback_mixin &= module.callback_mixin;
        let skipped_before = skipped.len();
        merge_module_members(existing, module.members, skipped);
        existing.constructible &= skipped_before == skipped.len();
    }
    merged
}

/// Returns whether two generated module plans can be declaration-merged.
pub(in crate::commands::bind) fn compatible_module_merge(
    left: &DomModulePlan,
    right: &DomModulePlan,
) -> bool {
    left.source_path == right.source_path
        && left.test_path == right.test_path
        && left.type_name == right.type_name
        && left.type_params == right.type_params
        && left.alias_target == right.alias_target
}

/// Appends non-conflicting members from a duplicate module declaration.
pub(in crate::commands::bind) fn merge_module_members(
    target: &mut DomModulePlan,
    members: Vec<DomMemberPlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) {
    let mut keys = target
        .members
        .iter()
        .map(member_key)
        .collect::<BTreeSet<_>>();
    for member in members {
        let key = member_key(&member);
        if keys.insert(key.clone()) {
            target.members.push(member);
            continue;
        }
        skipped.push(DomSkippedDeclaration {
            source: format!(
                "{}.{}",
                target.source_interface,
                member_source_name(&member)
            ),
            reason: "ts_bindgen.duplicate_member_shape",
            detail: format!("duplicate TypeScript member maps to existing Terlan member `{key}`"),
        });
    }
}

/// Returns a Terlan member identity that must be unique inside one module.
pub(in crate::commands::bind) fn member_key(member: &DomMemberPlan) -> String {
    match member {
        DomMemberPlan::Property(property) => format!("property:{}", property.terlan_name),
        DomMemberPlan::Method(method) => {
            let name = format!("method:{}/{}", method.terlan_name, method.params.len());
            match &method.fixed_key {
                Some(key) if !method.fixed_key_prefix.is_empty() => {
                    format!("{name}/{:?}/{key:?}", method.fixed_key_prefix)
                }
                Some(key) => format!("{name}/{key:?}"),
                None => name,
            }
        }
    }
}

/// Returns the JavaScript source member name for diagnostics.
pub(in crate::commands::bind) fn member_source_name(member: &DomMemberPlan) -> &str {
    match member {
        DomMemberPlan::Property(property) => &property.js_name,
        DomMemberPlan::Method(method) => &method.js_name,
    }
}

/// Converts a parser-level unsupported top-level declaration into a DOM skip row.
///
/// Inputs:
/// - `unsupported`: parser adapter skip metadata.
///
/// Output:
/// - DOM-level skipped declaration row.
///
/// Transformation:
/// - Preserves manifest namespace and stable reason text for declarations that
///   are intentionally absent from generated std.js output.
pub(in crate::commands::bind) fn map_unsupported_declaration(
    unsupported: &TsUnsupportedDeclaration,
) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source: unsupported.source.clone(),
        reason: unsupported.reason,
        detail: unsupported.detail.clone(),
    }
}
