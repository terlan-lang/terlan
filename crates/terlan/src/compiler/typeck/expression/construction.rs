use super::*;
use crate::terlan_hir::FunctionSignature;

mod generic_struct;
pub(super) use generic_struct::{contextual_field_types, infer_generic_struct_construction};

/// Track canonical field names for raw records and named constructor calls.
/// Visibility prefixes affect access, but never make a second field.
pub(super) struct SuppliedFields<'a> {
    owner: &'a str,
    names: HashSet<&'a str>,
}

impl<'a> SuppliedFields<'a> {
    pub(super) fn new(owner: &'a str) -> Self {
        Self {
            owner,
            names: HashSet::new(),
        }
    }

    pub(super) fn insert(&mut self, field: &'a str, errors: &mut Vec<String>) -> bool {
        if self.names.insert(field) {
            return true;
        }
        errors.push(format!(
            "duplicate field `{field}` in struct constructor `{}`",
            self.owner
        ));
        false
    }

    pub(super) fn require<'b>(
        &self,
        fields: impl Iterator<Item = &'b String>,
        errors: &mut Vec<String>,
    ) -> bool {
        let mut missing = fields
            .filter(|field| !self.names.contains(field.as_str()))
            .collect::<Vec<_>>();
        missing.sort_unstable();
        for field in &missing {
            errors.push(format!(
                "missing field `{field}` in struct constructor `{}`",
                self.owner
            ));
        }
        missing.is_empty()
    }
}

/// Diagnostic identity of one field in a raw struct construction.
struct StructFieldIdentity<'a> {
    struct_name: &'a str,
    field_name: &'a str,
}

/// Infers a raw struct construction expression from syntax output.
///
/// Inputs:
/// - `expr`: syntax-output record construction node carrying the target type
///   name and field expressions.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Type::Named` for the constructed source type when inference can continue.
///
/// Transformation:
/// - Typechecks every field value against known local struct field types, uses
///   field type context for module-member function values, and enforces the
///   Terlan visibility rule that imported/public struct type identity does not
///   grant raw construction authority outside the defining module.
pub(super) fn infer_syntax_record_construct(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let name = expr.text.clone().unwrap_or_default();
    // Resolve the owner before choosing how to infer the field types.
    // Generic schemes also serve exported constructor calls, which are legal.
    let imported = ctx.imported_type_names.get(&name);
    if let Some(imported) = imported {
        if let Some(module) = imported
            .module
            .as_deref()
            .filter(|module| *module != ctx.current_module)
        {
            errors.push(format!(
                "cannot raw-construct imported struct {} outside defining module; use an exported constructor",
                crate::terlan_hir::public_type_path(module, &imported.name)
            ));
        }
    }
    if ctx
        .struct_schemes
        .get(&name)
        .is_some_and(|scheme| !scheme.generic_params.is_empty())
    {
        let arguments =
            generic_struct::infer_field_arguments(expr, &name, locals, ctx, subst, errors);
        return infer_generic_struct_construction(
            &name,
            &expr.type_args,
            &arguments,
            ctx,
            subst,
            errors,
        )
        .unwrap_or(Type::Dynamic);
    }
    if let Some(known_fields) = ctx.struct_fields.get(&name) {
        let mut supplied = SuppliedFields::new(&name);
        for field in &expr.fields {
            let (lookup_field, requested_private) = split_private_field_spelling(&field.key);
            supplied.insert(lookup_field, errors);
            let Some(expected_field_type) = known_fields.get(lookup_field) else {
                errors.push(format!("unknown field {} on struct {}", lookup_field, name));
                let _ = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
                continue;
            };

            if let Some(message) = struct_field_visibility_error(
                &name,
                lookup_field,
                requested_private,
                ctx.struct_field_visibility,
                ctx.imported_type_names,
                ctx.current_module,
            ) {
                errors.push(message);
            }

            check_record_construct_field_value(
                StructFieldIdentity {
                    struct_name: &name,
                    field_name: lookup_field,
                },
                expected_field_type,
                &field.value,
                locals,
                ctx,
                subst,
                errors,
            );
        }
        supplied.require(known_fields.keys(), errors);
    } else {
        for field in &expr.fields {
            let _ = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
        }
    }

    if let Some(imported) = imported {
        return Type::Named {
            module: imported.module.clone(),
            name: imported.name.clone(),
            args: Vec::new(),
        };
    }

    Type::Named {
        module: None,
        name,
        args: Vec::new(),
    }
}

