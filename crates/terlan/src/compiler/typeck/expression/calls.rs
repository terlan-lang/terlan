use super::*;
mod callback_arguments;
mod function_value;
mod host_array_arguments;
mod imported;
mod local;
mod macro_call;
mod receiver;
mod remote;
pub(super) use remote::qualify_imported_named_heads;

/// Enforces concrete type metadata for parameterized AOT process operations.
fn require_explicit_process_value_type(
    module: &str,
    function: &str,
    type_args: &[SyntaxTypeOutput],
) -> Result<(), String> {
    let typed_process_operation = (module == "std.vm.Process"
        && matches!(
            function,
            "entry"
                | "current"
                | "spawn"
                | "send"
                | "receive"
                | "link"
                | "monitor"
                | "resource_kind"
                | "acquire"
                | "cancel"
        ))
        || (module == "std.vm.Message" && matches!(function, "wrap" | "unwrap"));
    if typed_process_operation && type_args.len() != 1 {
        return Err(format!(
            "{}.{} requires exactly one explicit concrete type argument",
            module, function
        ));
    }
    Ok(())
}
mod template;

/// Inferred and source-declared argument metadata for one call site.
#[derive(Clone, Copy)]
struct SyntaxCallArguments<'a> {
    call: &'a SyntaxExprOutput,
    types: &'a [Type],
    type_args: &'a [SyntaxTypeOutput],
    names: &'a [Option<String>],
    expressions: &'a [SyntaxExprOutput],
    locals: &'a HashMap<String, Type>,
}

pub(super) use function_value::*;
use imported::*;
use local::*;
pub(super) use macro_call::*;
pub(crate) use receiver::qualified_constrained_methods;
use receiver::*;
pub(super) use remote::*;
use template::*;

/// Infers a named call expression.
///
/// Inputs:
/// - `expr`: syntax-output call expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - Resolved call return type.
///
/// Transformation:
/// - Infers argument types first, then routes the call through constructor,
///   local, remote, receiver, trait, intrinsic, and import dispatch.
pub(super) fn infer_syntax_call_expr(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let has_lambda = expr
        .children
        .iter()
        .skip(1)
        .any(callback_arguments::needs_context);
    let receiver_type = if has_lambda {
        syntax_call_receiver(expr)
            .map(|receiver| infer_syntax_expr(receiver, locals, ctx, subst, errors))
    } else {
        None
    };
    let mut arg_types = infer_syntax_call_arg_types(expr, locals, ctx, subst, errors);
    if has_lambda {
        let parameters = callback_arguments::parameters(
            expr,
            &arg_types,
            receiver_type.as_ref(),
            locals,
            ctx,
            subst,
        );
        for (index, arg) in expr.children.iter().skip(1).enumerate() {
            if callback_arguments::needs_context(arg) {
                let expected = parameters
                    .as_ref()
                    .and_then(|all| all.get(index))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                arg_types[index] = infer_syntax_fun_expr_with_parameters(
                    arg, expected, locals, ctx, subst, errors,
                );
            }
        }
    }
    infer_syntax_call_with_arg_types(
        expr,
        &arg_types,
        receiver_type.as_ref(),
        locals,
        ctx,
        subst,
        errors,
    )
}

fn syntax_call_receiver(expr: &SyntaxExprOutput) -> Option<&SyntaxExprOutput> {
    if expr.remote.is_some() {
        return None;
    }
    expr.children
        .first()
        .filter(|callee| callee.kind == SyntaxExprKind::FieldAccess)?
        .children
        .first()
}

