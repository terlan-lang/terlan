use super::*;

/// Infers a variable-like expression.
///
/// Inputs:
/// - `name`: source identifier.
/// - `locals`: local binding type environment.
/// - `ctx`: module inference context with implicit values and imports.
///
/// Output:
/// - The resolved local, alias, intrinsic value, function-value, import, or
///   type, or `None` for an unresolved name.
///
/// Transformation:
/// - Tries local bindings first, then singleton aliases, built-ins, unique
///   local functions, and imported file/markdown bindings.
pub(super) fn infer_syntax_var(
    name: &str,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
) -> Option<Type> {
    // Syntax output represents canonical Boolean literals as variable-like names.
    if matches!(name, "true" | "false") {
        return Some(Type::Bool);
    }
    locals
        .get(name)
        .cloned()
        .or_else(|| infer_singleton_alias_value(name, ctx))
        .or_else(|| infer_implicit_unit_value(name))
        .or_else(|| infer_implicit_type_value(name))
        .or_else(|| match named_function_schemes(name, ctx, None) {
            Ok(schemes) => match schemes.as_slice() {
                [] => None,
                [scheme] => Some(unconstrained_context(name, scheme, ctx, errors)),
                _ => {
                    errors.push(format!(
                        "function value `{name}` is ambiguous without an expected function type"
                    ));
                    Some(Type::Dynamic)
                }
            },
            Err(message) => {
                errors.push(message);
                Some(Type::Dynamic)
            }
        })
        .or_else(|| ctx.file_imports.get(name).map(|_| Type::Binary))
        .or_else(|| {
            ctx.markdown_imports.get(name).map(|_| Type::Named {
                module: None,
                name: "Markdown".to_string(),
                args: Vec::new(),
            })
        })
}

/// Keep the scheme, including the obligations on its parameters, until
/// the caller supplies the callback domain and return type.
fn named_function_schemes(
    name: &str,
    ctx: &ExprInferContext<'_>,
    arity: Option<usize>,
) -> Result<Vec<FunctionScheme>, String> {
    let imports = match arity {
        Some(arity) => ctx.function_imports.for_call(name, arity),
        None => ctx.function_imports.by_name.get(name).map(Vec::as_slice),
    };
    if let Some(targets) = imports {
        if arity.is_none() && ctx.function_imports.overlaps_local(name) {
            return Err(format!(
                "function value `{name}` is ambiguous without an expected function type"
            ));
        }
        let [target] = targets else {
            return Err(format!("function value `{name}` has ambiguous imports"));
        };
        let module = ctx
            .module_aliases
            .get(&target.module)
            .unwrap_or(&target.module);
        let Some(interface) = ctx.interface_map.get(module) else {
            return Ok(Vec::new());
        };
        return ctx
            .contracts
            .public(interface, &target.function, None)
            .into_iter()
            .map(|signature| {
                ctx.contracts
                    .scheme(interface, signature)
                    .map(std::borrow::Cow::into_owned)
                    .ok_or_else(|| {
                        format!(
                            "cannot parse imported function signature {module}.{} / {}",
                            target.function,
                            signature.params.len()
                        )
                    })
            })
            .collect();
    }
    Ok(ctx
        .signatures
        .iter()
        .filter(|((candidate, _), _)| candidate == name)
        .flat_map(|(_, schemes)| schemes.iter().cloned())
        .collect())
}

/// Defer both overloaded and bounded references until sibling arguments
/// have supplied the expected callback type. Lexical values take precedence.
pub(super) fn contextual_reference(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    arity: Option<usize>,
) -> Option<Vec<FunctionScheme>> {
    if expr.kind != SyntaxExprKind::Var {
        return None;
    }
    let name = expr.text.as_deref()?;
    if locals.contains_key(name) || is_constructor_name(name) {
        return None;
    }
    let schemes = named_function_schemes(name, ctx, arity).ok()?;
    if ctx.function_imports.overlaps_local(name) {
        return Some(schemes);
    }
    match schemes.as_slice() {
        [] => None,
        [scheme] if scheme.bounds.is_empty() => None,
        _ => Some(schemes),
    }
}

/// Without an expected callable type the scheme must hold for every
/// instantiation. Do not silently erase the bound from an alias or capture.
pub(super) fn unconstrained_context(
    name: &str,
    scheme: &FunctionScheme,
    ctx: &ExprInferContext<'_>,
    errors: &mut Vec<String>,
) -> Type {
    if scheme
        .bounds
        .iter()
        .any(|bound| requires_js_specialization(&bound.trait_name, ctx))
    {
        errors.push(format!(
            "function value `{name}` requires a checked callable specialization"
        ));
        return Type::Dynamic;
    }
    let fresh = ctx.instantiate_function(scheme, 0);
    if let Err(message) = check_function_bounds(&fresh, Some(name), ctx, &HashMap::new()) {
        errors.push(message);
        return Type::Dynamic;
    }
    Type::Function {
        params: fresh.params,
        ret: Box::new(fresh.ret),
    }
}