/// Checks one struct construction field against the declared field type.
///
/// Inputs:
/// - `struct_name` and `field_name`: diagnostic identity for the field.
/// - `expected`: declared field type from local struct metadata.
/// - `value`: syntax-output expression assigned to the field.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - No direct return value.
///
/// Transformation:
/// - Infers the value with field-type context where supported, falls back to
///   ordinary inference, expands aliases, and unifies expected and actual field
///   types so raw construction cannot bypass struct field contracts.
fn check_record_construct_field_value(
    identity: StructFieldIdentity<'_>,
    expected: &Type,
    value: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) {
    let StructFieldIdentity {
        struct_name,
        field_name,
    } = identity;
    let expected_expanded = expand_type_aliases(expected, ctx.aliases);
    let actual =
        infer_syntax_expr_in_context(value, Some(&expected_expanded), locals, ctx, subst, errors);
    let actual_expanded = expand_type_aliases(&actual, ctx.aliases);
    if let Err(message) = unify(&expected_expanded, &actual_expanded, subst) {
        errors.push(format!(
            "field `{}` on struct `{}` {}",
            field_name, struct_name, message
        ));
    }
}

/// Infers a constructor-chain expression.
///
/// Inputs:
/// - `expr`: syntax-output constructor-chain expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Type of the extended record expression.
///
/// Transformation:
/// - Infers the base constructor expression and then validates the extension
///   record as the resulting chain value.
pub(super) fn infer_syntax_constructor_chain(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let Some(base) = expr.children.first() else {
        errors.push("constructor chain expression is missing base expression".to_string());
        return Type::Dynamic;
    };

    let Some(record) = expr.children.get(1) else {
        errors
            .push("constructor chain expression is missing constructor target record".to_string());
        let _ = infer_syntax_expr(base, locals, ctx, subst, errors);
        return Type::Dynamic;
    };

    let _ = infer_syntax_expr(base, locals, ctx, subst, errors);

    if record.kind != SyntaxExprKind::RecordConstruct {
        errors.push("constructor chain requires a record construct on the right side".to_string());
        let _ = infer_syntax_expr(record, locals, ctx, subst, errors);
        return Type::Dynamic;
    }

    infer_syntax_record_construct(record, locals, ctx, subst, errors)
}

/// Infers a dot field access expression.
///
/// Inputs:
/// - `expr`: syntax-output field access expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Field type when the receiver shape is known; otherwise `Dynamic`.
///
/// Transformation:
/// - Infers the receiver and resolves field lookup against known struct and
///   map-like shapes.
pub(super) fn infer_syntax_field_access(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
    call: Option<(Span, &Type)>,
) -> Type {
    if let Some(module_member) = infer_imported_module_member_value(expr, locals, ctx, errors) {
        return module_member;
    }

    // Method lookup has already checked the complete receiver. Walking it
    // again for each callable field doubles the work at every chain link.
    let (receiver, call) = if let Some((site, checked)) = call {
        (apply_subst(checked, subst), Some(site))
    } else {
        let Some(value) = expr.children.first() else {
            errors.push(spanned_expression_error(
                expr.span.into(),
                "field access is missing its receiver",
            ));
            return Type::Dynamic;
        };
        let before = errors.len();
        let receiver = apply_subst(&infer_syntax_expr(value, locals, ctx, subst, errors), subst);
        if errors.len() > before && matches!(receiver, Type::Dynamic) {
            return Type::Dynamic;
        }
        (receiver, None)
    };
    let field = expr.text.as_deref().unwrap_or_default();
    if let Some(evidence) = structural_implication_field_type(&receiver, field, ctx, subst) {
        return evidence.unwrap_or_else(|message| {
            errors.push(message);
            Type::Dynamic
        });
    }
    infer_field_on_type(receiver, field, ctx, errors, call)
}