/// Infers call argument types with available local-call context.
///
/// Inputs:
/// - `expr`: syntax-output call expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - Argument types in source order.
///
/// Transformation:
/// - For ordinary local calls with a known exact signature, supplies each
///   argument's expected parameter type to contextual expressions such as
///   `Module.member` function values. All other calls use ordinary expression
///   inference.
fn infer_syntax_call_arg_types(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Vec<Type> {
    let expected_arg_types = exact_local_call_expected_arg_types(expr, ctx, subst);
    expr.children
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, arg)| {
            if callback_arguments::needs_context(arg) {
                return Type::Dynamic;
            }
            if arg.kind == SyntaxExprKind::Var {
                let name = arg.text.as_deref().unwrap_or_default();
                if infer_syntax_var(name, locals, ctx, &mut Vec::new()).is_none()
                    && !ctx.signatures.keys().any(|(function, _)| function == name)
                    && !ctx.function_imports.contains_key(name)
                {
                    errors.push(format!("unresolved value `{name}`"));
                }
            }
            expected_arg_types
                .as_ref()
                .and_then(|expected| expected.get(index))
                .and_then(Option::as_ref)
                .and_then(|expected| {
                    infer_syntax_expr_with_expected(arg, expected, locals, ctx, subst, errors)
                })
                .unwrap_or_else(|| infer_syntax_expr(arg, locals, ctx, subst, errors))
        })
        .collect()
}

/// Builds positional expected argument types for an exact local function call.
///
/// Inputs:
/// - `expr`: syntax-output call expression.
/// - `ctx`: expression inference context containing local function signatures.
/// - `subst`: active substitution table used when instantiating generic
///   function schemes.
///
/// Output:
/// - Expected source-argument types when the call head is a direct local
///   function and the supplied arity exactly matches a known declaration.
/// - `None` for remote calls, receiver calls, constructors, imports, or calls
///   whose local signature is not exact.
///
/// Transformation:
/// - Parses the local function scheme, instantiates generic variables, and
///   maps named arguments back to declaration slots without changing source
///   argument order.
fn exact_local_call_expected_arg_types(
    expr: &SyntaxExprOutput,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Option<Vec<Option<Type>>> {
    if expr.remote.is_some() || !syntax_callee_is_var(expr) {
        return None;
    }
    let function_name = syntax_callee_name(expr)?;
    let supplied_arity = expr.children.len().saturating_sub(1);
    let symbol = ctx
        .local_fns
        .get(&(function_name.to_string(), supplied_arity))?;
    let scheme = parse_symbol_scheme(symbol)?;
    let instantiated = ctx.instantiate_function(
        &scheme,
        next_function_type_var(&[], subst).max(ctx.fresh_type_var_floor),
    );
    let param_names = symbol
        .params
        .iter()
        .map(|param| param.name.as_str())
        .collect::<Vec<_>>();

    let mut next_positional = 0;
    Some(
        expr.arg_names
            .iter()
            .map(|arg_name| {
                let slot = if let Some(arg_name) = arg_name {
                    param_names.iter().position(|param| param == arg_name)
                } else {
                    while next_positional < param_names.len()
                        && expr
                            .arg_names
                            .iter()
                            .any(|name| name.as_deref() == Some(param_names[next_positional]))
                    {
                        next_positional += 1;
                    }
                    let slot = (next_positional < param_names.len()).then_some(next_positional);
                    next_positional += 1;
                    slot
                }?;
                instantiated.params.get(slot).cloned()
            })
            .collect(),
    )
}

/// Infers one expression with a contextual expected type when supported.
///
/// Inputs:
/// - `expr`: argument expression.
/// - `expected`: expected parameter type from the receiving call.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - Contextually inferred type for supported forms.
/// - `None` when the expression has no contextual inference behavior.
///
/// Transformation:
/// - Uses field expectations to check record literals and exact JavaScript
///   strings. Function expectations resolve overloaded module member values.
pub(crate) fn infer_syntax_expr_with_expected(
    expr: &SyntaxExprOutput,
    expected: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    match expr.kind {
        SyntaxExprKind::Binary | SyntaxExprKind::Map => {
            let expected = qualify_imported_named_heads(&apply_subst(expected, subst), ctx);
            let expected = expand_type_aliases(&expected, ctx.aliases);
            if let SyntaxExprKind::Binary = expr.kind {
                let literal = serde_json::from_str::<String>(expr.text.as_deref()?).ok()?;
                return string_literal_type(&expected, &literal, ctx);
            }
            let Type::Map(fields) = expected else {
                return None;
            };
            Some(infer_syntax_map_expr(
                expr, &fields, locals, ctx, subst, errors,
            ))
        }
        _ => infer_imported_module_member_function_value_with_expected(
            expr, expected, ctx, subst, errors,
        ),
    }
}

fn string_literal_type(ty: &Type, literal: &str, ctx: &ExprInferContext<'_>) -> Option<Type> {
    if crate::terlan_typeck::type_system::js_string_literal(ty) == Some(literal) {
        return Some(ty.clone());
    }
    match ty {
        Type::Union(members) => members
            .iter()
            .find_map(|member| string_literal_type(member, literal, ctx)),
        Type::Named { module, name, args } if args.is_empty() => {
            let module = crate::terlan_hir::public_type_path(
                module.as_deref().unwrap_or(ctx.current_module),
                name,
            );
            crate::support::js_binding_registry::contains_string_literal(&module, literal)
                .then(|| ty.clone())
        }
        _ => None,
    }
}

fn const_method_parameter(
    scheme: &FunctionScheme,
    parameter: &Type,
    ctx: &ExprInferContext<'_>,
) -> Option<&'static [serde_json::Value]> {
    scheme.bounds.iter().find_map(|bound| {
        use crate::support::js_binding_registry as bindings;
        if is_typescript_method_bound(&bound.trait_name, ctx) {
            return matches!(&bound.trait_args[..], [Type::LiteralAtom(operation), _, input, _]
                if input == parameter && bindings::typescript_method_has_const_input(operation))
            .then_some(&[][..]);
        }
        let [input, Type::Named {
            module: Some(module),
            name,
            args,
        }] = bound.trait_args.as_slice()
        else {
            return None;
        };
        if bound.trait_name != STRUCTURAL_IMPLICATION_BOUND
            || input != parameter
            || crate::terlan_hir::public_type_path(module, name) != bindings::TYPESCRIPT_ARGUMENT
        {
            return None;
        }
        let [Type::LiteralAtom(operation), _, _] = args.as_slice() else {
            return None;
        };
        bindings::typescript_argument_widened_fields(operation)
    })
}

