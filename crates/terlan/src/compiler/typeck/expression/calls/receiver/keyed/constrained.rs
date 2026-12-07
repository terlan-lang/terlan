use super::*;

pub(in crate::compiler::typeck::expression::calls) fn infer_direct_constrained_call(
    expr: &SyntaxExprOutput,
    module: &str,
    method: &str,
    args: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ([receiver, key_type], [_, _, key]) = (args, expr.children.as_slice()) else {
        return None;
    };
    let actual = expression_string_keys(key, key_type, ctx, subst)?;
    infer_constrained_lookup(
        ConstrainedLookupTarget {
            expr,
            method,
            receiver,
            actual,
            qualified_module: Some(module),
        },
        ctx,
        subst,
        errors,
    )
}

pub(super) struct ConstrainedLookupTarget<'a> {
    pub(super) expr: &'a SyntaxExprOutput,
    pub(super) method: &'a str,
    pub(super) receiver: &'a Type,
    pub(super) actual: RecordKeys,
    pub(super) qualified_module: Option<&'a str>,
}

pub(super) fn infer_constrained_lookup(
    target: ConstrainedLookupTarget<'_>,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ConstrainedLookupTarget {
        expr,
        method,
        receiver,
        actual,
        qualified_module,
    } = target;
    if expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let (owner, args) = indexed_receiver_shape(receiver, ctx, subst)?;
    if !ctx.interface_map.contains_key(&owner) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let rule = registry.constrained_receiver_rule(&owner, method)?;
    if let Some(module) = qualified_module {
        let declared = generated_receiver_type(module, args.clone(), ctx)?;
        let (declared_owner, declared_args) = indexed_receiver_shape(&declared, ctx, subst)?;
        if declared_owner != owner || declared_args != args {
            return None;
        }
    }
    let explicit = match expr.type_args.as_slice() {
        [] => None,
        [argument] => Some(
            super::super::function_inference::parse_explicit_call_type_arg(argument, ctx).ok()?,
        ),
        _ => return None,
    };
    let Some(keys) = checked_key_domain(actual, explicit.as_ref(), ctx, subst) else {
        errors.push(format!(
            "method `{method}` key must belong to its explicit string key type"
        ));
        return Some(Type::Dynamic);
    };
    let record = indexed_record_shape(args.get(rule.record_parameter)?, ctx, 16);
    let fields = keys
        .selections()
        .map(|key| {
            registry.constrained_receiver_lookup(&owner, method, key)?;
            let field = indexed_record_value(&record, key, ctx)?;
            let field = qualify_imported_named_heads(&field, ctx);
            Some(expand_type_aliases(&field, ctx.aliases))
        })
        .collect::<Option<Vec<_>>>();
    let Some(fields) = fields else {
        explicit.as_ref()?;
        errors.push(format!(
            "explicit key type for `{method}` includes a key unavailable on the receiver"
        ));
        return Some(Type::Dynamic);
    };
    if fields.is_empty() {
        return None;
    }
    let field = crate::terlan_typeck::type_system::normalize_union(fields);
    let result = if rule.has_conditional_result() {
        conditional_lookup_case(&field, rule).or_else(|| {
            let result =
                crate::commands::bind::type_projection::evaluate_indexed_result(rule, &field)?;
            crate::terlan_typeck::type_system::record_property_at::declared_type(&result)
        })?
    } else {
        field
    };
    let receiver = qualify_imported_named_heads(&apply_subst(receiver, subst), ctx);
    let receiver = expand_type_aliases(&receiver, ctx.aliases);
    let recorded = crate::terlan_typeck::checked_receiver_calls::record_indexed(
        expr,
        rule.native_operation(method),
        &receiver,
        &result,
        ctx.current_type_parameters,
    );
    (recorded || (qualified_module.is_none() && explicit.is_none())).then_some(result)
}

