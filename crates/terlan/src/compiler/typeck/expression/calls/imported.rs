use super::*;
use crate::terlan_hir::FunctionSignature;

/// Infers a selected imported function call.
///
/// Inputs:
/// - `function_name`: local call name from source, possibly an import alias.
/// - `arguments`: argument types, syntax, names, and explicit type arguments.
/// - `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(Type)` when the local name is a selected function import.
/// - `None` when the local name is not imported as a function.
///
/// Transformation:
/// - Resolves the local import target to its provider module interface, parses
///   the public function signature for the call arity, and reuses ordinary
///   function-call inference so argument mismatches are reported before backend
///   emission.
pub(super) fn infer_syntax_imported_function_call(
    function_name: &str,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let targets = ctx.function_imports.get(function_name)?;
    if targets.len() > 1 {
        let mut matches = Vec::new();
        let mut first_error = None;
        for target in targets {
            let mut trial_subst = subst.clone();
            match infer_one_selected_imported_function_call(
                function_name,
                target,
                arguments,
                ctx,
                &mut trial_subst,
            ) {
                Ok(ty) => matches.push((ty, trial_subst, target)),
                Err(message) => {
                    first_error.get_or_insert_with(|| message.into_message());
                }
            }
        }

        return Some(match matches.len() {
            1 => {
                let (selection, selected_subst, _) = matches.remove(0);
                *subst = selected_subst;
                selection.commit(arguments.call, ctx)
            }
            0 => {
                if let Some(message) = first_error {
                    errors.push(message);
                }
                Type::Dynamic
            }
            _ => {
                let modules = matches
                    .into_iter()
                    .map(|(_, _, target)| format!("{}.{}", target.module, target.function))
                    .collect::<Vec<_>>()
                    .join(", ");
                errors.push(format!(
                    "selected imported function `{function_name}/{}` is ambiguous across {modules}",
                    arguments.types.len()
                ));
                Type::Dynamic
            }
        });
    }

    let target = &targets[0];
    match infer_one_selected_imported_function_call(function_name, target, arguments, ctx, subst) {
        Ok(selection) => Some(selection.commit(arguments.call, ctx)),
        Err(failure) => Some(failure.report(errors)),
    }
}

enum ImportedCall {
    Direct(Box<direct::Selection>),
    Function(
        Type,
        Option<serde_json::Value>,
        crate::terlan_typeck::checked_receiver_calls::HostArrayArguments,
    ),
}

impl ImportedCall {
    fn commit(self, expr: &SyntaxExprOutput, ctx: &ExprInferContext<'_>) -> Type {
        match self {
            Self::Direct(selection) => selection.commit(expr, ctx),
            Self::Function(ty, identity, adapters) => {
                crate::terlan_typeck::checked_receiver_calls::record_host_array_arguments(
                    expr, adapters,
                );
                call_observations::accepted(identity);
                ty
            }
        }
    }
}

fn infer_one_selected_imported_function_call(
    function_name: &str,
    target: &ImportedFunctionTarget,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<ImportedCall, RejectedCall> {
    let SyntaxCallArguments {
        types: arg_types,
        type_args,
        ..
    } = arguments;
    let resolved_module = ctx
        .module_aliases
        .get(&target.module)
        .map(String::as_str)
        .unwrap_or(target.module.as_str());
    require_explicit_process_value_type(resolved_module, &target.function, type_args)?;
    let Some(interface) = ctx.interface_map.get(resolved_module) else {
        let message = missing_imported_function_interface_message(
            resolved_module,
            &target.function,
            ctx.interface_map,
        );
        return Err(spanned_expression_error(target.span, message).into());
    };

    if let Some(selected) = direct::select(
        Some(resolved_module),
        &target.function,
        arguments,
        ctx,
        subst,
    ) {
        return selected
            .map(|selection| ImportedCall::Direct(Box::new(selection)))
            .map_err(Into::into);
    }
    let candidate_signatures =
        interface_function_signatures(interface, &target.function, arg_types.len());
    let contextual_args = contextualize_imported_call_literals(
        arguments,
        &candidate_signatures,
        interface,
        ctx,
        subst,
    );
    let arg_types = contextual_args.as_deref().unwrap_or(arg_types);
    let effective_arg_types = if !candidate_signatures.is_empty() {
        let mut named_errors = Vec::new();
        match complete_defaulted_imported_call_args_for_any_signature(
            function_name,
            SyntaxCallArguments {
                types: arg_types,
                ..arguments
            },
            &candidate_signatures,
            interface,
            ctx,
            subst,
            &mut named_errors,
        ) {
            Some(arg_types) => arg_types,
            None => {
                return Err(named_errors
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| {
                        format!("imported function `{function_name}` arguments did not match")
                    })
                    .into());
            }
        }
    } else {
        arg_types.to_vec()
    };

    match host_array_arguments::infer_interface_call(
        interface,
        &target.function,
        function_name,
        arguments,
        &effective_arg_types,
        ctx,
        subst,
    ) {
        Ok(Some((ty, signature, adapters))) => Ok(ImportedCall::Function(
            ty,
            call_observations::interface_target(interface, signature),
            adapters,
        )),
        Ok(None) => {
            let message = missing_imported_function_message(
                interface,
                &target.function,
                effective_arg_types.len(),
            );
            // Only a missing export invalidates the selected item. An
            // existing name with the wrong arity fails at this invocation.
            if interface
                .functions
                .keys()
                .chain(interface.function_overloads.keys())
                .any(|(name, _)| name == &target.function)
            {
                Err(message.into())
            } else {
                Err(spanned_expression_error(target.span, message).into())
            }
        }
        Err(message) => Err(message),
    }
}