fn const_method_argument_type(
    expr: &SyntaxExprOutput,
    ty: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    widened_fields: &[serde_json::Value],
) -> Type {
    let mut ty = ty.clone();
    let mut trial = None;
    let mut infer_element = |item: &SyntaxExprOutput| {
        let trial = trial.get_or_insert_with(|| subst.clone());
        call_observations::capture(|| infer_syntax_expr(item, locals, ctx, trial, &mut Vec::new()))
            .0
    };
    if let (Some(callback), Type::Named { args, .. }) =
        (const_tuple_pack_callback(expr, &ty, locals, ctx), &mut ty)
    {
        if let [callback_type] = args.as_mut_slice() {
            preserve_const_literals(callback, callback_type, widened_fields, &mut infer_element);
        }
    } else {
        preserve_const_literals(expr, &mut ty, widened_fields, &mut infer_element);
    }
    ty
}

fn const_tuple_pack_callback<'a>(
    expr: &'a SyntaxExprOutput,
    ty: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
) -> Option<&'a SyntaxExprOutput> {
    if expr.kind != SyntaxExprKind::Call
        || !expr.type_args.is_empty()
        || expr.arg_names.iter().any(Option::is_some)
    {
        return None;
    }
    let arity = expr.children.len().checked_sub(1)?;
    let function = syntax_callee_name(expr)?;
    if expr.remote.is_none()
        && (locals.contains_key(function)
            || ctx.local_fns.contains_key(&(function.to_owned(), arity)))
    {
        return None;
    }
    let (module, operation) = host_call_target(expr, function, ctx)?;
    let Type::Named {
        module: Some(owner),
        name,
        args,
    } = qualify_imported_named_heads(ty, ctx)
    else {
        return None;
    };
    if !matches!(args.as_slice(), [Type::Function { .. }]) {
        return None;
    }
    let result = crate::terlan_hir::public_type_path(&owner, &name);
    let callback = expr.children.last()?;
    (callback.kind == SyntaxExprKind::Fun
        && crate::support::js_binding_registry::tuple_pack_preserves_final_type(
            module, operation, arity, &result,
        ))
    .then_some(callback)
}

