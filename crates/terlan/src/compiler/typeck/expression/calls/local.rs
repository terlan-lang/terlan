use super::*;

fn report_local(
    failure: RejectedArgument,
    arguments: SyntaxCallArguments<'_>,
    symbol: Option<&FunctionSymbol>,
    errors: &mut Vec<String>,
) -> Type {
    match failure {
        CallFailure::Call(message) => {
            errors.push(message);
            Type::Dynamic
        }
        CallFailure::Argument((slot, result), message) => {
            let name = symbol
                .and_then(|s| s.params.get(slot))
                .map(|p| p.name.as_str());
            errors.push(arguments.argument_error(slot, name, message));
            *result
        }
    }
}

/// Infers a local named call.
///
/// Inputs:
/// - `function_name`: call target without a remote qualifier.
/// - `arguments`: argument types, syntax, names, and explicit type arguments.
/// - `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Resolved local call return type.
///
/// Transformation:
/// - Checks constructors, local functions, imports, aliases, trait shorthands,
///   receiver forms, and intrinsics in source-call priority order.
pub(super) fn infer_syntax_local_call(
    function_name: &str,
    arguments: SyntaxCallArguments<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let SyntaxCallArguments {
        types: arg_types,
        type_args,
        names: arg_names,
        ..
    } = arguments;
    if let Some(scheme) = builtin_call(function_name, arg_types.len()) {
        if let Err(message) = infer_function_with_explicit_type_args(
            &scheme,
            Some(function_name),
            arg_types,
            type_args,
            ctx,
            subst,
        ) {
            errors.push(message);
        }
        return scheme.ret;
    }

    if let Some(ty) =
        infer_syntax_imported_function_call(function_name, arguments, ctx, subst, errors)
    {
        return ty;
    }

    if let Some(selected) = direct::select(None, function_name, arguments, ctx, subst) {
        return match selected {
            Ok(selection) => selection.commit(arguments.call, ctx),
            Err(error) => {
                errors.push(error);
                Type::Dynamic
            }
        };
    }

    let exact_local_symbol = ctx
        .local_fns
        .get(&(function_name.to_string(), arg_types.len()));
    if exact_local_symbol.is_none() {
        if let Some(symbol) = ctx.call_arities.defaulted(function_name, arg_types.len()) {
            let param_names = symbol
                .params
                .iter()
                .map(|param| param.name.as_str())
                .collect::<Vec<_>>();
            if !validate_call_arguments(
                function_name,
                arg_names,
                &param_names,
                RequiredArguments::Function(&symbol.params),
                errors,
            ) {
                return Type::Dynamic;
            }
            if let Some(scheme) = local_contract(symbol, ctx) {
                let qualified;
                let arg_types = if symbol.receiver_method {
                    qualified = receiver_arguments(arg_types, ctx);
                    &qualified
                } else {
                    arg_types
                };
                let effective_arg_types = complete_function_arguments(
                    arg_types,
                    arg_names,
                    &param_names,
                    &scheme,
                    ctx,
                    subst,
                );
                match infer_declared_call(
                    &scheme,
                    Some(function_name),
                    &effective_arg_types,
                    type_args,
                    ctx,
                    subst,
                ) {
                    Ok(ty) => {
                        call_observations::local(ctx.current_module, function_name, &scheme);
                        return ty;
                    }
                    Err(failure) => return report_local(failure, arguments, Some(symbol), errors),
                }
            }
        }
    }

    let effective_arg_types = if let Some(symbol) = exact_local_symbol {
        let param_names = symbol
            .params
            .iter()
            .map(|param| param.name.as_str())
            .collect::<Vec<_>>();
        if !validate_named_call_args(function_name, arg_names, &param_names, errors) {
            return Type::Dynamic;
        }
        let Some(ordered) = reorder_named_call_arg_types(arg_types, arg_names, &param_names) else {
            errors.push(format!(
                "incomplete named arguments for call to `{function_name}`"
            ));
            return Type::Dynamic;
        };
        if symbol.receiver_method {
            receiver_arguments(&ordered, ctx)
        } else {
            ordered
        }
    } else {
        arg_types.to_vec()
    };

    if let Some(schemes) = ctx
        .signatures
        .get(&(function_name.to_string(), effective_arg_types.len()))
    {
        match infer_function_scheme_overload_with_selection(
            schemes,
            function_name,
            &effective_arg_types,
            type_args,
            ctx,
            subst,
        ) {
            Ok((ty, scheme)) => {
                call_observations::local(ctx.current_module, function_name, scheme);
                return ty;
            }
            Err(failure) => return report_local(failure, arguments, exact_local_symbol, errors),
        }
    }

    if let Some(symbol) = ctx
        .local_fns
        .get(&(function_name.to_string(), effective_arg_types.len()))
    {
        if let Some(scheme) = local_symbol_scheme(symbol, ctx) {
            match infer_declared_call(
                &scheme,
                Some(function_name),
                &effective_arg_types,
                type_args,
                ctx,
                subst,
            ) {
                Ok(ty) => {
                    call_observations::local(ctx.current_module, function_name, &scheme);
                    return ty;
                }
                Err(failure) => return report_local(failure, arguments, Some(symbol), errors),
            }
        }
    }

    // A name can denote several local overloads. Check their accepted counts
    // only after imports, exact calls and omitted defaults have been resolved.
    let arity = arg_types.len();
    let message = if let Some(message) = local_arity_error(function_name, arity, ctx) {
        message
    } else if is_removed_implicit_builtin_call(function_name, arity) {
        format!(
            "`{function_name}/{arity}` is not part of the implicit prelude; import or define it explicitly"
        )
    } else if arguments
        .locals
        .get(function_name)
        .is_some_and(|ty| matches!(apply_subst(ty, subst), Type::Dynamic))
    {
        function_value::DYNAMIC_CALL.to_string()
    } else {
        format!("unknown function {function_name}/{arity}")
    };
    errors.push(spanned_expression_error(
        arguments.call.span.into(),
        message,
    ));
    Type::Dynamic
}