/// Looks up a public, required field of a concrete record passed to a host API.
pub(super) fn public_record_field(
    record: Type,
    field: &str,
    ctx: &ExprInferContext,
) -> Option<Type> {
    match record {
        Type::Map(fields) => fields
            .into_iter()
            .find(|entry| {
                entry.required
                    && crate::support::js_binding_registry::record_key_matches(&entry.key, field)
            })
            .map(|entry| entry.value),
        Type::Named {
            ref module,
            ref name,
            ref args,
        } if !field.starts_with('#') => {
            checked_struct_field(module.as_deref(), name, args, field, None, ctx).ok()
        }
        _ => None,
    }
}

/// Calls reach field lookup after method resolution. A callable field
/// remains valid, but a missing member must identify the invoking expression.
fn missing_member(field: &str, owner: &str, call: Option<Span>) -> String {
    if let Some(span) = call {
        spanned_expression_error(
            span,
            format!("no receiver method `{field}` in scope or callable field on {owner}"),
        )
    } else {
        format!("unknown field {field} on {owner}")
    }
}

fn non_struct_member(field: &str, owner: &str, call: Option<Span>) -> String {
    if call.is_some() {
        missing_member(field, owner, call)
    } else {
        format!("field access requires struct receiver, found {owner}")
    }
}

fn infer_field_on_type(
    receiver: Type,
    field: &str,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
    call: Option<Span>,
) -> Type {
    match receiver {
        Type::Named { name, .. } if name == "Markdown" => match field {
            "raw" => Type::Binary,
            "html" => Type::Named {
                module: None,
                name: "Html".to_string(),
                args: vec![Type::Never],
            },
            _ => {
                errors.push(missing_member(field, "Markdown import", call));
                Type::Dynamic
            }
        },
        Type::Named { module, name, args } => {
            checked_struct_field(module.as_deref(), &name, &args, field, call, ctx).unwrap_or_else(
                |message| {
                    errors.push(message);
                    Type::Dynamic
                },
            )
        }
        Type::Map(fields) => fields
            .into_iter()
            .find(|candidate| candidate.key == field)
            .map(|candidate| candidate.value)
            .unwrap_or_else(|| {
                errors.push(missing_member(field, "structural value", call));
                Type::Dynamic
            }),
        other => {
            errors.push(format!(
                "field access requires struct receiver, found {}",
                pretty_type(&other)
            ));
            Type::Dynamic
        }
    }
}