fn preserve_const_literals(
    expr: &SyntaxExprOutput,
    ty: &mut Type,
    widened_fields: &[serde_json::Value],
    infer_element: &mut impl FnMut(&SyntaxExprOutput) -> Type,
) {
    match (&expr.kind, ty) {
        (SyntaxExprKind::Binary, ty @ Type::Binary) => {
            if let Some(literal) = expr
                .text
                .as_deref()
                .and_then(|text| serde_json::from_str::<String>(text).ok())
            {
                *ty = Type::Named {
                    module: Some("std.js.String".into()),
                    name: "Literal".into(),
                    args: vec![Type::LiteralAtom(literal)],
                };
            }
        }
        (SyntaxExprKind::Map, Type::Map(fields)) => {
            for (source, field) in expr.fields.iter().zip(fields) {
                if widened_fields.iter().any(|key| {
                    key.as_str().is_some_and(|key| {
                        crate::support::js_binding_registry::record_key_matches(&field.key, key)
                    })
                }) {
                    continue;
                }
                preserve_const_literals(&source.value, &mut field.value, &[], infer_element);
            }
        }
        (SyntaxExprKind::Fun, Type::Function { ret, .. }) => {
            if let [clause] = expr.clauses.as_slice() {
                if clause.guard.is_none() {
                    preserve_const_literals(&clause.body, ret, widened_fields, infer_element);
                }
            }
        }
        (SyntaxExprKind::Tuple, Type::Tuple(items)) => {
            for (source, ty) in expr.children.iter().zip(items) {
                preserve_const_literals(source, ty, &[], infer_element);
            }
        }
        (SyntaxExprKind::List, ty @ Type::List(_))
        | (SyntaxExprKind::Array, ty @ Type::Array { .. }) => {
            *ty = Type::Tuple(
                expr.children
                    .iter()
                    .map(|item| {
                        let mut ty = infer_element(item);
                        preserve_const_literals(item, &mut ty, &[], infer_element);
                        ty
                    })
                    .collect(),
            );
        }
        _ => {}
    }
}