/// Returns public function signatures that accept one imported callable arity.
///
/// Inputs:
/// - `interface`: imported module interface.
/// - `function_name`: provider-side function name.
/// - `arity`: source call argument count.
///
/// Output:
/// - Public interface signatures matching the requested name and supplied
///   arity after considering trailing defaulted parameters.
///
/// Transformation:
/// - Prefers overload metadata and falls back to the compatibility single
///   signature map so named/default validation sees the same surface as
///   imported call inference.
pub(super) fn interface_function_signatures<'a>(
    interface: &'a ModuleInterface,
    function_name: &str,
    arity: usize,
) -> Vec<&'a FunctionSignature> {
    let overloads = interface
        .function_overloads
        .iter()
        .filter(|((name, _), _)| name == function_name)
        .flat_map(|(_, signatures)| signatures.iter())
        .filter(|signature| imported_signature_accepts_arity(signature, arity))
        .collect::<Vec<_>>();
    if !overloads.is_empty() {
        return overloads;
    }

    interface
        .functions
        .iter()
        .filter(|((name, _), signature)| {
            name == function_name && imported_signature_accepts_arity(signature, arity)
        })
        .map(|(_, signature)| signature)
        .collect()
}

/// Checks whether an imported function signature accepts a supplied arity.
///
/// Inputs:
/// - `signature`: imported function signature.
/// - `arity`: source call argument count.
///
/// Output:
/// - `true` when `arity` is between required and full parameter count.
///
/// Transformation:
/// - Computes required parameters from per-parameter default metadata.
fn imported_signature_accepts_arity(signature: &FunctionSignature, arity: usize) -> bool {
    let required = signature
        .params
        .iter()
        .filter(|param| param.default_text.is_none())
        .count();
    signature.public && arity >= required && arity <= signature.params.len()
}

/// Complete a contextualized call in declaration order. Instantiate omitted
/// parameter types in the caller's scope before overload inference.
pub(super) fn complete_defaulted_imported_call_args_for_any_signature(
    display_name: &str,
    arguments: SyntaxCallArguments<'_>,
    signatures: &[&FunctionSignature],
    interface: &ModuleInterface,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Vec<Type>> {
    let SyntaxCallArguments {
        types: arg_types,
        names: arg_names,
        ..
    } = arguments;
    let mut last_errors = Vec::new();
    for signature in signatures {
        let param_names = signature
            .params
            .iter()
            .map(|param| param.name.as_str())
            .collect::<Vec<_>>();
        let mut candidate_errors = Vec::new();
        if !validate_named_call_args(display_name, arg_names, &param_names, &mut candidate_errors) {
            last_errors = candidate_errors;
            continue;
        }
        if !validate_required_defaulted_imported_call_args(
            display_name,
            arg_names,
            signature,
            &mut candidate_errors,
        ) {
            last_errors = candidate_errors;
            continue;
        }
        let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
            last_errors = vec![format!(
                "cannot parse imported function signature {} / {}",
                display_name,
                signature.params.len()
            )];
            continue;
        };
        return Some(complete_function_arguments(
            arg_types,
            arg_names,
            &param_names,
            &scheme,
            ctx,
            subst,
        ));
    }

    errors.extend(last_errors);
    None
}

/// Validates required imported function parameters for default-aware calls.
///
/// Inputs:
/// - `display_name`: call-site function name used in diagnostics.
/// - `arg_names`: optional source names parallel to supplied arguments.
/// - `signature`: imported function signature.
/// - `errors`: output diagnostics.
///
/// Output:
/// - `true` when every required parameter is supplied.
///
/// Transformation:
/// - Computes supplied declaration slots and rejects any non-defaulted
///   parameter missing from the call site.
fn validate_required_defaulted_imported_call_args(
    display_name: &str,
    arg_names: &[Option<String>],
    signature: &FunctionSignature,
    errors: &mut Vec<String>,
) -> bool {
    let param_names = signature
        .params
        .iter()
        .map(|param| param.name.as_str())
        .collect::<Vec<_>>();
    let supplied = supplied_named_parameter_slots(arg_names, &param_names);
    for (index, parameter) in signature.params.iter().enumerate() {
        if parameter.default_text.is_none() && !supplied.contains(&index) {
            errors.push(format!(
                "missing required argument `{}` for call to `{}`",
                parameter.name, display_name
            ));
        }
    }

    errors.is_empty()
}
