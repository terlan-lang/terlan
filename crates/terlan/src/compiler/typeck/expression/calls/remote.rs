use super::*;
use crate::terlan_hir::FunctionSignature;

/// Infers an explicit remote call.
///
/// Inputs:
/// - `expr`: call expression with a remote qualifier.
/// - `arg_types`: inferred argument types.
/// - `type_args`: explicit generic call arguments from `Module.fun[Type](...)`.
/// - `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Resolved remote call return type.
///
/// Transformation:
/// - Resolves imported modules, trait calls, target intrinsics, and interface
///   functions before falling back to dynamic typing with diagnostics.
pub(super) fn infer_syntax_remote_call(
    module_name: &str,
    function_name: &str,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let SyntaxCallArguments {
        types: arg_types,
        type_args,
        ..
    } = arguments;
    let trait_remote_name = remote_head(module_name);
    let resolved_module_name = ctx
        .module_aliases
        .get(trait_remote_name)
        .map(String::as_str)
        .unwrap_or(trait_remote_name);
    if let Err(message) =
        require_explicit_process_value_type(resolved_module_name, function_name, type_args)
    {
        errors.push(message);
        return Type::Dynamic;
    }

    if resolved_module_name == "Html" && function_name == "raw" {
        if arg_types.len() != 1 {
            errors.push(format!(
                "function arity mismatch: expected 1 args, found {}",
                arg_types.len()
            ));
            return Type::Dynamic;
        }
        if let Err(message) = unify(&Type::Binary, &arg_types[0], subst) {
            errors.push(message);
        }
        return Type::Named {
            module: None,
            name: "Html".to_string(),
            args: vec![Type::Dynamic],
        };
    }

    let trait_key = (resolved_module_name.to_string(), function_name.to_string());
    if ctx.trait_method_calls.contains_key(&trait_key) {
        errors.push(format!(
            "trait `{}` is not callable; invoke `{}` through a receiver value",
            resolved_module_name, function_name
        ));
        return Type::Dynamic;
    }
    if let Some(interface) = ctx.interface_map.get(resolved_module_name) {
        if let Some(selected) = direct::select(
            Some(resolved_module_name),
            function_name,
            arguments,
            ctx,
            subst,
        ) {
            return match selected {
                Ok(selection) => selection.commit(arguments.call, ctx),
                Err(error) => {
                    errors.push(error);
                    Type::Dynamic
                }
            };
        }
        let candidate_signatures =
            interface_function_signatures(interface, function_name, arg_types.len());
        let contextual_args = contextualize_imported_call_literals(
            arguments,
            &candidate_signatures,
            interface,
            ctx,
            subst,
        );
        let arg_types = contextual_args.as_deref().unwrap_or(arg_types);
        let effective_arg_types = if !candidate_signatures.is_empty() {
            let mut default_errors = Vec::new();
            match complete_defaulted_imported_call_args_for_any_signature(
                &format!("{}.{}", resolved_module_name, function_name),
                SyntaxCallArguments {
                    types: arg_types,
                    ..arguments
                },
                &candidate_signatures,
                interface,
                ctx,
                subst,
                &mut default_errors,
            ) {
                Some(completed) => completed,
                None => {
                    errors.extend(default_errors);
                    return Type::Dynamic;
                }
            }
        } else {
            arg_types.to_vec()
        };
        match host_array_arguments::infer_interface_call(
            interface,
            function_name,
            &format!("{}.{}", resolved_module_name, function_name),
            arguments,
            &effective_arg_types,
            ctx,
            subst,
        ) {
            Ok(Some((ty, signature, adapters))) => {
                crate::terlan_typeck::checked_receiver_calls::record_host_array_arguments(
                    arguments.call,
                    adapters,
                );
                call_observations::accepted(call_observations::interface_target(
                    interface, signature,
                ));
                return ty;
            }
            Ok(None) => {}
            Err(failure) => return failure.report(errors),
        }
        if let Some((constructor_name, schemes)) =
            remote_constructor_schemes(interface, function_name, ctx)
        {
            if let Some(constructed) = infer_constructor_schemes(
                constructor_name,
                &schemes,
                arg_types,
                arguments.call,
                ctx,
                subst,
                errors,
            ) {
                let interface_aliases = interface_type_aliases(interface);
                return expand_type_aliases(&constructed, &interface_aliases);
            }
        }
        let interface_aliases = interface_type_aliases(interface);
        let qualified_alias_name = format!("{}.{}", resolved_module_name, function_name);
        let mut qualified_aliases = interface_aliases.clone();
        if let Some(alias) = interface_aliases.get(function_name) {
            qualified_aliases.insert(qualified_alias_name.clone(), alias.clone());
        }
        if let Some(schemes) =
            alias_constructor_call_schemes(&qualified_alias_name, &qualified_aliases)
        {
            if let Some(constructed) = infer_constructor_schemes(
                function_name,
                &schemes,
                arg_types,
                arguments.call,
                ctx,
                subst,
                errors,
            ) {
                return expand_type_aliases(&constructed, &qualified_aliases);
            }
        }
        if function_name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
            && resolved_module_name != ctx.current_module
            && interface.opaque_types.contains(function_name)
        {
            errors.push(format!(
                "cannot construct opaque type {}.{} outside defining module",
                resolved_module_name, function_name
            ));
            return Type::Dynamic;
        }
    }

    if is_constructor_name(function_name) {
        errors.push(format!(
            "unknown constructor {}.{} / {}",
            resolved_module_name,
            function_name,
            arg_types.len()
        ));
        return Type::Dynamic;
    }

    if resolved_module_name == "Group" && function_name == "broadcast" && arg_types.len() == 2 {
        if let Type::Named {
            name,
            args: group_args,
            ..
        } = &arg_types[0]
        {
            if name == "Group" && group_args.len() == 1 {
                if let Err(message) = unify(&group_args[0], &arg_types[1], subst) {
                    let expected = alias_name_for_type(&group_args[0], ctx.aliases)
                        .unwrap_or_else(|| pretty_type(&group_args[0]));
                    errors.push(format!(
                        "expected {} found {}",
                        expected,
                        pretty_type(&arg_types[1])
                    ));
                    let _ = message;
                }
            }
        }
        return Type::LiteralAtom("ok".to_string());
    }

    if (resolved_module_name == "Route" || resolved_module_name.ends_with(".Route"))
        && function_name == "to_path"
        && arg_types.len() == 1
    {
        return Type::Binary;
    }

    errors.push(unresolved_remote_call_message(
        resolved_module_name,
        function_name,
        arg_types.len(),
        ctx,
    ));
    Type::Dynamic
}

