//! Trait-bound and JavaScript-binding refinement for generic templates.

use super::*;

impl CallableTemplates {
    pub(in crate::compiler::native_ir) fn refine_generic_bounds(
        &self,
        template: &CoreFunction,
        substitution: &mut HashMap<String, CoreType>,
    ) {
        self.refine_bound_arguments(
            &template.name,
            &template.generic_params,
            &template.generic_bounds,
            substitution,
        );
    }

    /// Overload resolution runs before specialization and needs the same
    /// output witnesses. Only the signature participates in this operation.
    pub(in crate::compiler::native_ir) fn refine_bound_arguments(
        &self,
        name: &str,
        generics: &[String],
        bounds: &[CoreType],
        substitution: &mut HashMap<String, CoreType>,
    ) {
        for bound in bounds {
            let CoreType::Apply { constructor, .. } = bound else {
                continue;
            };
            if constructor == js_binding_registry::METHOD_APPLICATION_BOUND {
                let required = substitute(bound, generics, substitution);
                refine_typescript_application(&required, generics, substitution);
                continue;
            }
            if RecordFieldBound::from_canonical_name(constructor).is_some() {
                let module = name.rsplit_once('.').map_or("", |(module, _)| module);
                refine_record_field_bound(bound, generics, substitution, |shape, key, kind| {
                    declared_record_field_type(shape, key, kind)
                        .map(|value| self.resolve_declared_alias(value))
                        .or_else(|| self.field_type(shape, key, module))
                });
                continue;
            }
            // An empty collection supplies no element witness. Keep that
            // parameter open until a unique conformance supplies its type.
            let known = |values: &HashMap<String, CoreType>| {
                if values.values().any(|ty| matches!(ty, CoreType::Never)) {
                    let mut concrete = values.clone();
                    concrete.retain(|_, ty| !matches!(ty, CoreType::Never));
                    substitute(bound, generics, &concrete)
                } else {
                    substitute(bound, generics, values)
                }
            };
            let required = known(substitution);
            let Some(candidates) = self
                .conformances
                .get(constructor)
                .or_else(|| self.conformances.get(constructor.rsplit('.').next()?))
            else {
                continue;
            };
            let mut refinements = Vec::new();
            for (candidate_index, candidate) in candidates.iter().enumerate() {
                // Only a known receiver may select a provider. Output-only
                // arguments may be unresolved on either side of the owner.
                if let (Some(position), CoreType::Apply { args, .. }) =
                    (candidate.receiver_position, &required)
                {
                    if args
                        .get(position)
                        .is_none_or(|owner| contains_generic_parameter(owner, generics))
                    {
                        continue;
                    }
                }
                let instantiated = if candidate.generic_params.is_empty() {
                    candidate.instance.clone()
                } else {
                    let fresh_params = candidate
                        .generic_params
                        .iter()
                        .enumerate()
                        .map(|(index, _)| format!("$native_conformance_{candidate_index}_{index}"))
                        .collect::<Vec<_>>();
                    let renaming = candidate
                        .generic_params
                        .iter()
                        .cloned()
                        .zip(fresh_params.iter().cloned().map(CoreType::Named))
                        .collect();
                    let fresh_instance =
                        substitute(&candidate.instance, &candidate.generic_params, &renaming);
                    // Output-only caller binders do not constrain provider
                    // instantiation. The second unification fills them from
                    // the fully instantiated provider head.
                    let unresolved = generics
                        .iter()
                        .filter(|parameter| {
                            matches!(substitution.get(*parameter), None | Some(CoreType::Never))
                        })
                        .cloned()
                        .map(|parameter| (parameter, CoreType::Never))
                        .collect();
                    let candidate_required = substitute(&required, generics, &unresolved);
                    let mut candidate_values = HashMap::new();
                    if unify(
                        &fresh_instance,
                        &candidate_required,
                        &fresh_params,
                        &mut candidate_values,
                    )
                    .is_err()
                        || fresh_params.iter().any(|parameter| {
                            candidate_values
                                .get(parameter)
                                .is_none_or(|value| matches!(value, CoreType::Never))
                        })
                    {
                        continue;
                    }
                    substitute(&fresh_instance, &fresh_params, &candidate_values)
                };
                let mut trial = substitution.clone();
                // Keep the provider's full input when the call supplies only a
                // variant. A failed or ambiguous candidate cannot affect its peers.
                let widened = reconcile_variant_inputs(bound, &instantiated, &mut trial)
                    .then(|| known(&trial));
                // Explicit source arguments may describe open payloads.
                // Keep their binders visible when a concrete implementation
                // supplies checked storage, so unification can refine the
                // output as well as the receiver.
                let required = if instantiated
                    .any_type(crate::compiler::native_ir::dynamic_return::is_scalar_storage)
                {
                    bound
                } else {
                    widened.as_ref().unwrap_or(&required)
                };
                if unify(required, &instantiated, generics, &mut trial).is_ok()
                    && !refinements.iter().any(|existing| existing == &trial)
                {
                    refinements.push(trial);
                }
            }
            if let [refinement] = refinements.as_slice() {
                *substitution = refinement.clone();
            }
        }
    }