/// Retain the defining module's arity even when a pattern uses an alias.
pub(in crate::compiler::typeck) fn struct_arity(
    module: Option<&str>,
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<usize> {
    if let Some(owner) = module.filter(|owner| *owner != ctx.current_module) {
        let interface = ctx.interface_map.get(owner)?;
        interface.struct_fields.get(name)?;
        return Some(interface.type_params.get(name).map_or(0, Vec::len));
    }
    ctx.struct_schemes
        .get(name)
        .map(|scheme| scheme.params.len())
        .or_else(|| ctx.struct_fields.contains_key(name).then_some(0))
}

/// Field access and destructuring must agree on identity, visibility and substitution.
pub(in crate::compiler::typeck) fn checked_struct_field(
    module: Option<&str>,
    name: &str,
    args: &[Type],
    field: &str,
    call: Option<Span>,
    ctx: &ExprInferContext<'_>,
) -> Result<Type, String> {
    if let Some(owner) = module.filter(|owner| *owner != ctx.current_module) {
        return qualified_struct_field(owner, name, args, field, call, ctx);
    }
    let (key, private) = split_private_field_spelling(field);
    let unknown = || missing_member(key, &format!("struct {name}"), call);
    let ty = if let Some(scheme) = ctx.struct_schemes.get(name) {
        if scheme.params.len() != args.len() {
            return Err(format!(
                "struct {name} expects {} type arguments, found {}",
                scheme.params.len(),
                args.len()
            ));
        }
        let (_, ty) = scheme
            .fields
            .iter()
            .find(|(candidate, _)| candidate == key)
            .ok_or_else(unknown)?;
        let mapping = scheme
            .params
            .iter()
            .copied()
            .zip(args.iter().cloned())
            .collect();
        substitute_type_vars(ty, &mapping)
    } else if let Some(fields) = ctx.struct_fields.get(name) {
        fields.get(key).cloned().ok_or_else(unknown)?
    } else {
        return Err(non_struct_member(key, name, call));
    };
    if let Some(message) = struct_field_visibility_error(
        name,
        key,
        private,
        ctx.struct_field_visibility,
        ctx.imported_type_names,
        ctx.current_module,
    ) {
        return Err(message);
    }
    Ok(ty)
}

fn qualified_struct_field(
    module: &str,
    struct_name: &str,
    args: &[Type],
    field: &str,
    call: Option<Span>,
    ctx: &ExprInferContext<'_>,
) -> Result<Type, String> {
    let (field, requested_private) = split_private_field_spelling(field);
    let qualified_name = format!("{module}.{struct_name}");
    let missing = || non_struct_member(field, &qualified_name, call);
    let interface = ctx.interface_map.get(module).ok_or_else(missing)?;
    let fields = interface
        .struct_fields
        .get(struct_name)
        .ok_or_else(missing)?;
    let Some(field_signature) = fields.iter().find(|candidate| candidate.name == field) else {
        return Err(missing_member(
            field,
            &format!("struct {qualified_name}"),
            call,
        ));
    };

    if field_signature.is_private && module != ctx.current_module {
        return Err(format!(
            "private field {} on imported struct {} cannot be accessed outside defining module",
            field, qualified_name
        ));
    }
    if field_signature.is_private && !requested_private {
        return Err(format!(
            "private field {} on struct {} must be accessed as #{}",
            field, qualified_name, field
        ));
    }
    if requested_private && !field_signature.is_private {
        return Err(format!(
            "field {} on struct {} is not declared private",
            field, qualified_name
        ));
    }

    let generic_params = interface
        .type_params
        .get(struct_name)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if generic_params.len() != args.len() {
        return Err(format!(
            "struct {} expects {} type arguments, found {}",
            qualified_name,
            generic_params.len(),
            args.len()
        ));
    }

    interface_field_type(
        interface,
        generic_params,
        &field_signature.annotation,
        args,
        ctx,
    )
    .ok_or_else(|| format!("invalid type for imported field {qualified_name}.{field}"))
}

/// Resolve the provider's type names before substituting the caller's actual
/// arguments. Inspecting storage for evidence never grants field access.
pub(super) fn interface_field_type(
    interface: &ModuleInterface,
    generic_params: &[String],
    annotation: &str,
    args: &[Type],
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let (mut vars, mut next_var) = generic_type_variables(generic_params);
    let mut type_names = interface_type_names(interface);
    type_names.extend(unique_global_alias_short_names(ctx.aliases));
    let parsed = parse_type_expr(annotation, &type_names, &mut vars, &mut next_var)?;
    let parsed = expand_type_aliases(&parsed, &interface_type_aliases(interface));
    let parsed = qualify_type_names(&parsed, &interface_qualified_type_names(interface));
    let parsed = expand_interface_global_aliases(&parsed, ctx.aliases);
    let mapping = args.iter().cloned().enumerate().collect();
    Some(substitute_type_vars(&parsed, &mapping))
}

/// Resolve a qualified public singleton or function on a module receiver.
/// Ordinary record fields use the caller's field lookup path.
fn infer_imported_module_member_value(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let (module_alias, resolved_module) = module_receiver(expr, locals, ctx)?;
    let member = expr.text.as_deref().unwrap_or_default();
    let Some(interface) = ctx.interface_map.get(resolved_module) else {
        errors.push(format!(
            "cannot find interface for imported module `{}`",
            resolved_module
        ));
        return Some(Type::Dynamic);
    };

    if let Some(atom) = values::exported_singleton_atom(interface, member, ctx.aliases) {
        return Some(Type::LiteralAtom(atom));
    }
    let signatures = unique_public_member_signatures(interface, member);
    let [signature] = signatures.as_slice() else {
        if signatures.is_empty() {
            errors.push(format!(
                "module `{}` has no exported function `{}`",
                resolved_module, member
            ));
        } else {
            errors.push(format!(
                "module-member function value `{}.{}` is ambiguous without an expected function type",
                module_alias, member
            ));
        }
        return Some(Type::Dynamic);
    };

    let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
        errors.push(format!(
            "cannot parse imported function signature {}.{} / {}",
            resolved_module,
            member,
            signature.params.len()
        ));
        return Some(Type::Dynamic);
    };
    Some(values::unconstrained_context(
        &format!("{module_alias}.{member}"),
        &scheme,
        ctx,
        errors,
    ))
}