/// Preserves literal argument types required by generated bounds.
pub(super) fn contextualize_imported_call_literals(
    arguments: SyntaxCallArguments<'_>,
    candidates: &[&FunctionSignature],
    interface: &ModuleInterface,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    if candidates.is_empty()
        || candidates.iter().any(|signature| {
            signature.generic_bounds.is_empty()
                && signature
                    .generic_params
                    .iter()
                    .all(|param| !param.contains("=>"))
        })
    {
        return None;
    }
    let mut types = None;
    let schemes = std::cell::OnceCell::new();
    for (index, (ty, expression)) in arguments
        .types
        .iter()
        .zip(arguments.expressions)
        .enumerate()
    {
        if !matches!(
            expression.kind,
            SyntaxExprKind::Binary
                | SyntaxExprKind::Map
                | SyntaxExprKind::Fun
                | SyntaxExprKind::Call
                | SyntaxExprKind::Tuple
                | SyntaxExprKind::List
                | SyntaxExprKind::Array
        ) {
            continue;
        }
        let name = arguments.names.get(index).and_then(Option::as_deref);
        let schemes = schemes.get_or_init(|| {
            candidates
                .iter()
                .map(|signature| parse_interface_signature(signature, interface, ctx.aliases))
                .collect::<Vec<_>>()
        });
        let all_params = |check: &mut dyn FnMut(&FunctionScheme, &Type) -> bool| {
            candidates.iter().zip(schemes).all(|(signature, scheme)| {
                let slot = match name {
                    Some(name) => signature
                        .params
                        .iter()
                        .position(|parameter| parameter.name == name),
                    None => Some(index),
                };
                scheme.as_ref().zip(slot).is_some_and(|(scheme, slot)| {
                    scheme
                        .params
                        .get(slot)
                        .is_some_and(|param| check(scheme, param))
                })
            })
        };
        let mut widened_fields = None;
        if arguments.type_args.is_empty()
            && all_params(&mut |scheme, param| {
                let Some(fields) = const_method_parameter(scheme, param, ctx) else {
                    return false;
                };
                if widened_fields.is_some_and(|previous| previous != fields) {
                    return false;
                }
                widened_fields = Some(fields);
                true
            })
        {
            let narrowed = const_method_argument_type(
                expression,
                ty,
                arguments.locals,
                ctx,
                subst,
                widened_fields.unwrap_or_default(),
            );
            if narrowed != *ty {
                types.get_or_insert_with(|| arguments.types.to_vec())[index] = narrowed;
            }
        } else if *ty == Type::Binary
            && expression.kind == SyntaxExprKind::Binary
            && all_params(&mut |scheme, param| is_key_argument(scheme, param, ctx))
        {
            if let Some(literal) = expression
                .text
                .as_deref()
                .and_then(|text| serde_json::from_str::<String>(text).ok())
            {
                types.get_or_insert_with(|| arguments.types.to_vec())[index] =
                    Type::LiteralAtom(literal);
            }
        }
    }
    types
}

