use super::*;

pub(in super::super) struct GenericStruct<'a> {
    name: &'a str,
    scheme: &'a StructScheme,
}

pub(in super::super) fn generic_scheme<'a>(
    name: &'a str,
    ctx: &'a ExprInferContext<'_>,
) -> Option<GenericStruct<'a>> {
    ctx.struct_schemes
        .get(name)
        .filter(|scheme| !scheme.generic_params.is_empty())
        .map(|scheme| GenericStruct { name, scheme })
}

impl GenericStruct<'_> {
    /// Infers one implication-constrained generic struct construction.
    ///
    /// The struct is adapted to the existing bounded function scheme so generic
    /// unification and structural implication evidence use the same fail-closed
    /// checker as ordinary function calls.
    pub(in super::super) fn infer<'a>(
        self,
        type_args: &[SyntaxTypeOutput],
        names: impl Iterator<Item = &'a str>,
        args: &[Type],
        ctx: &ExprInferContext<'_>,
        subst: &mut HashMap<TypeVarId, Type>,
        errors: &mut Vec<String>,
    ) -> Type {
        let Self { name, scheme } = self;
        let mut valid = true;
        let field_types = scheme
            .fields
            .iter()
            .map(|(key, ty)| (key.as_str(), ty))
            .collect::<HashMap<_, _>>();
        let mut supplied = SuppliedFields::new(name);
        let mut params = Vec::with_capacity(scheme.fields.len());
        for source_name in names {
            let (field_name, requested_private) = split_private_field_spelling(source_name);
            if !supplied.insert(field_name, errors) {
                valid = false;
                continue;
            }
            let Some(&expected) = field_types.get(field_name) else {
                errors.push(format!("unknown field `{field_name}` on struct `{name}`"));
                valid = false;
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
        }
        if !supplied.require(scheme.fields.iter().map(|(key, _)| key), errors) || !valid {
            return Type::Dynamic;
        }

        let mut callable = constructor_scheme(name, Some(scheme), params);
        callable.ret = qualify_type_names(&callable.ret, ctx.imported_type_names);
        infer_function_with_explicit_type_args(&callable, Some(name), args, type_args, ctx, subst)
            .unwrap_or_else(|message| {
                errors.push(message);
                Type::Dynamic
            })
    }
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
    let scheme = constructor_scheme(name, generic, params);
    contextual_parameters(&scheme, arguments, type_args, false, ctx, subst)
}

fn constructor_scheme(
    name: &str,
    generic: Option<&StructScheme>,
    params: Vec<Type>,
) -> FunctionScheme {
    FunctionScheme {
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
    }
}

pub(super) fn infer_field_arguments(
    expr: &SyntaxExprOutput,
    name: &str,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Vec<Type>> {
    let inputs = calls::Inputs::new(
        expr.fields.len(),
        |index| expr.fields[index].value.as_ref(),
        locals,
        ctx,
    );
    let mut types = inputs.infer(None, locals, ctx, subst, errors)?;
    if inputs.needs_context() {
        let contracts = contextual_field_types(
            name,
            expr.fields.iter().map(|field| Some(field.key.as_str())),
            types.iter().map(Some),
            &expr.type_args,
            ctx,
            subst,
        );
        inputs.finish(&mut types, contracts.as_deref(), locals, ctx, subst, errors)?;
    }
    Some(types)
}