/// Constrained references also need the types of their sibling arguments.
pub(super) fn contextual_module_member(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
) -> bool {
    let Some(interface) =
        module_receiver(expr, locals, ctx).and_then(|(_, module)| ctx.interface_map.get(module))
    else {
        return false;
    };
    let signatures =
        unique_public_member_signatures(interface, expr.text.as_deref().unwrap_or_default());
    match signatures.as_slice() {
        [] => false,
        [signature] => parse_interface_signature(signature, interface, ctx.aliases)
            .is_some_and(|scheme| !scheme.bounds.is_empty()),
        _ => true,
    }
}

/// Resolve local, selected and qualified references against the same
/// contextual signature before committing the chosen substitutions.
pub(super) fn infer_contextual_function_value(
    expr: &SyntaxExprOutput,
    expected: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let (Type::Function {
        params: expected_params,
        ..
    }
    | Type::Callable {
        params: expected_params,
        ..
    }) = expected
    else {
        return None;
    };
    let member = expr.text.as_deref()?;
    let (label, schemes, module, function) = if let Some(schemes) =
        values::contextual_reference(expr, locals, ctx, Some(expected_params.len()))
    {
        let (module, function) = match ctx.function_imports.for_call(member, expected_params.len())
        {
            Some([target]) => (target.module.as_str(), target.function.as_str()),
            None => (ctx.current_module, member),
            Some(_) => return None,
        };
        (
            format!("function value `{member}`"),
            schemes,
            module,
            function,
        )
    } else {
        let (module_alias, resolved_module) = module_receiver(expr, locals, ctx)?;
        let Some(interface) = ctx.interface_map.get(resolved_module) else {
            errors.push(format!(
                "cannot find interface for imported module `{resolved_module}`"
            ));
            return Some(Type::Dynamic);
        };
        let signatures = unique_public_member_signatures(interface, member);
        if signatures.is_empty() {
            errors.push(format!(
                "module `{resolved_module}` has no exported function `{member}`"
            ));
            return Some(Type::Dynamic);
        }
        let mut schemes = Vec::with_capacity(signatures.len());
        for signature in signatures {
            let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
                errors.push(format!(
                    "cannot parse imported function signature {resolved_module}.{member} / {}",
                    signature.params.len()
                ));
                return Some(Type::Dynamic);
            };
            schemes.push(scheme);
        }
        (
            format!("module-member function value `{module_alias}.{member}`"),
            schemes,
            resolved_module.as_str(),
            member,
        )
    };
    let mut bound_failure = None;
    let mut selected = Vec::new();
    for scheme in schemes {
        let mut trial = subst.clone();
        match values::contextual_candidate(&scheme, member, expected, ctx, &mut trial) {
            Ok(Some(candidate)) => selected.push((candidate, trial)),
            Ok(None) => {}
            Err(message) => {
                bound_failure.get_or_insert(message);
            }
        }
    }

    match selected.len() {
        1 => {
            let (candidate, trial_subst) = selected.pop().expect("selected length was checked");
            use crate::terlan_typeck::checked_receiver_calls::{
                record_function_value, FunctionValue,
            };
            record_function_value(
                expr,
                FunctionValue {
                    module: module.to_owned(),
                    function: function.to_owned(),
                    arity: expected_params.len(),
                },
            );
            *subst = trial_subst;
            Some(candidate)
        }
        0 => {
            if let Some(message) = bound_failure {
                errors.push(message);
                return Some(Type::Dynamic);
            }
            errors.push(format!(
                "{label} does not match expected {}",
                pretty_type(expected)
            ));
            Some(Type::Dynamic)
        }
        _ => {
            errors.push(format!(
                "{label} is ambiguous for expected {}",
                pretty_type(expected)
            ));
            Some(Type::Dynamic)
        }
    }
}

/// A lexical value takes precedence over an imported namespace, including
/// when resolving an overloaded callback before the argument types are known.
pub(super) fn module_receiver<'a, 'b>(
    expr: &'a SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &'b ExprInferContext<'_>,
) -> Option<(&'a str, &'b String)> {
    if expr.kind != SyntaxExprKind::FieldAccess || expr.children.len() != 1 {
        return None;
    }
    let receiver = expr.children.first()?;
    if !matches!(receiver.kind, SyntaxExprKind::Var | SyntaxExprKind::Atom) {
        return None;
    }
    let name = receiver.text.as_deref()?;
    if locals.contains_key(name) {
        return None;
    }
    let module = ctx.module_aliases.get(name)?;
    if receiver.kind == SyntaxExprKind::Var
        && super::infer_singleton_alias_value(name, ctx).is_some()
    {
        return None;
    }
    Some((name, module))
}

