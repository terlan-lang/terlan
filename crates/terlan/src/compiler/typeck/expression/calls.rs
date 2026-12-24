use super::*;
mod arguments;
mod callback_arguments;
pub(super) use callback_arguments::defer_argument;
mod default_struct_constructor;
mod direct;
mod function_value;
mod host_array_arguments;
mod imported;
mod local;
mod macro_call;
mod purity;
pub(super) use purity::{
    imported_call_is_pure, local_direct_receiver_is_pure, receiver_call_is_pure,
};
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

use arguments::{complete_function_arguments, SyntaxCallArguments};
use default_struct_constructor::*;
pub(super) use function_value::*;
use imported::*;
use local::*;
pub(super) use macro_call::*;
pub(crate) use receiver::qualified_constrained_methods;
use receiver::*;
pub(super) use receiver::{infer_current_bound_receiver_call, record_trait_dispatch};
pub(super) use remote::*;
use template::infer_syntax_template_call;
pub(in crate::compiler::typeck) use template::materialize_template_call;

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
    // Lowercase module names parse as field accesses. Normalize an
    // unshadowed provider before inferring either receiver or arguments.
    let qualified = qualified_field_call(expr, locals, ctx);
    let expr = qualified.as_ref().unwrap_or(expr);
    let Some((arg_types, receiver_type)) =
        infer_call_inputs(expr, None, locals, ctx, subst, errors)
    else {
        return Type::Dynamic;
    };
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