fn generated_receiver_type(module: &str, args: Vec<Type>, ctx: &ExprInferContext) -> Option<Type> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if !registry.modules.contains_key(module) {
        return None;
    }
    let interface = ctx.interface_map.get(module)?;
    let name = module.rsplit('.').next()?;
    if !interface.public_types.contains(name) && !interface.opaque_types.contains(name) {
        return None;
    }
    Some(Type::Named {
        module: Some(module.into()),
        name: name.into(),
        args,
    })
}

pub(crate) fn qualified_constrained_methods(
    module: &str,
    ctx: &ExprInferContext,
) -> Option<Vec<String>> {
    let name = module.rsplit('.').next()?;
    let interface = ctx.interface_map.get(module)?;
    let arity = interface.type_params.get(name).map_or(0, Vec::len);
    let args = (0..arity)
        .map(|position| Type::Var(position as TypeVarId))
        .collect();
    let receiver = generated_receiver_type(module, args, ctx)?;
    let (owner, _) = indexed_receiver_shape(&receiver, ctx, &HashMap::new())?;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let methods = registry
        .constrained_receiver_methods(&owner)
        .collect::<Vec<_>>();
    (!methods.is_empty()).then_some(methods)
}

fn runtime_string_keys(ty: &Type) -> Option<RecordKeys> {
    if let Some(literal) = crate::terlan_typeck::type_system::js_string_literal(ty) {
        return Some(RecordKeys::Finite([literal.to_owned()].into()));
    }
    match ty {
        Type::Binary => Some(RecordKeys::All),
        Type::Union(arms) => {
            let mut keys = RecordKeys::Finite(Default::default());
            for arm in arms {
                keys.union(runtime_string_keys(arm)?);
            }
            Some(keys)
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.is_empty() => {
            let path = crate::terlan_hir::public_type_path(module, name);
            let domain = crate::support::js_binding_registry::string_literal_domain(&path)?;
            Some(RecordKeys::Finite(domain.iter().cloned().collect()))
        }
        _ => None,
    }
}

pub(super) fn type_string_keys(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<RecordKeys> {
    let ty = qualify_imported_named_heads(&apply_subst(ty, subst), ctx);
    runtime_string_keys(&expand_type_aliases(&ty, ctx.aliases))
}

fn conditional_lookup_case(
    field: &Type,
    rule: &crate::support::js_binding_registry::IndexedReceiverLookup,
) -> Option<Type> {
    if let Type::Union(arms) = field {
        if !rule.distributive_result {
            return None;
        }
        let results = arms
            .iter()
            .map(|arm| conditional_lookup_case(arm, rule))
            .collect::<Option<_>>()?;
        return Some(crate::terlan_typeck::type_system::normalize_union(results));
    }
    let Type::Named {
        module: Some(module),
        name,
        args,
    } = field
    else {
        return None;
    };
    let input = crate::terlan_hir::public_type_path(module, name);
    let case = rule.result_case(&input, args.len())?;
    Some(Type::Named {
        module: Some(case.output.clone()),
        name: case.output.rsplit('.').next()?.into(),
        args: case
            .output_arguments
            .iter()
            .map(|position| args.get(*position).cloned())
            .collect::<Option<_>>()?,
    })
}

pub(super) fn indexed_receiver_shape(
    receiver: &Type,
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<(String, Vec<Type>)> {
    let mut receiver = apply_subst(receiver, subst);
    for _ in 0..16 {
        receiver = qualify_imported_named_heads(&receiver, ctx);
        // Keep the type arguments intact so a generated TS record can still
        // supply its original JavaScript field names and optionality.
        if let Some(body) = indexed_alias_body(&receiver, ctx) {
            receiver = body;
            continue;
        }
        let Type::Named {
            module: Some(owner),
            name,
            args,
        } = receiver
        else {
            return None;
        };
        return Some((crate::terlan_hir::public_type_path(&owner, &name), args));
    }
    None
}

pub(super) fn indexed_record_shape(
    record: &Type,
    ctx: &ExprInferContext,
    remaining: usize,
) -> Type {
    let record = qualify_imported_named_heads(record, ctx);
    if remaining == 0 {
        return record;
    }
    if let Type::Union(arms) = &record {
        return Type::Union(
            arms.iter()
                .map(|arm| indexed_record_shape(arm, ctx, remaining - 1))
                .collect(),
        );
    }
    if let Type::Map(_) = record {
        return expand_type_aliases(&record, ctx.aliases);
    }
    if crate::terlan_typeck::type_system::record_property_at::field(&record, None).is_some() {
        return record;
    }
    if let Some(body) = indexed_alias_body(&record, ctx) {
        return indexed_record_shape(&body, ctx, remaining - 1);
    }
    expand_type_aliases(&record, ctx.aliases)
}

fn indexed_alias_body(ty: &Type, ctx: &ExprInferContext) -> Option<Type> {
    let Type::Named { module, name, args } = ty else {
        return None;
    };
    let alias = match module {
        None => ctx.aliases.get(name),
        Some(module) => {
            let path = format!("{module}.{name}");
            ctx.aliases
                .get(&path)
                .or_else(|| ctx.aliases.get(&format!("{path}.{name}")))
        }
    }?;
    if alias.is_opaque || alias.params.len() != args.len() {
        return None;
    }
    let replacements = alias
        .params
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect();
    Some(substitute_type_vars(&alias.body, &replacements))
}

pub(super) fn literal_receiver_key(expr: &SyntaxExprOutput) -> Option<&str> {
    if expr.children.len() != 2 {
        return None;
    }
    first_receiver_literal(expr)
}

fn first_receiver_literal(expr: &SyntaxExprOutput) -> Option<&str> {
    receiver_argument_literal(expr, 0)
}

pub(super) fn receiver_argument_literal(expr: &SyntaxExprOutput, position: usize) -> Option<&str> {
    let key = expr.children.get(position + 1)?;
    if !expr.type_args.is_empty() || !matches!(key.kind, SyntaxExprKind::Binary) {
        return None;
    }
    key.text.as_deref()
}

pub(in crate::compiler::typeck::expression::calls::receiver) struct ProjectedKeyTarget<'a> {
    pub(in crate::compiler::typeck::expression::calls::receiver) expr: &'a SyntaxExprOutput,
    pub(in crate::compiler::typeck::expression::calls::receiver) method: &'a str,
    pub(in crate::compiler::typeck::expression::calls::receiver) receiver_type: &'a Type,
    pub(in crate::compiler::typeck::expression::calls::receiver) arg_types: &'a [Type],
    pub(in crate::compiler::typeck::expression::calls::receiver) dependent: bool,
}

pub(in crate::compiler::typeck::expression::calls::receiver) fn infer_projected_key_method(
    target: ProjectedKeyTarget<'_>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let ProjectedKeyTarget {
        expr,
        method,
        receiver_type,
        arg_types,
        dependent,
    } = target;
    if !expr.type_args.is_empty() || expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if dependent && (arg_types.len() < 2 || !registry.has_dependent_key_methods(method)) {
        return None;
    }
    let record = |operation| {
        if dependent {
            crate::terlan_typeck::checked_receiver_calls::record(expr, operation);
        }
    };
    if matches!(
        apply_subst(receiver_type, subst),
        Type::Dynamic | Type::Var(_)
    ) {
        record(None);
        return None;
    }
    let Some((key, operations)) =
        projected_key_candidates(expr, method, arg_types, ctx, subst, dependent)
    else {
        record(None);
        return None;
    };
    let mut selected: Option<(&FixedKeyOperation, Type, HashMap<TypeVarId, Type>)> = None;
    for operation in operations {
        let tail = &arg_types[operation.consumed()..];
        let mut trial = subst.clone();
        let Some(ty) = infer_fixed_key_operation(
            &operation.module,
            &operation.name,
            receiver_type,
            tail,
            ctx,
            &mut trial,
        ) else {
            continue;
        };
        if let Some((previous, prev_ty, _)) = &selected {
            if *prev_ty != ty || !registry.equivalent_fixed_key_adapters(previous, operation) {
                record(None);
                errors.push(format!(
                    "ambiguous receiver method `{method}` for key {key} on {}",
                    pretty_type(receiver_type)
                ));
                return Some(Type::Dynamic);
            }
        } else {
            selected = Some((operation, ty, trial));
        }
    }
    let Some((operation, ty, trial)) = selected else {
        record(None);
        return None;
    };
    let arguments =
        checked_key_callback_arguments(expr, arg_types, operation.consumed(), ctx, &trial);
    crate::terlan_typeck::checked_receiver_calls::record(
        expr,
        Some(
            crate::terlan_typeck::checked_receiver_calls::ReceiverCall::new(
                &operation.module,
                &operation.name,
                Some(operation),
                Vec::new(),
                arguments,
            ),
        ),
    );
    *subst = trial;
    Some(ty)
}

pub(in crate::compiler::typeck::expression::calls::receiver) fn checked_key_callback_arguments<
    'a,
>(
    expr: &'a SyntaxExprOutput,
    arg_types: &'a [Type],
    consumed: usize,
    ctx: &'a ExprInferContext,
    subst: &'a HashMap<TypeVarId, Type>,
) -> impl Iterator<Item = (usize, Type)> + 'a {
    arg_types[consumed..]
        .iter()
        .enumerate()
        .filter_map(move |(index, ty)| {
            let expression = expr.children.get(index + consumed + 1)?;
            super::callback_arguments::needs_context(expression).then(|| {
                (
                    index,
                    qualify_imported_named_heads(&apply_subst(ty, subst), ctx),
                )
            })
        })
}

