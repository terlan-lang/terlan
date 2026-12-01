use super::*;
use crate::terlan_hir::FunctionSignature;

mod generic_struct;
pub(super) use generic_struct::infer_generic_struct_construction;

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
    if ctx
        .struct_schemes
        .get(&name)
        .is_some_and(|scheme| !scheme.generic_params.is_empty())
    {
        let arguments = expr
            .fields
            .iter()
            .map(|field| {
                (
                    field.key.clone(),
                    infer_syntax_expr(&field.value, locals, ctx, subst, errors),
                )
            })
            .collect::<Vec<_>>();
        return infer_generic_struct_construction(&name, &arguments, ctx, subst, errors)
            .unwrap_or(Type::Dynamic);
    }
    if let Some(known_fields) = ctx.struct_fields.get(&name) {
        for field in &expr.fields {
            let (lookup_field, requested_private) = split_private_field_spelling(&field.key);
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
    } else {
        for field in &expr.fields {
            let _ = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
        }
    }

    if let Some(imported) = ctx.imported_type_names.get(&name) {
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
    let actual = infer_imported_module_member_function_value_with_expected(
        value,
        &expected_expanded,
        ctx,
        subst,
        errors,
    )
    .unwrap_or_else(|| infer_syntax_expr(value, locals, ctx, subst, errors));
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

/// Infers a record field access expression.
///
/// Inputs:
/// - `expr`: syntax-output record access expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Field type when the record and field are known; otherwise `Dynamic`.
///
/// Transformation:
/// - Infers the receiver, resolves the record schema, and extracts the selected
///   field type.
pub(super) fn infer_syntax_record_access(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let _ = expr
        .children
        .first()
        .map(|value| infer_syntax_expr(value, locals, ctx, subst, errors));
    let (name, field) = expr
        .text
        .as_deref()
        .and_then(|text| text.split_once('.'))
        .unwrap_or_default();
    if let Some(fields) = ctx.struct_fields.get(name) {
        if let Some(field_type) = fields.get(field) {
            field_type.clone()
        } else {
            errors.push(format!("unknown field {} on struct {}", field, name));
            Type::Dynamic
        }
    } else {
        errors.push(format!("unknown struct {}", name));
        Type::Dynamic
    }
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
) -> Type {
    if let Some(module_member) = infer_imported_module_member_function_value(expr, ctx, errors) {
        return module_member;
    }

    let receiver = expr
        .children
        .first()
        .map(|value| apply_subst(&infer_syntax_expr(value, locals, ctx, subst, errors), subst))
        .unwrap_or(Type::Dynamic);
    let field = expr.text.as_deref().unwrap_or_default();
    if let Some(evidence) = structural_implication_field_type(&receiver, field, ctx, subst) {
        return evidence.unwrap_or_else(|message| {
            errors.push(message);
            Type::Dynamic
        });
    }
    infer_field_on_type(receiver, field, ctx, errors)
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
            let mut errors = Vec::new();
            let result = if let Some(module) = module
                .as_deref()
                .filter(|owner| *owner != ctx.current_module)
            {
                infer_qualified_interface_struct_field(
                    module,
                    name,
                    args,
                    field,
                    false,
                    ctx,
                    &mut errors,
                )?
            } else {
                if !ctx.struct_schemes.contains_key(name) && !ctx.struct_fields.contains_key(name) {
                    return None;
                }
                infer_field_on_type(record, field, ctx, &mut errors)
            };
            errors.is_empty().then_some(result)
        }
        _ => None,
    }
}

