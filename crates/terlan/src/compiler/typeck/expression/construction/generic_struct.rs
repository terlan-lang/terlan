use super::*;

/// Infers one implication-constrained generic struct construction.
///
/// The struct is adapted to the existing bounded function scheme so generic
/// unification and structural implication evidence use the same fail-closed
/// checker as ordinary function calls.
pub(in super::super) fn infer_generic_struct_construction(
    name: &str,
    type_args: &[SyntaxTypeOutput],
    arguments: &[(String, Type)],
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let scheme = ctx.struct_schemes.get(name)?;
    if scheme.generic_params.is_empty() {
        return None;
    }

    let field_types = scheme.fields.iter().cloned().collect::<HashMap<_, _>>();
    let mut supplied = SuppliedFields::new(name);
    let mut params = Vec::with_capacity(arguments.len());
    let mut args = Vec::with_capacity(arguments.len());
    for (source_name, actual) in arguments {
        let (field_name, requested_private) = split_private_field_spelling(source_name);
        if !supplied.insert(field_name, errors) {
            continue;
        }
        let Some(expected) = field_types.get(field_name) else {
            errors.push(format!("unknown field `{field_name}` on struct `{name}`"));
            continue;
        };
        if let Some(message) = struct_field_visibility_error(
            name,
            field_name,
            requested_private,
            ctx.struct_field_visibility,
            ctx.imported_type_names,
            ctx.current_module,
        ) {
            errors.push(message);
        }
        params.push(expected.clone());
        args.push(actual.clone());
    }
    if !supplied.require(field_types.keys(), errors) || params.len() != arguments.len() {
        return Some(Type::Dynamic);
    }

    let callable = FunctionScheme {
        skip_inference: Vec::new(),
        params,
        ret: qualify_type_names(
            &Type::Named {
                module: None,
                name: name.to_string(),
                args: scheme.params.iter().copied().map(Type::Var).collect(),
            },
            ctx.imported_type_names,
        ),
        generic_params: scheme.generic_params.clone(),
        bounds: scheme.bounds.clone(),
    };
    Some(
        infer_function_with_explicit_type_args(&callable, Some(name), &args, type_args, ctx, subst)
            .unwrap_or_else(|message| {
                errors.push(message);
                Type::Dynamic
            }),
    )
}

/// Named arguments and raw record fields share a single instantiation of
/// the struct parameters, in the order the caller provided the fields.
pub(in super::super) fn contextual_field_types<'a, 'b>(
    name: &str,
    names: impl Iterator<Item = Option<&'a str>>,
    arguments: impl Iterator<Item = Option<&'b Type>> + Clone,
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Option<Vec<Type>> {
    let generic = ctx.struct_schemes.get(name);
    let params = names
        .map(|key| {
            let (field, _) = split_private_field_spelling(key?);
            match generic {
                Some(scheme) => scheme
                    .fields
                    .iter()
                    .find(|(key, _)| key == field)
                    .map(|(_, ty)| ty.clone()),
                None => ctx.struct_fields.get(name)?.get(field).cloned(),
            }
        })
        .collect::<Option<Vec<_>>>()?;
    let scheme = FunctionScheme {
        params,
        ret: Type::Named {
            module: None,
            name: name.to_owned(),
            args: generic
                .into_iter()
                .flat_map(|s| s.params.iter().copied().map(Type::Var))
                .collect(),
        },
        generic_params: generic
            .map(|s| s.generic_params.clone())
            .unwrap_or_default(),
        bounds: generic.map(|s| s.bounds.clone()).unwrap_or_default(),
        skip_inference: Vec::new(),
    };
    contextual_parameters(&scheme, arguments, type_args, false, ctx, subst)
}

pub(super) fn infer_field_arguments(
    expr: &SyntaxExprOutput,
    name: &str,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Vec<(String, Type)> {
    let known = expr
        .fields
        .iter()
        .map(|field| {
            (!calls::defer_argument(&field.value, locals, ctx))
                .then(|| infer_syntax_expr(&field.value, locals, ctx, subst, errors))
        })
        .collect::<Vec<_>>();
    let contracts = if known.iter().any(Option::is_none) {
        contextual_field_types(
            name,
            expr.fields.iter().map(|field| Some(field.key.as_str())),
            known.iter().map(Option::as_ref),
            &expr.type_args,
            ctx,
            subst,
        )
    } else {
        None
    };
    expr.fields
        .iter()
        .zip(known)
        .enumerate()
        .map(|(index, (field, known))| {
            let actual = known.unwrap_or_else(|| {
                let expected = contracts.as_ref().and_then(|types| types.get(index));
                infer_syntax_expr_in_context(&field.value, expected, locals, ctx, subst, errors)
            });
            (field.key.clone(), actual)
        })
        .collect()
}