/// Infers a call expression after argument types are known.
///
/// Inputs:
/// - `expr`: call expression.
/// - `arg_types`: previously inferred argument types.
/// - `locals`, `ctx`, `subst`, and `errors`: active inference state.
///
/// Output:
/// - Resolved call return type.
///
/// Transformation:
/// - Applies call resolution without re-inferring arguments so function-value
///   callers share ordinary dispatch.
fn infer_syntax_call_with_arg_types(
    expr: &SyntaxExprOutput,
    arg_types: &[Type],
    inferred_receiver: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    if expr.remote.is_none() {
        if let Some(receiver) = syntax_call_receiver(expr) {
            let receiver_type = inferred_receiver
                .cloned()
                .unwrap_or_else(|| infer_syntax_expr(receiver, locals, ctx, subst, errors));
            if let Some(ty) = infer_syntax_primitive_receiver_method_call(
                expr,
                arg_types,
                &receiver_type,
                ctx,
                subst,
                errors,
            ) {
                return ty;
            }
            if let Some(ty) = infer_syntax_receiver_method_call(
                expr,
                arg_types,
                &receiver_type,
                locals,
                ctx,
                subst,
                errors,
            ) {
                return ty;
            }
            if let Some(ty) = infer_syntax_trait_receiver_method_call(
                expr,
                arg_types,
                &receiver_type,
                ctx,
                subst,
                errors,
            ) {
                return ty;
            }

            let callee = expr
                .children
                .first()
                .expect("receiver calls have a field-access callee");
            let callee_type = apply_subst(
                &infer_syntax_field_access(callee, locals, ctx, subst, errors),
                subst,
            );
            if let Type::Function {
                ref params,
                ref ret,
            } = callee_type
            {
                if expr.arg_names.iter().any(Option::is_some) {
                    errors.push("function-valued fields do not accept named arguments".to_string());
                    return Type::Dynamic;
                }
                if params.len() != arg_types.len() {
                    errors.push(format!(
                        "function arity mismatch: expected {} args, found {}",
                        params.len(),
                        arg_types.len()
                    ));
                    return Type::Dynamic;
                }
                for (expected, actual) in params.iter().zip(arg_types) {
                    if let Err(message) = unify(expected, actual, subst) {
                        errors.push(message);
                    }
                }
                return apply_subst(ret.as_ref(), subst);
            }
            if !matches!(callee_type, Type::Dynamic) {
                let field = callee.text.as_deref().unwrap_or_default();
                errors.push(format!(
                    "field `{field}` is not callable; found {}",
                    pretty_type(&callee_type)
                ));
            }
            return Type::Dynamic;
        }
    }

    let Some(function_name) = syntax_callee_name(expr) else {
        return Type::Dynamic;
    };

    if expr.remote.is_none() && function_name == "String" && arg_types.len() == 1 {
        return Type::Binary;
    }
    if expr.remote.is_none() {
        if let Some(return_type) =
            infer_primitive_from_string_constructor(function_name, arg_types, errors)
        {
            return return_type;
        }
    }

    if expr.remote.is_none() && syntax_callee_is_var(expr) {
        if let Some(template_result) =
            infer_syntax_template_call(function_name, expr, locals, ctx, subst, errors)
        {
            return template_result;
        }

        if ctx.current_constructor_target == Some(function_name) {
            if let Some(constructed) = infer_default_struct_constructor_call(
                function_name,
                arg_types,
                &expr.arg_names,
                ctx,
                subst,
                errors,
            ) {
                return constructed;
            }
        }

        if let Some(constructed) =
            infer_constructor_call(function_name, arg_types, expr, ctx, subst, errors)
        {
            return constructed;
        }

        if let Some(imported) = ctx.constructor_aliases.get(function_name) {
            if let Some((module, interface)) = imported.module.as_deref().and_then(|module| {
                ctx.interface_map
                    .get(module)
                    .map(|interface| (module, interface))
            }) {
                if let Some(schemes) = parse_interface_constructor_schemes(
                    interface
                        .constructors
                        .get(&imported.name)
                        .map(Vec::as_slice),
                    interface,
                    ctx.aliases,
                ) {
                    if let Some(constructed) = infer_constructor_schemes(
                        function_name,
                        &schemes,
                        arg_types,
                        expr,
                        ctx,
                        subst,
                        errors,
                    ) {
                        let interface_aliases = interface_type_aliases(interface);
                        return expand_type_aliases(&constructed, &interface_aliases);
                    }
                }
                if module != ctx.current_module && interface.opaque_types.contains(&imported.name) {
                    errors.push(format!(
                        "cannot construct opaque type {}.{} outside defining module",
                        module, imported.name
                    ));
                    return Type::Dynamic;
                }
            }
        }

        if let Some(constructed) = infer_default_struct_constructor_call(
            function_name,
            arg_types,
            &expr.arg_names,
            ctx,
            subst,
            errors,
        ) {
            return constructed;
        }

        if let Some(constructed) =
            infer_opaque_constructor(function_name, arg_types, ctx.aliases, errors)
        {
            return constructed;
        }

        if let Some(Type::Function { params, ret }) =
            locals.get(function_name).map(|ty| apply_subst(ty, subst))
        {
            if params.len() != arg_types.len() {
                errors.push(format!(
                    "function arity mismatch: expected {} args, found {}",
                    params.len(),
                    arg_types.len()
                ));
                return Type::Dynamic;
            }

            for (expected, actual) in params.iter().zip(arg_types.iter()) {
                if let Err(message) = unify(expected, actual, subst) {
                    errors.push(message);
                }
            }

            return apply_subst(ret.as_ref(), subst);
        }

        if is_constructor_name(function_name) {
            let diagnostic_span = expr
                .children
                .first()
                .map(|callee| callee.span.into())
                .unwrap_or_else(|| expr.span.into());
            errors.push(spanned_expression_error(
                diagnostic_span,
                format!(
                    "unknown constructor {} / {}",
                    function_name,
                    arg_types.len()
                ),
            ));
            return Type::Dynamic;
        }
    }

    if let Some((module, operation)) = host_call_target(expr, function_name, ctx) {
        if let Some(result) =
            infer_direct_indexed_call(expr, module, operation, arg_types, ctx, subst)
        {
            return result;
        }
        if let Some(result) =
            infer_direct_constrained_call(expr, module, operation, arg_types, ctx, subst, errors)
        {
            return result;
        }
        if let Some((projection, consumed)) =
            super::super::fixed_host_function(expr, module, operation)
        {
            let tail = &arg_types[consumed..];
            return infer_syntax_remote_call(
                module,
                projection,
                SyntaxCallArguments {
                    call: expr,
                    types: tail,
                    type_args: &[],
                    names: &vec![None; tail.len()],
                    expressions: &expr.children[1 + consumed..],
                    locals,
                },
                ctx,
                subst,
                errors,
            );
        }
    }
    if let Some(module_name) = expr.remote.as_deref() {
        return infer_syntax_remote_call(
            module_name,
            function_name,
            SyntaxCallArguments {
                call: expr,
                types: arg_types,
                type_args: &expr.type_args,
                names: &expr.arg_names,
                expressions: &expr.children[1..],
                locals,
            },
            ctx,
            subst,
            errors,
        );
    }

    infer_syntax_local_call(
        function_name,
        SyntaxCallArguments {
            call: expr,
            types: arg_types,
            type_args: &expr.type_args,
            names: &expr.arg_names,
            expressions: &expr.children[1..],
            locals,
        },
        ctx,
        subst,
        errors,
    )
}