/// Infers the compiler-owned zero-value `Memory.layout_of[T]()` operation.
///
/// The inspected type cannot be inferred from value parameters or the
/// non-generic `Layout` return type, so this intrinsic validates and consumes
/// its explicit type argument before ordinary interface-function inference.
pub(super) fn infer_memory_layout_of(
    arg_types: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    errors: &mut Vec<String>,
) -> Type {
    if !arg_types.is_empty() {
        errors.push(format!(
            "wrong arity for std.core.Memory.layout_of: expected 0 args, found {}",
            arg_types.len()
        ));
        return Type::Dynamic;
    }
    let [type_arg] = type_args else {
        errors.push(format!(
            "wrong type-argument arity for std.core.Memory.layout_of: expected 1 type arg, found {}",
            type_args.len()
        ));
        return Type::Dynamic;
    };
    let mut vars = HashMap::new();
    let mut next_var = 0usize;
    let mut alias_names = ctx.aliases.keys().cloned().collect::<HashSet<_>>();
    alias_names.extend(ctx.imported_type_names.keys().cloned());
    if parse_type_expr(&type_arg.text, &alias_names, &mut vars, &mut next_var).is_none() {
        errors.push(format!(
            "invalid type argument `{}` for std.core.Memory.layout_of",
            type_arg.text
        ));
        return Type::Dynamic;
    }
    Type::Named {
        module: Some("std.core.Memory".to_string()),
        name: "Layout".to_string(),
        args: Vec::new(),
    }
}

/// Builds a diagnostic for an unresolved qualified call.
///
/// Inputs:
/// - `module_name`: resolved remote module head from the call.
/// - `function_name`: function segment from the qualified call.
/// - `arity`: number of supplied call arguments.
/// - `ctx`: expression inference context containing loaded interfaces.
///
/// Output:
/// - Human-facing diagnostic explaining whether the module or function is
///   missing.
///
/// Transformation:
/// - Distinguishes an unknown module from a known module with no matching
///   public function so compiler diagnostics catch issues that would otherwise
///   lower into backend-specific runtime failures.
fn unresolved_remote_call_message(
    module_name: &str,
    function_name: &str,
    arity: usize,
    ctx: &ExprInferContext,
) -> String {
    if ctx.interface_map.contains_key(module_name) {
        format!(
            "module `{}` has no public function `{}/{}`",
            module_name, function_name, arity
        )
    } else {
        format!(
            "cannot resolve module `{}` for call `{}.{}/{}`",
            module_name, module_name, function_name, arity
        )
    }
}