    fn resolve_declared_alias(&self, value: CoreType) -> CoreType {
        let mut current = &value;
        let mut seen = HashSet::new();
        while let CoreType::Named(name) = current {
            let Some(alias) = self.nominal_types.get(name) else {
                break;
            };
            if !alias.transparent || !alias.params.is_empty() || !seen.insert(name) {
                break;
            }
            let CoreType::Named(target) = &alias.body else {
                break;
            };
            if !target.contains('.') {
                break;
            }
            current = &alias.body;
        }
        current.clone()
    }
}

fn refine_typescript_application(
    bound: &CoreType,
    generics: &[String],
    substitution: &mut HashMap<String, CoreType>,
) {
    let CoreType::Apply { args, .. } = bound else {
        return;
    };
    let [CoreType::AtomLiteral(operation), receiver, input, output] = args.as_slice() else {
        return;
    };
    let required_receiver = canonical_binding_types(receiver.clone());
    let required_input = canonical_binding_types(input.clone());
    let mut results = js_binding_registry::method_applications(operation)
        .iter()
        .filter_map(|application| {
            let receiver = binding_type(&application.receiver)?;
            let input = binding_type(&application.input)?;
            if receiver == required_receiver && input == required_input {
                binding_type(&application.output)
            } else {
                None
            }
        });
    let Some(result) = results.next() else {
        if let Some(result) = crate::commands::bind::type_projection::evaluate_core_method(
            operation,
            &required_receiver,
            &required_input,
        )
        .as_ref()
        .and_then(declared_value_type)
        {
            let _ = unify(output, &result, generics, substitution);
        }
        return;
    };
    if results.all(|candidate| candidate == result) {
        let _ = unify(output, &result, generics, substitution);
    }
}

pub(in crate::compiler::native_ir) fn binding_type(text: &str) -> Option<CoreType> {
    crate::terlan_typeck::core_type_from_text(text).map(canonical_binding_types)
}

pub(super) fn canonical_binding_types(ty: CoreType) -> CoreType {
    let qualify = |name: String| {
        if js_binding_registry::registry()
            .is_ok_and(|registry| registry.modules.contains_key(&name))
        {
            if let Some(leaf) = name.rsplit('.').next() {
                return format!("{name}.{leaf}");
            }
        }
        name
    };
    match ty {
        CoreType::Named(name) if name == "std.js.String.JsString" => CoreType::String,
        CoreType::Named(name) if name == "std.js.Null" => {
            CoreType::Named("std.js.Null.Null".into())
        }
        CoreType::Named(name) if name == "std.js.Undefined" => {
            CoreType::Named("std.js.Undefined.Undefined".into())
        }
        CoreType::Named(name) => CoreType::Named(qualify(name)),
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: qualify(constructor),
            args: args.into_iter().map(canonical_binding_types).collect(),
        },
        other => other,
    }
}

/// Resolve a directly bound variant input without losing output-only witnesses.
fn reconcile_variant_inputs(
    bound: &CoreType,
    provider: &CoreType,
    trial: &mut HashMap<String, CoreType>,
) -> bool {
    let (CoreType::Apply { args, .. }, CoreType::Apply { args: declared, .. }) = (bound, provider)
    else {
        return false;
    };
    let mut changed = false;
    for (param, expected) in args.iter().zip(declared) {
        let CoreType::Named(name) = param else {
            continue;
        };
        let Some(actual) = trial.get(name) else {
            continue;
        };
        // The conformance catalog expands transparent aliases when their
        // declarations are reachable. Use the checked union membership rule
        // for that form and retain the named Option rule for external heads.
        let covered = match (expected, actual) {
            (CoreType::Union(_), CoreType::Tuple(_) | CoreType::AtomLiteral(_)) => {
                generic_unification::contextual_union_argument(
                    expected.clone(),
                    actual.clone(),
                    &[],
                ) == *expected
            }
            _ => {
                generic_unification::option_payload(expected).is_some()
                    && generic_unification::option_variant(actual).is_some()
                    && unify(expected, actual, &[], &mut HashMap::new()).is_ok()
            }
        };
        if covered {
            trial.insert(name.clone(), expected.clone());
            changed = true;
        }
    }
    changed
}