fn host_call_target<'a>(
    expr: &'a SyntaxExprOutput,
    function: &'a str,
    ctx: &'a ExprInferContext<'_>,
) -> Option<(&'a str, &'a str)> {
    let (module, function) = if let Some(module) = expr.remote.as_deref() {
        (module, function)
    } else {
        let [import] = ctx.function_imports.get(function)?.as_slice() else {
            return None;
        };
        if builtin_call(function, expr.children.len().saturating_sub(1)).is_some() {
            return None;
        }
        (import.module.as_str(), import.function.as_str())
    };
    let module = ctx
        .module_aliases
        .get(module)
        .map_or(module, String::as_str);
    Some((module, function))
}

/// Infers primitive constructors backed by `from_string`.
fn infer_primitive_from_string_constructor(
    function_name: &str,
    arg_types: &[Type],
    errors: &mut Vec<String>,
) -> Option<Type> {
    let inner = match function_name {
        "Bool" => Type::Bool,
        "Int" => Type::Int,
        "Float" => Type::Float,
        _ => return None,
    };
    if arg_types.len() != 1 {
        return None;
    }
    if !matches!(arg_types[0], Type::Binary | Type::Dynamic) {
        errors.push(format!(
            "{} constructor expects String, found {}",
            function_name,
            pretty_type(&arg_types[0])
        ));
        return Some(Type::Dynamic);
    }
    Some(structural_option_type(inner))
}