/// Contextual expressions and delayed callbacks must agree on which
/// declaration owns omitted parameters. Never pick an arbitrary overload.
pub(super) fn contextual_local_call<'a>(
    name: &str,
    arity: usize,
    ctx: &'a ExprInferContext<'_>,
) -> Option<(&'a FunctionSymbol, std::borrow::Cow<'a, FunctionScheme>)> {
    let symbol = ctx
        .local_fns
        .get(&(name.to_owned(), arity))
        .or_else(|| ctx.call_arities.defaulted(name, arity))?;
    Some((symbol, local_contract(symbol, ctx)?))
}

/// A checked signature preserves the declaring module's aliases and bounds.
/// Only symbols without a checked scheme need reconstruction.
fn local_contract<'a>(
    symbol: &FunctionSymbol,
    ctx: &'a ExprInferContext<'_>,
) -> Option<std::borrow::Cow<'a, FunctionScheme>> {
    use std::borrow::Cow;
    match ctx
        .signatures
        .get(&(symbol.name.clone(), symbol.arity))
        .map(Vec::as_slice)
    {
        Some([scheme]) if !symbol.receiver_method => Some(Cow::Borrowed(scheme)),
        Some(_) if !symbol.receiver_method => None,
        _ => local_symbol_scheme(symbol, ctx).map(Cow::Owned),
    }
}

/// A qualified constructor in its own module produces the owner's full
/// path. Normalize both sides of a direct receiver call as dot syntax does.
fn receiver_arguments(args: &[Type], ctx: &ExprInferContext) -> Vec<Type> {
    args.iter()
        .map(|ty| qualify_imported_named_heads(ty, ctx))
        .collect()
}

/// In a direct call the first argument supplies the receiver. Use the same
/// resolved declaration as dot syntax so aliases, bounds and linked type
/// variables survive. HIR stores the first local declaration for each arity.
pub(super) fn local_symbol_scheme(
    symbol: &FunctionSymbol,
    ctx: &ExprInferContext,
) -> Option<FunctionScheme> {
    if symbol.receiver_method {
        let key = (symbol.name.clone(), symbol.arity.checked_sub(1)?);
        let method = ctx
            .receiver_methods
            .get(&key)?
            .iter()
            .find(|method| method.imported_from.is_none())?;
        return Some(receiver_call_scheme(method, ctx));
    }
    parse_symbol_scheme(symbol)
}

fn local_arity_error(name: &str, supplied: usize, ctx: &ExprInferContext) -> Option<String> {
    let mut accepted = std::collections::BTreeSet::new();
    for ((candidate, _), symbol) in ctx.local_fns {
        if candidate == name && !symbol.receiver_method {
            accepted.extend(parameter_arities(&symbol.params));
        }
    }
    if accepted.is_empty() || accepted.contains(&supplied) {
        return None;
    }
    let counts = accepted
        .into_iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(" or ");
    let noun = if counts == "1" {
        "argument"
    } else {
        "arguments"
    };
    Some(format!(
        "wrong arity for `{name}`: expected {counts} {noun}, found {supplied}"
    ))
}