/// Returns public interface signatures for one member reference.
///
/// Inputs:
/// - `interface`: provider module interface.
/// - `member`: requested function/member name.
///
/// Output:
/// - Public overload signatures when present; otherwise public compatibility
///   signatures for the same name.
///
/// Transformation:
/// - Mirrors imported call precedence by preferring overload metadata over the
///   compatibility function map, while leaving ambiguity resolution to the
///   caller.
pub(super) fn unique_public_member_signatures<'a>(
    interface: &'a ModuleInterface,
    member: &str,
) -> Vec<&'a FunctionSignature> {
    let overloads = interface
        .function_overloads
        .iter()
        .filter(|((name, _), _)| name == member)
        .flat_map(|(_, signatures)| signatures.iter())
        .filter(|signature| signature.public)
        .collect::<Vec<_>>();
    if !overloads.is_empty() {
        return overloads;
    }

    interface
        .functions
        .iter()
        .filter(|((name, _), signature)| name == member && signature.public)
        .map(|(_, signature)| signature)
        .collect()
}

/// Infers an HTML/template instantiation expression.
///
/// Inputs:
/// - `expr`: syntax-output template instantiation expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Template result type, or `Dynamic` when the template is unresolved.
///
/// Transformation:
/// - Checks supplied props against the visible template scheme and returns the
///   backend-neutral HTML/template value type.
pub(super) fn infer_syntax_template_instantiation(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let name = expr.text.as_deref().unwrap_or_default();
    let mut provided = HashSet::new();
    let Some(template) = ctx.templates.get(name) else {
        if ctx.struct_fields.contains_key(name) || ctx.imported_type_names.contains_key(name) {
            let mut record_expr = expr.clone();
            record_expr.kind = SyntaxExprKind::RecordConstruct;
            return infer_syntax_record_construct(&record_expr, locals, ctx, subst, errors);
        }
        for field in &expr.fields {
            let _ = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
        }
        errors.push(format!("unknown template `{}`", name));
        return Type::Dynamic;
    };

    for field in &expr.fields {
        if !provided.insert(field.key.clone()) {
            errors.push(format!(
                "duplicate prop `{}` in template `{}` instantiation",
                field.key, name
            ));
        }

        let actual = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
        let Some(prop) = template.props.get(&field.key) else {
            errors.push(format!(
                "template `{}` instantiation has unknown prop `{}`",
                name, field.key
            ));
            continue;
        };

        let expected = qualify_type_names(&prop.ty, ctx.imported_type_names);
        let actual = qualify_type_names(&actual, ctx.imported_type_names);
        let expected = expand_type_aliases(&expected, ctx.aliases);
        let actual = expand_type_aliases(&actual, ctx.aliases);
        if let Err(message) = unify(&expected, &actual, subst) {
            errors.push(format!(
                "template `{}` prop `{}`: {}",
                name, field.key, message
            ));
        }
    }

    for (prop_name, prop) in &template.props {
        if provided.contains(prop_name) {
            continue;
        }

        let Some(default) = &prop.default else {
            errors.push(format!(
                "template `{}` instantiation is missing required prop `{}`",
                name, prop_name
            ));
            continue;
        };

        let actual = infer_syntax_expr(default, locals, ctx, subst, errors);
        let expected = qualify_type_names(&prop.ty, ctx.imported_type_names);
        let actual = qualify_type_names(&actual, ctx.imported_type_names);
        let expected = expand_type_aliases(&expected, ctx.aliases);
        let actual = expand_type_aliases(&actual, ctx.aliases);
        if let Err(message) = unify(&expected, &actual, subst) {
            errors.push(format!(
                "template `{}` default prop `{}`: {}",
                name, prop_name, message
            ));
        }
    }

    Type::Named {
        module: None,
        name: "Html".to_string(),
        args: vec![Type::Dynamic],
    }
}