/// Infers one receiver-method candidate with linked receiver generics.
///
/// Inputs:
/// - `candidate`: receiver dispatch candidate selected by method name/arity.
/// - `function_name`: optional diagnostic label for the method.
/// - `receiver_type`: inferred type of the receiver expression.
/// - `arg_types`: inferred non-receiver argument types after default
///   completion.
/// - `type_args`: explicit generic arguments supplied at the call site.
/// - `ctx` and `subst`: active inference context and substitutions.
///
/// Output:
/// - Candidate return type when the receiver and arguments satisfy the method
///   signature.
/// - Diagnostic text when this candidate does not accept the call.
///
/// Transformation:
/// - Builds a synthetic function scheme whose first parameter is the receiver
///   type, freshens that complete scheme once, then infers the call without a
///   second freshening step. This keeps receiver generics such as
///   `Map[K, V]` tied to method parameters and return types.
pub(super) fn infer_receiver_method_candidate(
    candidate: &ReceiverMethodDispatchSignature,
    function_name: Option<&str>,
    receiver_type: &Type,
    arg_types: &[Type],
    type_args: &[SyntaxTypeOutput],
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<Type, String> {
    let combined_scheme = receiver_call_scheme(candidate, ctx);
    let mut combined_args = Vec::with_capacity(arg_types.len() + 1);
    combined_args.push(qualify_imported_named_heads(receiver_type, ctx));
    combined_args.extend(
        arg_types
            .iter()
            .map(|arg| qualify_imported_named_heads(arg, ctx)),
    );
    infer_function_with_explicit_type_args(
        &combined_scheme,
        function_name,
        &combined_args,
        type_args,
        ctx,
        subst,
    )
}

fn receiver_call_scheme(
    candidate: &ReceiverMethodDispatchSignature,
    ctx: &ExprInferContext,
) -> FunctionScheme {
    let candidate_receiver_type = qualify_imported_named_heads(&candidate.receiver_type, ctx);
    let method_params = candidate
        .scheme
        .params
        .iter()
        .map(|param| qualify_imported_named_heads(param, ctx))
        .collect::<Vec<_>>();
    let method_return = qualify_imported_named_heads(&candidate.scheme.ret, ctx);
    let mut params = Vec::with_capacity(method_params.len() + 1);
    params.push(candidate_receiver_type);
    params.extend(method_params);
    FunctionScheme {
        skip_inference: if candidate.scheme.skip_inference.is_empty() {
            Vec::new()
        } else {
            std::iter::once(false)
                .chain(candidate.scheme.skip_inference.iter().copied())
                .collect()
        },
        params,
        ret: method_return,
        generic_params: candidate.scheme.generic_params.clone(),
        bounds: candidate.scheme.bounds.clone(),
    }
}

/// Extracts the source-visible callee name from a call expression.
///
/// Inputs:
/// - `expr`: syntax-output call expression.
///
/// Output:
/// - Callee text when the call head is a variable or atom.
///
/// Transformation:
/// - Reads the first call child and returns its preserved text only for
///   name-like callee nodes.
pub(crate) fn syntax_callee_name(expr: &SyntaxExprOutput) -> Option<&str> {
    expr.children.first().and_then(|callee| match callee.kind {
        SyntaxExprKind::Atom | SyntaxExprKind::Var => callee.text.as_deref(),
        _ => None,
    })
}

/// Checks whether a call expression's callee is a variable node.
///
/// Inputs:
/// - `expr`: syntax-output call expression.
///
/// Output:
/// - `true` when the first child is a variable callee.
///
/// Transformation:
/// - Examines only the call head shape without resolving the identifier.
pub(super) fn syntax_callee_is_var(expr: &SyntaxExprOutput) -> bool {
    matches!(
        expr.children.first().map(|callee| callee.kind),
        Some(SyntaxExprKind::Var)
    )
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
fn infer_default_struct_constructor_call(
    function_name: &str,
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
        if let Some(inferred) =
            infer_generic_struct_construction(function_name, &named_arguments, ctx, subst, errors)
        {
            return Some(inferred);
        }
    }
    let mut supplied = HashSet::new();

    for (index, actual) in arg_types.iter().enumerate() {
        let Some(source_field_name) = arg_names.get(index).and_then(Option::as_deref) else {
            errors.push(format!(
                "struct constructor `{}` requires named field arguments",
                function_name
            ));
            continue;
        };
        let (field_name, requested_private) = split_private_field_spelling(source_field_name);
        if !supplied.insert(field_name.to_string()) {
            errors.push(format!(
                "duplicate field `{}` in struct constructor `{}`",
                field_name, function_name
            ));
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

    for field_name in field_types.keys() {
        if !supplied.contains(field_name) {
            errors.push(format!(
                "missing field `{}` in struct constructor `{}`",
                field_name, function_name
            ));
        }
    }

    Some(qualify_type_names(
        &Type::Named {
            module: None,
            name: function_name.to_string(),
            args: Vec::new(),
        },
        ctx.imported_type_names,
    ))
}