/// Both ordinary calls and effect checking need the receiver and sibling
/// arguments before they can select an overloaded or unannotated callback.
fn infer_call_inputs(
    expr: &SyntaxExprOutput,
    known_receiver: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<(Vec<Type>, Option<Type>)> {
    let deferred = expr
        .children
        .iter()
        .skip(1)
        .map(|arg| callback_arguments::defer_argument(arg, locals, ctx))
        .collect::<Vec<_>>();
    let needs_context = deferred.contains(&true);
    let infer_receiver = |subst: &mut HashMap<TypeVarId, Type>, errors: &mut Vec<String>| {
        if let Some(receiver) = known_receiver {
            return (Some(receiver.clone()), false);
        }
        let before = errors.len();
        let ty = syntax_call_receiver(expr).map(|receiver| {
            let trial = ctx
                .effectful_calls
                .receiver_trial
                .filter(|trial| trial.enter(expr, receiver, subst));
            let ty = infer_syntax_expr(receiver, locals, ctx, subst, errors);
            if let Some(trial) = trial.filter(|_| errors.len() == before) {
                trial.record(expr, &ty, subst);
            }
            ty
        });
        (ty, errors.len() > before)
    };
    let contextual_receiver = needs_context.then(|| infer_receiver(subst, errors));
    let mut arg_types = infer_syntax_call_arg_types(expr, &deferred, locals, ctx, subst, errors)?;
    let (receiver_type, diagnosed) =
        contextual_receiver.unwrap_or_else(|| infer_receiver(subst, errors));
    // Recovery from a failed receiver must not select a second provider.
    let receiver_type = receiver_type.map(|ty| match ty {
        Type::Var(_) if matches!(apply_subst(&ty, subst), Type::Dynamic) => Type::Dynamic,
        other => other,
    });
    if diagnosed && matches!(receiver_type, Some(Type::Dynamic)) {
        return None;
    }
    if needs_context {
        let parameters = callback_arguments::parameters(
            expr,
            &arg_types,
            receiver_type.as_ref(),
            locals,
            ctx,
            subst,
        );
        // Sibling callbacks share one instantiation. The final call check
        // still owns acceptance and diagnostics, including overload choice.
        let mut evidence = HashMap::new();
        // Keep open inputs separate from the substitutions used to resolve
        // a function reference. An anonymous function must be safe for
        // every value admitted by its declared input domain.
        let open_inputs = parameters
            .iter()
            .flatten()
            .zip(&arg_types)
            .filter_map(|(param, actual)| match (param, actual) {
                (Type::Var(id), Type::Dynamic) if !ctx.current_type_parameters.contains_key(id) => {
                    Some((*id, Type::Dynamic))
                }
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        for index in callback_arguments::dependency_order(&deferred, parameters.as_deref()) {
            let arg = &expr.children[index + 1];
            let expected = parameters
                .as_ref()
                .and_then(|all| all.get(index))
                .map(|ty| {
                    let ty = apply_subst(ty, &evidence);
                    if !open_inputs.is_empty() && callback_arguments::needs_context(arg) {
                        apply_subst(&ty, &open_inputs)
                    } else {
                        ty
                    }
                });
            let before = errors.len();
            let actual =
                infer_syntax_expr_in_context(arg, expected.as_ref(), locals, ctx, subst, errors);
            if errors.len() > before && matches!(actual, Type::Dynamic) {
                return None;
            }
            if let Some(contract) =
                expected.filter(|ty| errors.len() == before && max_type_var(ty).is_some())
            {
                // check_argument commits substitutions only on success.
                let _ = function_inference::check_argument(&contract, &actual, ctx, &mut evidence);
            }
            arg_types[index] = actual;
        }
    }
    Some((arg_types, receiver_type))
}

fn qualified_field_call(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
) -> Option<SyntaxExprOutput> {
    let receiver = syntax_call_receiver(expr)?;
    if receiver.kind != SyntaxExprKind::Var {
        return None;
    }
    use crate::terlan_typeck::checked_receiver_calls::{record_function_value, FunctionValue};
    let callee = expr.children.first()?;
    let (_, module) = construction::module_receiver(callee, locals, ctx)?;
    let target = FunctionValue {
        module: module.clone(),
        function: callee.text.clone()?,
        arity: expr.arity,
    };
    let mut call = expr.clone();
    target.qualify_call(&mut call);
    record_function_value(callee, target);
    Some(call)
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
/// - Argument types in source order, or no inputs after a failed inference.
///
/// Transformation:
/// - For ordinary local calls with a known exact signature, supplies each
///   argument's expected parameter type to contextual expressions such as
///   `Module.member` function values. All other calls use ordinary expression
///   inference.
fn infer_syntax_call_arg_types(
    expr: &SyntaxExprOutput,
    deferred: &[bool],
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Vec<Type>> {
    let expected_arg_types = exact_local_call_expected_arg_types(expr, ctx, subst);
    let mut failed = false;
    let inputs = expr
        .children
        .iter()
        .skip(1)
        .enumerate()
        .map(|(index, arg)| {
            if deferred[index] {
                // This slot awaits a callback. Only checked arguments can
                // bind a generic parameter, including a declared Dynamic.
                return Type::Placeholder;
            }
            let before = errors.len();
            let expected = expected_arg_types
                .as_ref()
                .and_then(|all| all.get(index))
                .and_then(Option::as_ref);
            let actual = infer_syntax_expr_in_context(arg, expected, locals, ctx, subst, errors);
            // Visit independent siblings, but never dispatch on diagnostic recovery.
            failed |= errors.len() > before && matches!(actual, Type::Dynamic);
            actual
        })
        .collect();
    (!failed).then_some(inputs)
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
    let instantiated = ctx.instantiate_function(&scheme, next_function_type_var(&[], subst));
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

/// Use the expected type to resolve record fields, literals and overloaded
/// function values. Ordinary Boolean expressions still infer Bool.
pub(super) fn infer_contextual_leaf(
    expr: &SyntaxExprOutput,
    expected: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Option<Type> {
    match expr.kind {
        SyntaxExprKind::Var | SyntaxExprKind::Atom if matches!(expected, Type::LiteralBool(_)) => {
            expr.text.as_deref()?.parse().ok().map(Type::LiteralBool)
        }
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
        _ => infer_contextual_function_value(expr, expected, locals, ctx, subst, errors),
    }
}

#[path = "calls/const_arguments.rs"]
mod const_arguments;
use const_arguments::{const_method_argument_type, const_method_parameter, string_literal_type};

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
        if let Some(receiver_type) = inferred_receiver {
            if let Some(ty) = infer_syntax_primitive_receiver_method_call(
                expr,
                arg_types,
                receiver_type,
                ctx,
                subst,
                errors,
            ) {
                return ty;
            }
            if let Some(ty) = infer_syntax_receiver_method_call(
                expr,
                arg_types,
                receiver_type,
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
                receiver_type,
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
            // Lowercase imported module names also parse as field accesses.
            // A local binding shadows that module alias.
            if matches!(receiver_type, Type::Dynamic)
                && construction::module_receiver(callee, locals, ctx).is_none()
            {
                let method = callee.text.as_deref().unwrap_or_default();
                errors.push(spanned_expression_error(
                    expr.span.into(),
                    format!("cannot select receiver method `{method}`: found Dynamic, narrow the receiver first"),
                ));
                return Type::Dynamic;
            }
            let before = errors.len();
            let ty = infer_syntax_field_access(
                callee,
                locals,
                ctx,
                subst,
                errors,
                Some((expr.span.into(), receiver_type)),
            );
            let callee_type = apply_subst(&ty, subst);
            let Some((params, ret)) = function_value::signature(expr, &callee_type, before, errors)
            else {
                return Type::Dynamic;
            };
            let result =
                function_value::check_call(expr, params, ret, arg_types, ctx, subst, errors);
            super::super::checked_receiver_calls::record_callable_field(expr);
            return result;
        }
    }

    let Some(function_name) = syntax_callee_name(expr) else {
        return Type::Dynamic;
    };

    if expr.remote.is_none() {
        if let Some(return_type) = infer_primitive_constructor(function_name, arg_types, errors) {
            if let Err(message) = check_type_argument_arity(function_name, 0, &expr.type_args) {
                errors.push(message);
                return Type::Dynamic;
            }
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
            if arg_types.len() == 1 {
                if let Some(value) =
                    infer_opaque_constructor(function_name, arg_types, expr, ctx, subst, errors)
                {
                    return value;
                }
            }
            if uses_struct_fields(function_name, arg_types.len(), &expr.arg_names, ctx) {
                if let Some(constructed) = infer_default_struct_constructor_call(
                    function_name,
                    &expr.type_args,
                    arg_types,
                    &expr.arg_names,
                    ctx,
                    subst,
                    errors,
                ) {
                    return constructed;
                }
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
            &expr.type_args,
            arg_types,
            &expr.arg_names,
            ctx,
            subst,
            errors,
        ) {
            return constructed;
        }

        if let Some(constructed) =
            infer_opaque_constructor(function_name, arg_types, expr, ctx, subst, errors)
        {
            return constructed;
        }

        if let Some(Type::Function { params, ret } | Type::Callable { params, ret, .. }) =
            locals.get(function_name).map(|ty| apply_subst(ty, subst))
        {
            return function_value::check_call(expr, &params, &ret, arg_types, ctx, subst, errors);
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
        // A layout's type appears only in its explicit argument. Resolve
        // selected imports and qualified names before ordinary inference.
        if (module, operation) == ("std.core.Memory", "layout_of") {
            return remote::infer_memory_layout_of(arg_types, &expr.type_args, ctx, errors);
        }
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
            SyntaxCallArguments::new(expr, arg_types, locals),
            ctx,
            subst,
            errors,
        );
    }

    infer_syntax_local_call(
        function_name,
        SyntaxCallArguments::new(expr, arg_types, locals),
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
        let [import] = ctx.function_imports.for_call(function, expr.arity)? else {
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

/// Infers primitive conversion constructors.
fn infer_primitive_constructor(
    function_name: &str,
    arg_types: &[Type],
    errors: &mut Vec<String>,
) -> Option<Type> {
    if arg_types.len() != 1 {
        return None;
    }
    let inner = match function_name {
        "String" => return Some(Type::Binary),
        "Bool" => Type::Bool,
        "Int" => Type::Int,
        "Float" => Type::Float,
        _ => return None,
    };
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
) -> Result<Type, CallFailure<usize>> {
    let combined_scheme = receiver_call_scheme(candidate, ctx);
    let mut combined_args = Vec::with_capacity(arg_types.len() + 1);
    combined_args.push(qualify_imported_named_heads(receiver_type, ctx));
    combined_args.extend(
        arg_types
            .iter()
            .map(|arg| qualify_imported_named_heads(arg, ctx)),
    );
    function_inference::infer_receiver_call(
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
    let mut scheme = candidate.scheme.clone();
    scheme.params.insert(0, candidate.receiver_type.clone());
    if !scheme.skip_inference.is_empty() {
        scheme.skip_inference.insert(0, false);
    }
    scheme.qualify_method_types(ctx);
    scheme
}

impl FunctionScheme {
    /// Resolve nominal identities in both the call signature and its bounds.
    pub(super) fn qualify_method_types(&mut self, ctx: &ExprInferContext<'_>) {
        for ty in self
            .params
            .iter_mut()
            .chain(std::iter::once(&mut self.ret))
            .chain(
                self.bounds
                    .iter_mut()
                    .flat_map(|bound| &mut bound.trait_args),
            )
        {
            *ty = qualify_imported_named_heads(ty, ctx);
        }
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

/// Recover a parameter annotation only when this occurrence resolves to a
/// simple clause head. Destructuring and shadowed locals have other types.
fn declared_argument_type<'a>(
    expr: &SyntaxExprOutput,
    ctx: &ExprInferContext<'a>,
) -> Option<&'a str> {
    if expr.kind != SyntaxExprKind::Var {
        return None;
    }
    let (bindings, module) = ctx.argument_sources?;
    let name = expr.text.as_deref()?;
    let reference = bindings.references.iter().find(|reference| {
        reference.span_start == expr.span.start
            && reference.span_end == expr.span.end
            && reference.name == name
    })?;
    let binding = bindings
        .bindings
        .iter()
        .find(|item| item.id == reference.binding)?;
    for declaration in &module.declarations {
        let (receiver, params, clauses) = match &declaration.payload {
            SyntaxDeclarationPayload::Function {
                params, clauses, ..
            } => (None, params, clauses),
            SyntaxDeclarationPayload::Method {
                receiver,
                params,
                clauses,
                ..
            } => (Some(receiver.as_ref()), params, clauses),
            _ => continue,
        };
        for clause in clauses {
            if clause.span.start != binding.span_start || clause.span.end != binding.span_end {
                continue;
            }
            for (pattern, param) in clause
                .patterns
                .iter()
                .zip(receiver.into_iter().chain(params))
            {
                if pattern.kind == SyntaxPatternKind::Var && pattern.text.as_deref() == Some(name) {
                    return Some(&param.annotation.text);
                }
            }
        }
    }
    None
}

/// Preserve field details while reporting the declared record or generic
/// application instead of a mismatch between its expanded components.
fn declared_mismatch(expected: &str, actual: &str, detail: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    if detail.starts_with("missing required map field")
        || detail.starts_with("unexpected map field")
    {
        return Some(format!("expected {expected} found {actual} ({detail})"));
    }
    if detail.starts_with("expected ")
        && detail.contains(" found ")
        && expected.contains('[')
        && actual.contains('[')
    {
        return Some(format!("expected {expected} found {actual}"));
    }
    None
}