/// Checks whether a trait candidate can own the current call.
///
/// Inputs:
/// - `candidate`: resolved trait method candidate with concrete impl type args.
/// - `arg_types`: inferred source-visible call argument types.
/// - `ctx`: expression inference context containing alias expansion rules.
/// - `subst`: current type-variable substitution table.
///
/// Output:
/// - `true` when the candidate has no owner type information, when its
///   specialized first parameter unifies with the call's first argument type,
///   or when its implementation owner unifies with that argument type.
/// - `false` when a different concrete conformance owns the method.
///
/// Transformation:
/// - Uses cloned substitution tables and transparent alias expansion to filter
///   trait method candidates before ambiguity counting. Specialized parameter
///   matching handles higher-kinded impls such as `Functor[Option]`, while the
///   owner fallback keeps imported multi-conformance traits such as
///   `std.core.String.Show` from treating `Show[Int]`, `Show[Bool]`, and
///   `Show[String]` as simultaneous matches for one receiver/value argument.
pub(crate) fn trait_method_candidate_matches_call(
    candidate: &ResolvedTraitMethod,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    // Candidate schemes and caller locals have independent variable namespaces.
    // Freshen the owner with the method before testing either shape against the caller.
    let mut scheme = candidate.scheme.clone();
    scheme.params.extend(candidate.owner_type().cloned());
    let floor = ctx.fresh_start(next_function_type_var(arg_types, subst));
    let instantiated = ctx.instantiate_function(&scheme, floor);
    if let (Some(first_param_type), Some(first_arg_type)) = (
        instantiated
            .params
            .first()
            .filter(|_| !candidate.scheme.params.is_empty()),
        arg_types.first(),
    ) {
        let mut trial_subst = subst.clone();
        if unify(first_param_type, first_arg_type, &mut trial_subst).is_ok() {
            return true;
        }
        let param_expanded = expand_type_aliases(first_param_type, ctx.aliases);
        let arg_expanded = expand_type_aliases(first_arg_type, ctx.aliases);
        let mut expanded_subst = subst.clone();
        if unify(&param_expanded, &arg_expanded, &mut expanded_subst).is_ok() {
            return true;
        }
        let param_qualified = qualify_imported_named_heads(first_param_type, ctx);
        let arg_qualified = qualify_imported_named_heads(first_arg_type, ctx);
        let mut qualified_subst = subst.clone();
        if unify(&param_qualified, &arg_qualified, &mut qualified_subst).is_ok() {
            return true;
        }
    }

    let Some(owner_type) = candidate
        .owner_type()
        .and_then(|_| instantiated.params.last())
    else {
        return true;
    };
    let Some(first_arg_type) = arg_types.first() else {
        return true;
    };

    let mut trial_subst = subst.clone();
    if unify(owner_type, first_arg_type, &mut trial_subst).is_ok() {
        return true;
    }
    let owner_expanded = expand_type_aliases(owner_type, ctx.aliases);
    let arg_expanded = expand_type_aliases(first_arg_type, ctx.aliases);
    if unify(&owner_expanded, &arg_expanded, &mut trial_subst).is_ok() {
        return true;
    }
    let owner_qualified = qualify_imported_named_heads(owner_type, ctx);
    let arg_qualified = qualify_imported_named_heads(first_arg_type, ctx);
    let mut qualified_subst = subst.clone();
    unify(&owner_qualified, &arg_qualified, &mut qualified_subst).is_ok()
}

/// Keep obsolete qualified trait calls on the receiver-only diagnostic path.
fn remote_head(remote: &str) -> &str {
    let Some((head, raw)) = remote.split_once('[') else {
        return remote;
    };
    let Some(arg) = raw.strip_suffix(']') else {
        return remote;
    };
    if head.trim().is_empty() || arg.trim().is_empty() || arg.contains(',') {
        return remote;
    }
    head.trim()
}

/// Resolve imported and local identities before comparing call arguments.
pub(crate) fn qualify_imported_named_heads(ty: &Type, ctx: &ExprInferContext<'_>) -> Type {
    qualify_in_scope(ty, ctx.imported_type_names, Some(ctx.current_module))
}

/// Only report a failed obligation if no applicable overload remains.
pub(in super::super) enum CandidateFailure {
    Mismatch,
    Evidence(String),
}

impl ResolvedTraitMethod {
    fn owner_type(&self) -> Option<&Type> {
        match self.receiver_position {
            Some(position) => self.impl_type_args.get(position),
            None if !self.has_receiver => self.impl_type_args.first(),
            None => self.scheme.params.first(),
        }
    }

    /// Use the same nominal identities for receiver, qualified and indexed
    /// calls. Interface text uses a short public path for a module's primary
    /// type, including when nested in a return value or generic bound.
    pub(in super::super) fn infer_call(
        &self,
        trait_name: &str,
        method: Option<(&str, &[SyntaxTypeOutput])>,
        args: &[Type],
        ctx: &ExprInferContext<'_>,
        subst: &mut HashMap<TypeVarId, Type>,
    ) -> Result<Type, CandidateFailure> {
        let mut qualified = self.scheme.clone();
        qualified.qualify_method_types(ctx);
        let function_name = method.map(|(name, _)| name);
        if !indexing::accepts_index_arguments(
            &self.dispatch_trait_name,
            function_name,
            args,
            &qualified.params,
            ctx,
        ) {
            return Err(CandidateFailure::Mismatch);
        }
        let result = function_inference::infer_receiver_call(
            &qualified,
            function_name,
            args,
            method.map_or(&[], |(_, types)| types),
            ctx,
            subst,
        )
        .map_err(|_| CandidateFailure::Mismatch)?;
        if self.has_receiver && self.impl_type_args.len() == 1 {
            if let Some(first) = args.first() {
                let owner = expand_type_aliases(&apply_subst(first, subst), ctx.aliases);
                function_inference::check_owner_evidence(
                    trait_name,
                    &owner,
                    function_name.unwrap_or("expression"),
                    ctx,
                )
                .map_err(CandidateFailure::Evidence)?;
            }
        }
        Ok(result)
    }
}
