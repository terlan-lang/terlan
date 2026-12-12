use super::*;

impl Registry {
    pub(super) fn merge(
        &mut self,
        source: &str,
        manifest_path: Option<&Path>,
    ) -> Result<(), String> {
        let manifest: Manifest = serde_json::from_str(source)
            .map_err(|error| format!("invalid JavaScript binding manifest: {error}"))?;
        let mut seen = std::collections::BTreeSet::new();
        let mut open_operations = BTreeSet::new();
        let mut keyed_operations = BTreeMap::<String, BTreeSet<usize>>::new();
        for module in manifest.outputs {
            if !seen.insert(module.module.clone()) {
                return Err(format!(
                    "duplicate JavaScript binding module `{}`",
                    module.module
                ));
            }
            for member in &module.members {
                if member.kind == "method"
                    && member.fixed_key.is_some()
                    && !member.fixed_key_prefix.is_empty()
                {
                    keyed_operations
                        .entry(format!("{}.{}", module.module, member.js_name))
                        .or_default()
                        .insert(member.fixed_key_prefix.len() + 1);
                }
                if member.js_module.is_some()
                    != matches!(member.kind.as_str(), "module_function" | "module_value")
                    || member.js_module.as_deref().is_some_and(|specifier| {
                        member.js_name.is_empty()
                            || member.receiver_type.is_some()
                            || member.optional_method
                            || !valid_module_specifier(specifier)
                    })
                {
                    return Err(format!(
                        "invalid JavaScript module export for {}.{}",
                        module.module, member.name
                    ));
                }
                if let Some(original) = &member.receiver_overload_of {
                    let ordinary_method = |candidate: &Member| {
                        matches!(candidate.kind.as_str(), "method" | "call")
                            && candidate.fixed_key.is_none()
                            && candidate.type_application.is_none()
                            && candidate.specializes.is_none()
                            && candidate.receiver_alias_of.is_none()
                    };
                    if !ordinary_method(member)
                        || !module.members.iter().any(|base| {
                            base.name == *original
                                && base.receiver_overload_of.is_none()
                                && ordinary_method(base)
                                && base.kind == member.kind
                                && base.js_name == member.js_name
                                && base.receiver_type == member.receiver_type
                                && base.arity == member.arity
                        })
                    {
                        return Err(format!(
                            "invalid receiver overload for {}.{}",
                            module.module, member.name
                        ));
                    }
                }
                if let Some(original) = &member.receiver_alias_of {
                    let valid = matches!(
                        member.kind.as_str(),
                        "method" | "call" | "guarded_call" | "union_call"
                    ) && member.fixed_key.is_none()
                        && module.members.iter().any(|source| {
                            source.name == *original
                                && source.kind == member.kind
                                && source.receiver_alias_of.is_none()
                                && source.fixed_key.is_none()
                                && source.js_name == member.js_name
                                && source.receiver_type == member.receiver_type
                                && source.type_parameters == member.type_parameters
                                && source.return_type == member.return_type
                                && source.optional_method == member.optional_method
                                && source.undefined_only == member.undefined_only
                                && source.predicate_subject == member.predicate_subject
                                && source.parameters.len() > member.parameters.len()
                                && source.parameters.starts_with(&member.parameters)
                                && source.can_omit_after(member.parameters.len())
                        });
                    if !valid
                        && !omitted_literal_overload(
                            member,
                            original,
                            &module.members,
                            &manifest.typescript_literal_method_programs,
                        )
                    {
                        return Err(format!(
                            "invalid omitted-argument binding for {}.{}",
                            module.module, member.name
                        ));
                    }
                }
                if member.record_guard.is_some() != (member.kind == "record_narrow") {
                    return Err(format!(
                        "invalid JavaScript record guard for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if member.string_templates.is_some() != (member.kind == "string_narrow") {
                    return Err(format!(
                        "invalid JavaScript string template for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if let Some(subject) = member.predicate_subject {
                    if member.kind != "method"
                        || member.fixed_key.is_some()
                        || !member.return_type.starts_with("std.core.Option[")
                        || !member
                            .parameters
                            .get(subject)
                            .is_some_and(|parameter| !parameter.optional && !parameter.rest)
                    {
                        return Err(format!(
                            "invalid JavaScript predicate for `{}.{}`",
                            module.module, member.name
                        ));
                    }
                }
                if member.shape.is_some() && member.kind != "shape_construct" {
                    return Err(format!(
                        "unexpected JavaScript shape for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if member.index_template.is_some()
                    && !matches!(member.kind.as_str(), "index" | "index_set")
                {
                    return Err(format!(
                        "unexpected JavaScript index template for `{}.{}`",
                        module.module, member.name
                    ));
                }
                let expected = match member.kind.as_str() {
                    "property" => 1,
                    "identity" if member.parameters.is_empty() && member.js_name.is_empty() => 1,
                    "record_entries"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [p] if !p.optional && !p.rest) =>
                    {
                        1
                    }
                    "receiver_function"
                    | "receiver_procedure"
                    | "receiver_variadic_function"
                    | "receiver_variadic_procedure"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [p] if !p.optional && !p.rest) =>
                    {
                        1
                    }
                    "receiver_call"
                        if member.js_name.is_empty()
                            && !member.parameters.is_empty()
                            && member.parameters.iter().all(|p| !p.optional && !p.rest) =>
                    {
                        member.parameters.len() + 1
                    }
                    "receiver_variadic_call"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [receiver, args]
                                if !receiver.optional && !receiver.rest && !args.optional && !args.rest) =>
                    {
                        3
                    }
                    "record_narrow"
                        if member.js_name.is_empty()
                            && member.parameters.is_empty()
                            && member.return_type.starts_with("std.core.Option[")
                            && member.record_guard.as_ref().is_some_and(|fields| {
                                fields
                                    .first()
                                    .is_some_and(|first| first.check.literal_domain())
                                    && valid_record_checks(fields)
                            }) =>
                    {
                        1
                    }
                    "record_key_narrow"
                        if !member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [key] if !key.optional && !key.rest)
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        2
                    }
                    "string_narrow"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [parameter]
                                if !parameter.optional && !parameter.rest
                                    && parameter.ty == "std.js.String.JsString")
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[")
                            && member.string_templates.as_ref().is_some_and(|templates| {
                                templates.iter().all(|parts| !parts.is_empty())
                                    && templates.iter().any(|parts| parts.len() > 1)
                            }) =>
                    {
                        1
                    }
                    "primitive_narrow"
                        if matches!(
                            member.js_name.as_str(),
                            "string" | "number" | "boolean" | "bigint"
                        ) && member.parameters.is_empty()
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        1
                    }
                    "array_narrow"
                        if member.js_name.is_empty()
                            && member.parameters.is_empty()
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        1
                    }
                    "guarded_call" | "nonconstructible_call" | "class_construct"
                        if member.js_name.is_empty()
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        member.parameters.len() + 1
                    }
                    "setter"
                        if member.parameters.len() == 1
                            && member.js_names.len() == 1
                            && member.js_names[0] == member.js_name =>
                    {
                        2
                    }
                    "record"
                        if member.js_names.len() == member.parameters.len()
                            && member
                                .js_names
                                .iter()
                                .collect::<std::collections::BTreeSet<_>>()
                                .len()
                                == member.js_names.len() =>
                    {
                        member.parameters.len()
                    }
                    "method" | "call" | "union_call" | "construct" => member.parameters.len() + 1,
                    "module_function" => member.parameters.len(),
                    "module_value"
                        if member.parameters.is_empty() && member.type_parameters.is_empty() =>
                    {
                        0
                    }
                    "index" | "index_set"
                        if (matches!(
                            member.js_name.as_str(),
                            "[string]" | "[number]" | "[symbol]"
                        ) && member.index_template.is_none()
                            || member.index_template.as_ref().is_some_and(
                                |[prefix, suffix]| {
                                    (!prefix.is_empty() || !suffix.is_empty())
                                        && member.js_name == template_index_name(prefix, suffix)
                                        && member.parameters.first().is_some_and(|parameter| {
                                            parameter.ty == "std.js.String.JsString"
                                        })
                                },
                            ))
                            && member.parameters.len()
                                == if member.kind == "index" { 1 } else { 2 }
                            && member
                                .parameters
                                .iter()
                                .all(|parameter| !parameter.optional && !parameter.rest) =>
                    {
                        member.parameters.len() + 1
                    }
                    "shape_construct" => {
                        let mut used = BTreeSet::new();
                        let inputs = member.parameters.len();
                        if member.shape.as_ref().is_none_or(|shape| {
                            !shape.valid_arguments(&member.parameters, &mut used, false)
                        }) || used.len() != inputs
                            || member.parameters.iter().any(|param| param.rest)
                        {
                            return Err(format!(
                                "invalid JavaScript shape for `{}.{}`",
                                module.module, member.name
                            ));
                        }
                        inputs
                    }
                    "tuple_pack"
                        if member
                            .parameters
                            .iter()
                            .filter(|parameter| parameter.rest)
                            .count()
                            <= 1
                            && member
                                .parameters
                                .iter()
                                .all(|parameter| !parameter.optional) =>
                    {
                        member.parameters.len()
                    }
                    "mixin" if member.js_names.len() == member.parameters.len() => {
                        member.parameters.len() + 1
                    }
                    other => return Err(format!("unknown JavaScript binding kind `{other}`")),
                };
                if member.arity != expected {
                    return Err(format!("invalid JavaScript binding arity for `{}.{}`: expected {expected}, found {}", module.module, member.name, member.arity));
                }
                if (member.fixed_key.is_some()
                    && !matches!(member.kind.as_str(), "method" | "call" | "module_function"))
                    || (member.fixed_key.is_none() && !member.fixed_key_prefix.is_empty())
                {
                    return Err(format!(
                        "a fixed argument requires a JavaScript call for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if let Some(operation) = &member.specializes {
                    let (Some(receiver), [input]) =
                        (&member.receiver_type, member.parameters.as_slice())
                    else {
                        return Err(format!("invalid TypeScript application for `{operation}`"));
                    };
                    if member.kind != "method" || input.optional || input.rest {
                        return Err(format!("invalid TypeScript application for `{operation}`"));
                    }
                    self.method_applications
                        .entry(operation.clone())
                        .or_default()
                        .push(MethodApplication {
                            operation: operation.clone(),
                            receiver: receiver.clone(),
                            input: input.ty.clone(),
                            output: member.return_type.clone(),
                        });
                }
                if let Some(operation) = &member.type_application {
                    let valid_parameters = match member.application_argument {
                        MethodApplicationArgument::Value => matches!(
                            member.parameters.as_slice(), [parameter]
                                if !parameter.optional && !parameter.rest
                        ),
                        MethodApplicationArgument::Type => {
                            member.parameters.iter().all(|p| !p.rest)
                        }
                    };
                    if member.kind != "method" || !valid_parameters || member.fixed_key.is_some() {
                        return Err(format!("invalid open TypeScript method `{operation}`"));
                    }
                    open_operations.insert(operation.clone());
                }
            }
            if let (Some(path), Some(relative)) = (manifest_path, module.source) {
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err(format!(
                        "JavaScript binding source must be package-relative: `{}`",
                        relative.display()
                    ));
                }
                let source = path
                    .ancestors()
                    .skip(1)
                    .map(|root| root.join(&relative))
                    .find(|candidate| candidate.is_file())
                    .ok_or_else(|| {
                        format!(
                            "missing JavaScript binding source `{}` for `{}`",
                            relative.display(),
                            module.module
                        )
                    })?;
                self.sources.insert(module.module.clone(), source);
            }
            if let (Some(path), Some(mut declaration)) = (manifest_path, module.typescript_type) {
                if declaration.source.is_absolute()
                    || declaration
                        .source
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err("TypeScript source must be package-relative".into());
                }
                declaration.source = path
                    .ancestors()
                    .skip(1)
                    .map(|root| root.join(&declaration.source))
                    .find(|candidate| candidate.is_file())
                    .ok_or_else(|| format!("missing TypeScript source for `{}`", module.module))?
                    .canonicalize()
                    .map_err(|error| error.to_string())?;
                self.typescript_types
                    .insert(module.module.clone(), declaration);
            }
            if module.object_type {
                self.object_types.insert(module.module.clone());
            } else {
                self.object_types.remove(&module.module);
            }
            if let Some(literals) = module.string_literal_domain {
                self.string_literal_domains
                    .insert(module.module.clone(), literals);
            } else {
                self.string_literal_domains.remove(&module.module);
            }
            if let Some(heritage) = module.typescript_heritage {
                self.typescript_heritage
                    .insert(module.module.clone(), heritage);
            } else {
                self.typescript_heritage.remove(&module.module);
            }
            if let Some(keys) = module.typescript_record_keys {
                self.typescript_record_keys
                    .insert(module.module.clone(), keys);
            } else {
                self.typescript_record_keys.remove(&module.module);
            }
            if let Some(shape) = module.typescript_record_shape {
                self.typescript_record_shapes
                    .insert(module.module.clone(), shape);
            } else {
                self.typescript_record_shapes.remove(&module.module);
            }
            if let Some(shape) = module.typescript_dictionary_shape {
                self.typescript_dictionary_shapes
                    .insert(module.module.clone(), shape);
            } else {
                self.typescript_dictionary_shapes.remove(&module.module);
            }
            if module.typescript_property_key_record {
                self.property_key_records.insert(module.module.clone());
            } else {
                self.property_key_records.remove(&module.module);
            }
            if let Some(signature) = module.typescript_constructor_signature {
                self.typescript_constructor_signatures
                    .insert(module.module.clone(), signature);
            } else {
                self.typescript_constructor_signatures
                    .remove(&module.module);
            }
            self.typescript_type_programs.remove(&module.module);
            if let Some(program) = module.typescript_type_program {
                self.typescript_type_programs
                    .insert(module.module.clone(), program);
            }
            self.indexed_receiver_lookups.remove(&module.module);
            self.modules.insert(module.module, module.members);
        }
        for application in manifest.method_applications {
            if !open_operations.contains(&application.operation)
                || !seen.contains(&application.input)
            {
                return Err(format!(
                    "invalid TypeScript application for `{}`",
                    application.operation
                ));
            }
            self.method_applications
                .entry(application.operation.clone())
                .or_default()
                .push(application);
        }
        for operation in &open_operations {
            self.typescript_method_programs.remove(operation);
        }
        self.typescript_method_programs.retain(|_, program| {
            program.get("key_arity").is_none()
                || !program
                    .get("receiver")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|owner| seen.contains(owner))
        });
        for (operation, program) in manifest.typescript_method_programs {
            let valid = if let Some(arity) = program.get("key_arity") {
                arity
                    .as_u64()
                    .and_then(|arity| usize::try_from(arity).ok())
                    .is_some_and(|arity| {
                        operation.rsplit_once('.').is_some_and(|(owner, _)| {
                            program.get("receiver").and_then(serde_json::Value::as_str)
                                == Some(owner)
                                && keyed_operations
                                    .get(&operation)
                                    .is_some_and(|keys| keys.contains(&arity))
                        })
                    })
            } else {
                open_operations.contains(&operation)
            };
            if !valid {
                return Err(format!(
                    "invalid TypeScript method program for `{operation}`"
                ));
            }
            self.typescript_method_programs.insert(operation, program);
        }
        self.typescript_type_programs
            .extend(manifest.typescript_literal_method_programs);
        self.typescript_type_programs
            .extend(manifest.typescript_indexed_result_programs);
        for rule in manifest.indexed_receiver_lookups {
            if !seen.contains(&rule.receiver)
                || rule.js_name.is_empty()
                || rule.result_program.as_ref().is_some_and(|name| {
                    rule.result_cases.is_empty()
                        || !self.typescript_type_programs.contains_key(name)
                })
            {
                return Err(format!(
                    "invalid indexed JavaScript receiver `{}`",
                    rule.receiver
                ));
            }
            let entries = self
                .indexed_receiver_lookups
                .entry(rule.receiver.clone())
                .or_default();
            if !entries.contains(&rule) {
                entries.push(rule);
            }
        }
        Ok(())
    }
}
fn omitted_literal_overload(
    adapter: &Member,
    original: &str,
    members: &[Member],
    programs: &BTreeMap<String, serde_json::Value>,
) -> bool {
    adapter.kind == "method"
        && adapter.fixed_key.is_none()
        && adapter.parameters.is_empty()
        && !adapter.optional_method
        && crate::terlan_hir::source_name_to_terlan_identifier(&adapter.js_name) == original
        && members.iter().any(|literal| {
            literal.kind == "method"
                && literal.fixed_key.is_some()
                && literal.fixed_key_prefix.is_empty()
                && literal.parameters.is_empty()
                && literal.js_name == adapter.js_name
                && literal.receiver_type == adapter.receiver_type
                && literal.type_parameters == adapter.type_parameters
                && literal.return_type == adapter.return_type
                && literal.undefined_only == adapter.undefined_only
        })
        && literal_method_result_program(&adapter.return_type)
            .is_some_and(|program| programs.contains_key(&program))
}
