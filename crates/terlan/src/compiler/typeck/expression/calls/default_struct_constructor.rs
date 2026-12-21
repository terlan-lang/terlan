use super::*;

/// Field context and call resolution must agree inside constructor bodies.
/// An empty call delegates when an overload accepts zero arguments, including
/// one with defaults. Otherwise validate the empty field list as usual.
pub(super) fn uses_struct_fields(
    name: &str,
    arity: usize,
    arg_names: &[Option<String>],
    ctx: &ExprInferContext,
) -> bool {
    if !ctx.struct_fields.contains_key(name) {
        return false;
    }
    let Some(constructors) = ctx.constructors.get(name) else {
        return true;
    };
    ctx.current_constructor_target == Some(name)
        && (arg_names.iter().any(Option::is_some)
            || (arity == 0 && !constructors.iter().any(|scheme| scheme.accepts_arity(0))))
}

/// Infers the compiler-provided field-assignment constructor for a struct.
///
/// Inputs:
/// - `function_name`: source call head, expected to name a visible struct.
/// - `arg_types`: inferred argument types in source order.
/// - `arg_names`: field names supplied by named call arguments.
/// - `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - `Some(Type::Named)` when `function_name` resolves to a visible struct.
/// - `None` when the call head is not a struct name.
///
/// Transformation:
/// - Treats `User(name = value)` as the default struct constructor, requiring
///   explicit field assignments, rejecting unknown/duplicate/missing fields,
///   enforcing field visibility, and unifying each supplied value with the
///   declared field type.
pub(super) fn infer_default_struct_constructor_call(
    function_name: &str,
    type_args: &[SyntaxTypeOutput],
    arg_types: &[Type],
    arg_names: &[Option<String>],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    let field_types = ctx.struct_fields.get(function_name)?;
    if ctx.constructors.contains_key(function_name)
        && ctx.current_constructor_target != Some(function_name)
    {
        errors.push(format!(
            "implicit struct constructor `{}` is disabled because explicit constructors are declared",
            function_name
        ));
        return Some(Type::Dynamic);
    }
    let named_arguments = arg_types
        .iter()
        .zip(arg_names)
        .filter_map(|(ty, name)| name.as_ref().map(|name| (name.clone(), ty.clone())))
        .collect::<Vec<_>>();
    if named_arguments.len() == arg_types.len() {
        if let Some(inferred) = infer_generic_struct_construction(
            function_name,
            type_args,
            &named_arguments,
            ctx,
            subst,
            errors,
        ) {
            return Some(inferred);
        }
    }
    let mut supplied = construction::SuppliedFields::new(function_name);

    for (index, actual) in arg_types.iter().enumerate() {
        let Some(source_field_name) = arg_names.get(index).and_then(Option::as_deref) else {
            errors.push(format!(
                "struct constructor `{}` requires named field arguments",
                function_name
            ));
            continue;
        };
        let (field_name, requested_private) = split_private_field_spelling(source_field_name);
        if !supplied.insert(field_name, errors) {
            continue;
        }

        let Some(expected) = field_types.get(field_name) else {
            errors.push(format!(
                "unknown field `{}` on struct `{}`",
                field_name, function_name
            ));
            continue;
        };
        if let Some(message) = struct_field_visibility_error(
            function_name,
            field_name,
            requested_private,
            ctx.struct_field_visibility,
            ctx.imported_type_names,
            ctx.current_module,
        ) {
            errors.push(message);
        }

        let expected_expanded = expand_type_aliases(expected, ctx.aliases);
        let actual_expanded = expand_type_aliases(actual, ctx.aliases);
        if let Err(message) = unify(&expected_expanded, &actual_expanded, subst) {
            errors.push(format!(
                "field `{}` on struct `{}` {}",
                field_name, function_name, message
            ));
        }
    }

    supplied.require(field_types.keys(), errors);

    Some(qualify_type_names(
        &Type::Named {
            module: None,
            name: function_name.to_string(),
            args: Vec::new(),
        },
        ctx.imported_type_names,
    ))
}