fn infer_field_on_type(
    receiver: Type,
    field: &str,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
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
                errors.push(format!("unknown field {} on Markdown import", field));
                Type::Dynamic
            }
        },
        Type::Named { module, name, args } => {
            let (lookup_field, requested_private) = split_private_field_spelling(field);
            if let Some(module) = module
                .as_deref()
                .filter(|module| *module != ctx.current_module)
            {
                if let Some(field_type) = infer_qualified_interface_struct_field(
                    module,
                    &name,
                    &args,
                    lookup_field,
                    requested_private,
                    ctx,
                    errors,
                ) {
                    return field_type;
                }
            }
            if let Some(scheme) = ctx.struct_schemes.get(&name) {
                if scheme.params.len() == args.len() {
                    if let Some((_, field_type)) = scheme
                        .fields
                        .iter()
                        .find(|(candidate, _)| candidate == lookup_field)
                    {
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
                        let mapping = scheme
                            .params
                            .iter()
                            .copied()
                            .zip(args)
                            .collect::<HashMap<_, _>>();
                        return substitute_type_vars(field_type, &mapping);
                    }
                }
            }
            if let Some(fields) = ctx.struct_fields.get(&name) {
                if let Some(field_type) = fields.get(lookup_field) {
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
                    field_type.clone()
                } else {
                    errors.push(format!("unknown field {} on struct {}", lookup_field, name));
                    Type::Dynamic
                }
            } else {
                errors.push(format!(
                    "field access requires struct receiver, found {}",
                    pretty_type(&Type::Named {
                        module,
                        name,
                        args: Vec::new(),
                    })
                ));
                Type::Dynamic
            }
        }
        Type::Map(fields) => fields
            .into_iter()
            .find(|candidate| candidate.key == field)
            .map(|candidate| candidate.value)
            .unwrap_or_else(|| {
                errors.push(format!("unknown field {} on structural value", field));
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

/// Resolves one field on a provider-qualified struct receiver.
///
/// Inputs:
/// - `module`, `struct_name`, and `args`: nominal receiver identity and its
///   instantiated generic arguments.
/// - `field` and `requested_private`: selected field and source privacy syntax.
/// - `ctx` and `errors`: loaded interface context and diagnostic sink.
///
/// Output:
/// - `Some(field_type)` when the qualified interface exports the struct,
///   including `Dynamic` after a field or generic-arity diagnostic.
/// - `None` when no matching interface struct exists.
///
/// Transformation:
/// - Reconstructs the provider's field type from interface metadata, qualifies
///   provider-local types, resolves dependency aliases, substitutes receiver arguments, and
///   enforces cross-module field visibility without requiring a type import.
fn infer_qualified_interface_struct_field(
    module: &str,
    struct_name: &str,
    args: &[Type],
    field: &str,
    requested_private: bool,
    ctx: &ExprInferContext<'_>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let interface = ctx.interface_map.get(module)?;
    let fields = interface.struct_fields.get(struct_name)?;
    let qualified_name = format!("{}.{}", module, struct_name);
    let Some(field_signature) = fields.iter().find(|candidate| candidate.name == field) else {
        errors.push(format!(
            "unknown field {} on struct {}",
            field, qualified_name
        ));
        return Some(Type::Dynamic);
    };

    if field_signature.is_private && module != ctx.current_module {
        errors.push(format!(
            "private field {} on imported struct {} cannot be accessed outside defining module",
            field, qualified_name
        ));
        return Some(Type::Dynamic);
    }
    if field_signature.is_private && !requested_private {
        errors.push(format!(
            "private field {} on struct {} must be accessed as #{}",
            field, qualified_name, field
        ));
        return Some(Type::Dynamic);
    }
    if requested_private && !field_signature.is_private {
        errors.push(format!(
            "field {} on struct {} is not declared private",
            field, qualified_name
        ));
        return Some(Type::Dynamic);
    }

    let generic_params = interface
        .type_params
        .get(struct_name)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if generic_params.len() != args.len() {
        errors.push(format!(
            "struct {} expects {} type arguments, found {}",
            qualified_name,
            generic_params.len(),
            args.len()
        ));
        return Some(Type::Dynamic);
    }

    let mut vars = HashMap::new();
    let mut next_var: TypeVarId = 0;
    for param in generic_params {
        vars.insert(normalize_type_param_name(param), next_var);
        next_var += 1;
    }
    let mut type_names = interface_type_names(interface);
    type_names.extend(unique_global_alias_short_names(ctx.aliases));
    let parsed = parse_type_expr(
        &field_signature.annotation,
        &type_names,
        &mut vars,
        &mut next_var,
    )
    .unwrap_or(Type::Dynamic);
    let parsed = expand_type_aliases(&parsed, &interface_type_aliases(interface));
    let parsed = qualify_type_names(&parsed, &interface_qualified_type_names(interface));
    let parsed = expand_interface_global_aliases(&parsed, ctx.aliases);
    let mapping = generic_params
        .iter()
        .enumerate()
        .map(|(index, _)| (index, args[index].clone()))
        .collect::<HashMap<_, _>>();
    Some(substitute_type_vars(&parsed, &mapping))
}

/// Infers `Module.function` as an imported function value.
///
/// Inputs:
/// - `expr`: syntax-output field access that may have an imported module alias
///   receiver and a function member name.
/// - `ctx`: expression inference context containing module aliases and loaded
///   imported interfaces.
/// - `errors`: mutable diagnostic sink for malformed module-member references.
///
/// Output:
/// - `Some(Type::Function)` when the receiver is an imported module alias and
///   the module exposes exactly one public function with the requested name.
/// - `Some(Type::Dynamic)` when the receiver is an imported module alias but
///   the member is missing, ambiguous, or unparsable.
/// - `None` when the expression is ordinary value field access.
///
/// Transformation:
/// - Resolves the receiver name through module imports, reads the provider
///   interface, parses the public function signature, and converts that
///   signature into a first-class function value type without changing parser
///   output.
fn infer_imported_module_member_function_value(
    expr: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    errors: &mut Vec<String>,
) -> Option<Type> {
    if !matches!(expr.kind, SyntaxExprKind::FieldAccess) || expr.children.len() != 1 {
        return None;
    }

    let module_alias = syntax_field_access_receiver_name(expr)?;
    let resolved_module = ctx.module_aliases.get(module_alias)?;
    let member = expr.text.as_deref().unwrap_or_default();
    let Some(interface) = ctx.interface_map.get(resolved_module) else {
        errors.push(format!(
            "cannot find interface for imported module `{}`",
            resolved_module
        ));
        return Some(Type::Dynamic);
    };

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
    if scheme
        .bounds
        .iter()
        .any(|bound| requires_js_specialization(&bound.trait_name, ctx))
    {
        errors.push(format!(
            "module-member function value `{module_alias}.{member}` requires a checked callable specialization"
        ));
        return Some(Type::Dynamic);
    }
    let instantiated = ctx.instantiate_function(&scheme, 0);
    Some(Type::Function {
        params: instantiated.params,
        ret: Box::new(instantiated.ret),
    })
}

/// Infers `Module.function` against an expected function value type.
///
/// Inputs:
/// - `expr`: syntax-output field access that may be an imported module-member
///   function value.
/// - `expected`: expected contextual type, normally a call parameter type.
/// - `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(Type::Function)` when the member reference resolves to exactly one
///   public provider signature compatible with `expected`.
/// - `Some(Type::Dynamic)` when the receiver is an imported module alias but
///   the member is missing, unparsable, or ambiguous in the expected context.
/// - `None` when the expression is ordinary value field access or the expected
///   type is not a function value.
///
/// Transformation:
/// - Resolves the module alias, parses public member signatures, instantiates
///   each candidate, and uses ordinary type unification to select the candidate
///   that matches the contextual function type.
pub(super) fn infer_imported_module_member_function_value_with_expected(
    expr: &SyntaxExprOutput,
    expected: &Type,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let Type::Function {
        params: expected_params,
        ..
    } = expected
    else {
        return None;
    };
    if !matches!(expr.kind, SyntaxExprKind::FieldAccess) || expr.children.len() != 1 {
        return None;
    }

    let module_alias = syntax_field_access_receiver_name(expr)?;
    let resolved_module = ctx.module_aliases.get(module_alias)?;
    let member = expr.text.as_deref().unwrap_or_default();
    let Some(interface) = ctx.interface_map.get(resolved_module) else {
        errors.push(format!(
            "cannot find interface for imported module `{}`",
            resolved_module
        ));
        return Some(Type::Dynamic);
    };

    let signatures = unique_public_member_signatures(interface, member);
    if signatures.is_empty() {
        errors.push(format!(
            "module `{}` has no exported function `{}`",
            resolved_module, member
        ));
        return Some(Type::Dynamic);
    }

    let mut selected = Vec::new();
    for signature in signatures {
        let Some(scheme) = parse_interface_signature(signature, interface, ctx.aliases) else {
            errors.push(format!(
                "cannot parse imported function signature {}.{} / {}",
                resolved_module,
                member,
                signature.params.len()
            ));
            return Some(Type::Dynamic);
        };
        let instantiated = ctx.instantiate_function(&scheme, 0);
        let candidate = Type::Function {
            params: instantiated.params.clone(),
            ret: Box::new(instantiated.ret.clone()),
        };
        let mut trial_subst = subst.clone();
        let matches_expected = unify(&candidate, expected, &mut trial_subst).is_ok() || {
            let mut expanded_subst = subst.clone();
            let candidate_expanded = expand_type_aliases(&candidate, ctx.aliases);
            let expected_expanded = expand_type_aliases(expected, ctx.aliases);
            unify(&candidate_expanded, &expected_expanded, &mut expanded_subst)
                .map(|_| {
                    trial_subst = expanded_subst;
                })
                .is_ok()
        };
        let callable_bound = scheme
            .bounds
            .iter()
            .any(|bound| requires_js_specialization(&bound.trait_name, ctx));
        if matches_expected
            && (!callable_bound
                || check_function_call_bounds(
                    &instantiated,
                    Some(member),
                    expected_params,
                    ctx,
                    &trial_subst,
                )
                .is_ok())
        {
            selected.push((candidate, trial_subst));
        }
    }

    match selected.len() {
        1 => {
            let (candidate, trial_subst) = selected.pop().expect("selected length was checked");
            *subst = trial_subst;
            Some(candidate)
        }
        0 => {
            errors.push(format!(
                "module-member function value `{}.{}` does not match expected {}",
                module_alias,
                member,
                pretty_type(expected)
            ));
            Some(Type::Dynamic)
        }
        _ => {
            errors.push(format!(
                "module-member function value `{}.{}` is ambiguous for expected {}",
                module_alias,
                member,
                pretty_type(expected)
            ));
            Some(Type::Dynamic)
        }
    }
}

/// Returns the receiver name from a field access expression.
///
/// Inputs:
/// - `expr`: syntax-output field access node.
///
/// Output:
/// - Receiver identifier text for variable-like receivers.
/// - `None` when the receiver is not a name expression.
///
/// Transformation:
/// - Accepts both `Var` and `Atom` syntax-output nodes because uppercase
///   module aliases are currently represented as name-like atom nodes.
fn syntax_field_access_receiver_name(expr: &SyntaxExprOutput) -> Option<&str> {
    let receiver = expr.children.first()?;
    match receiver.kind {
        SyntaxExprKind::Var | SyntaxExprKind::Atom => receiver.text.as_deref(),
        _ => None,
    }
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
fn unique_public_member_signatures<'a>(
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

/// Infers a record update expression.
///
/// Inputs:
/// - `expr`: syntax-output record update expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Updated record type when the base record is valid.
///
/// Transformation:
/// - Infers the base record, validates updated fields against the record
///   schema, and returns the original record type.
pub(super) fn infer_syntax_record_update(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let base = expr
        .children
        .first()
        .map(|value| infer_syntax_expr(value, locals, ctx, subst, errors))
        .unwrap_or(Type::Dynamic);
    for field in &expr.fields {
        let _ = infer_syntax_expr(&field.value, locals, ctx, subst, errors);
        if let Type::Named { name, .. } = &base {
            let (lookup_field, requested_private) = split_private_field_spelling(&field.key);
            if let Some(fields) = ctx.struct_fields.get(name) {
                if fields.contains_key(lookup_field) {
                    if let Some(message) = struct_field_visibility_error(
                        name,
                        lookup_field,
                        requested_private,
                        ctx.struct_field_visibility,
                        ctx.imported_type_names,
                        ctx.current_module,
                    ) {
                        errors.push(message);
                    }
                } else {
                    errors.push(format!("unknown field {} on struct {}", lookup_field, name));
                }
            }
        }
    }
    let _ = &expr.text;
    base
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