pub(in crate::compiler::typeck::expression::calls) fn projected_key_candidates<'a>(
    expr: &'a SyntaxExprOutput,
    method: &str,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &HashMap<TypeVarId, Type>,
    dependent: bool,
) -> Option<(std::borrow::Cow<'a, str>, Vec<&'static FixedKeyOperation>)> {
    if !expr.type_args.is_empty() || expr.arg_names.iter().any(Option::is_some) {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if dependent && (arg_types.len() < 2 || !registry.has_dependent_key_methods(method)) {
        return None;
    }
    let argument_key = |index| {
        if let Some(literal) = receiver_argument_literal(expr, index) {
            return Some(std::borrow::Cow::Borrowed(literal));
        }
        if dependent {
            if let RecordKeys::Finite(keys) = type_string_keys(arg_types.get(index)?, ctx, subst)? {
                if keys.len() == 1 {
                    return serde_json::to_string(keys.first()?)
                        .ok()
                        .map(std::borrow::Cow::Owned);
                }
            }
        }
        None
    };
    let key = argument_key(0)?;
    let operations = if dependent {
        registry.dependent_key_methods(method, &key, arg_types.len())
    } else {
        registry.projected_key_methods(method, &key, arg_types.len())
    };
    let matching = operations
        .iter()
        .filter(|operation| {
            let keys: Vec<_> = (0..operation.consumed()).map(argument_key).collect();
            operation.matches_literals(keys.iter().map(Option::as_deref))
        })
        .collect();
    Some((key, matching))
}

pub(super) fn infer_fixed_key_operation(
    module: &str,
    operation: &str,
    receiver_type: &Type,
    arg_types: &[Type],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Type> {
    // The base and the projection can have different generic variable IDs.
    // Check the projected signature against the actual receiver independently.
    for candidate in ctx
        .receiver_methods
        .get(&(operation.to_owned(), arg_types.len()))?
    {
        if candidate.imported_from.as_deref() == Some(module) {
            let mut trial = subst.clone();
            if let Ok(ty) = infer_receiver_method_candidate(
                candidate,
                Some(operation),
                receiver_type,
                arg_types,
                &[],
                ctx,
                &mut trial,
            ) {
                *subst = trial;
                return Some(ty);
            }
        }
    }
    None
}