/// Resolve each overload independently. Commit substitutions only after
/// the callback type and all constraints on its arguments have matched.
pub(super) fn contextual_candidate(
    scheme: &FunctionScheme,
    name: &str,
    expected: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Option<Type>, String> {
    let (Type::Function { params, .. } | Type::Callable { params, .. }) = expected else {
        return Ok(None);
    };
    let fresh = ctx.instantiate_function(scheme, 0);
    let candidate = Type::Function {
        params: fresh.params.clone(),
        ret: Box::new(fresh.ret.clone()),
    };
    let mut trial = subst.clone();
    if unify(expected, &candidate, &mut trial).is_err() {
        trial = subst.clone();
        let actual = expand_type_aliases(&candidate, ctx.aliases);
        let expected = expand_type_aliases(expected, ctx.aliases);
        if unify(&expected, &actual, &mut trial).is_err() {
            return Ok(None);
        }
    }
    check_function_call_bounds(&fresh, Some(name), params, ctx, &trial).map_err(|failure| {
        match failure {
            CallFailure::Call(message) | CallFailure::Argument(_, message) => message,
        }
    })?;
    *subst = trial;
    Ok(Some(candidate))
}

/// Checks whether a name has constructor spelling.
///
/// Inputs:
/// - `name`: source identifier.
///
/// Output:
/// - `true` when the identifier starts with an uppercase ASCII character.
///
/// Transformation:
/// - Uses spelling only; semantic constructor validation happens elsewhere.
pub(crate) fn is_constructor_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_uppercase())
}

/// Infers a bare singleton type alias used as a value expression.
///
/// Inputs:
/// - `name`: source identifier from a variable expression.
/// - `ctx`: expression inference context containing local aliases, selected
///   imported aliases, and provider interfaces.
///
/// Output:
/// - The alias representation type for zero-payload aliases such as
///   `None = Atom["none"]` or `Unit = Atom["unit"]`.
/// - `None` for aliases that carry associated values, non-alias names, opaque
///   aliases, or unresolved imports.
///
/// Transformation:
/// - Resolves local aliases directly from the merged alias map.
/// - Resolves selected imported aliases through their provider interface, then
///   qualifies any provider-local type references before returning the expanded
///   singleton representation.
pub(in crate::compiler::typeck) fn infer_singleton_alias_value(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    if let Some(alias) = ctx.aliases.get(name) {
        return singleton_alias_value_type(alias, ctx.aliases);
    }

    let imported = ctx.constructor_aliases.get(name)?;
    let interface = ctx.interface_map.get(imported.module.as_deref()?)?;
    let interface_aliases = interface_type_aliases(interface);
    let alias = interface_aliases.get(&imported.name)?;
    let qualified_names = interface_qualified_type_names(interface);
    singleton_alias_value_type(alias, &interface_aliases)
        .map(|ty| qualify_type_names(&ty, &qualified_names))
}

/// A qualified singleton must satisfy the same export, opacity and
/// payload constraints during inference and Core lowering.
pub(in crate::compiler::typeck) fn exported_singleton_atom(
    interface: &ModuleInterface,
    member: &str,
    aliases: &HashMap<String, TypeAlias>,
) -> Option<String> {
    if !interface.public_types.contains(member) || interface.opaque_types.contains(member) {
        return None;
    }
    let alias = aliases.get(&format!("{}.{member}", interface.module))?;
    let Type::LiteralAtom(atom) = singleton_alias_value_type(alias, aliases)? else {
        return None;
    };
    public_function_signatures(interface, member, None)
        .is_empty()
        .then_some(atom)
}

/// Returns the value type represented by a zero-payload transparent alias.
///
/// Inputs:
/// - `alias`: transparent type alias candidate.
/// - `aliases`: alias environment used to expand the candidate body.
///
/// Output:
/// - `Some(Type)` for aliases whose runtime representation is a single literal
///   atom and carries no associated values.
/// - `None` for aliases with type parameters, opaque aliases, tuple payloads,
///   unions, or any non-singleton representation.
///
/// Transformation:
/// - Expands aliases before checking singleton shape so source spelling does
///   not affect whether the value can be used bare.
fn singleton_alias_value_type(
    alias: &TypeAlias,
    aliases: &HashMap<String, TypeAlias>,
) -> Option<Type> {
    if alias.is_opaque || !alias.params.is_empty() {
        return None;
    }

    match expand_type_aliases(&alias.body, aliases) {
        Type::LiteralAtom(atom) => Some(Type::LiteralAtom(atom)),
        _ => None,
    }
}
