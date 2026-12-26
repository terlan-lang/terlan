mod binary_layout;
mod call_arities;
pub(super) use call_arities::CallArities;
mod calls;
pub(super) use calls::materialize_template_call;
mod casts;
mod construction;
pub(super) use construction::{checked_struct_field, struct_arity};
mod control_flow;
mod function_inference;
mod guard_purity;
mod guards;
mod indexing;
mod operators;
mod overloads;
mod sql;
mod values;

use binary_layout::infer_syntax_binary_layout;
pub(crate) use calls::qualified_constrained_methods;
pub(super) use calls::syntax_callee_name;
use calls::{
    infer_syntax_call_expr, infer_syntax_function_value_call, infer_syntax_macro_call,
    qualify_imported_named_heads, trait_method_candidate_matches_call,
};
use casts::infer_syntax_cast_expr;
use construction::{
    infer_contextual_function_value, infer_syntax_constructor_chain, infer_syntax_field_access,
    infer_syntax_record_construct, infer_syntax_template_instantiation, public_record_field,
};
use control_flow::{
    infer_syntax_case_expr, infer_syntax_fun_expr, infer_syntax_if_expr, infer_syntax_let_expr,
    infer_syntax_list_comprehension, infer_syntax_try_expr,
};
pub(super) use function_inference::bind_explicit_call_type_args;
use function_inference::*;
pub(crate) use function_inference::{
    check_function_bounds, collect_trait_bound_impl_type_args, infer_function_with_bounds,
    TraitLookupCache,
};
pub(super) use guard_purity::{
    check_clause_guard_purity, check_pure_expression_effects_with_call_facts,
    collect_call_resolutions, expression_has_effects_with_call_facts, EffectfulCallFacts,
    LocalCall,
};
use guards::guard_scope;
pub(super) use guards::refine_by_syntax_guard;
use indexing::{infer_syntax_index, infer_syntax_index_assign};
use operators::{infer_syntax_binary_op, infer_syntax_unary_op};
pub(crate) use overloads::infer_function_scheme_overload;
use overloads::{
    infer_function_scheme_overload_with_selection, infer_interface_function_overload_with_selection,
};
use sql::{
    infer_sql_form_result_type, validate_sql_form_parameter_types, validate_sql_form_row_type,
};
use values::infer_syntax_var;
pub(crate) use values::is_constructor_name;
pub(super) use values::{exported_singleton_atom, infer_singleton_alias_value};

use super::*;

pub(super) fn check_type_alias_implication_bounds(
    ty: &Type,
    ctx: &ExprInferContext<'_>,
) -> Vec<String> {
    function_inference::check_type_alias_implication_bounds(ty, ctx)
}

/// Only a declaration explicitly accepting Dynamic can own a dynamic call.
fn accepts_dispatch_type(actual: &Type, declared: &Type) -> bool {
    !matches!(actual, Type::Dynamic) || matches!(declared, Type::Dynamic)
}

/// Shared expression-inference context for one module.
///
/// Inputs:
/// - Resolver metadata, imported interfaces, aliases, constructors, templates,
///   receiver methods, trait signatures, and active function bounds.
///
/// Output:
/// - Borrowed lookup context consumed by expression inference helpers.
///
/// Transformation:
/// - Groups all immutable typechecking lookup tables plus a scoped trait cache
///   so expression inference functions do not need long parameter lists.
#[derive(Clone, Copy)]
pub(super) struct ExprInferContext<'a> {
    pub(super) fresh_type_var_floor: TypeVarId,
    pub(super) next_inference_var: &'a std::cell::Cell<TypeVarId>,
    pub(super) current_module: &'a str,
    pub(super) local_valued_unions: &'a HashMap<String, Vec<String>>,
    pub(super) sql_verifier: Option<&'a dyn super::sql_forms::SqlVerifier>,
    pub(super) database_schema: Option<&'a crate::database_schema::DatabaseSchemaSnapshot>,
    pub(super) call_arities: &'a CallArities<'a>,
    pub(super) local_fns: &'a HashMap<(String, usize), FunctionSymbol>,
    pub(super) signatures: &'a HashMap<(String, usize), Vec<FunctionScheme>>,
    pub(super) contracts: &'a dyn super::imported_contracts::ImportedContracts,
    pub(super) interface_map: &'a HashMap<String, ModuleInterface>,
    pub(super) module_aliases: &'a HashMap<String, String>,
    pub(super) file_imports: &'a HashMap<String, String>,
    pub(super) markdown_imports: &'a HashMap<String, String>,
    pub(super) function_imports: &'a FunctionImports,
    pub(super) imported_type_names: &'a HashMap<String, QualifiedTypeName>,
    pub(super) imported_traits: &'a HashMap<String, crate::terlan_hir::ImportedItem>,
    pub(super) constructor_aliases: &'a HashMap<String, QualifiedTypeName>,
    pub(super) opaque_representations: &'a HashMap<String, ConstructorScheme>,
    pub(super) constructors: &'a HashMap<String, Vec<ConstructorScheme>>,
    pub(super) templates: &'a HashMap<String, TemplateScheme>,
    pub(super) aliases: &'a HashMap<String, TypeAlias>,
    pub(super) struct_fields: &'a HashMap<String, HashMap<String, Type>>,
    pub(super) struct_schemes: &'a HashMap<String, StructScheme>,
    pub(super) struct_field_visibility: &'a HashMap<String, HashMap<String, StructFieldVisibility>>,
    pub(super) receiver_methods: &'a HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
    pub(super) trait_method_calls: &'a HashMap<(String, String), Vec<ResolvedTraitMethod>>,
    pub(super) trait_bound_impl_type_args: &'a HashMap<String, Vec<Vec<Type>>>,
    pub(super) negative_trait_impl_type_args: &'a HashMap<String, Vec<Vec<Type>>>,
    pub(super) trait_signatures: &'a HashMap<String, ParsedTraitSignature>,
    pub(super) alias_names: &'a HashSet<String>,
    pub(super) current_bounds: &'a [FunctionBound],
    pub(super) current_type_parameters: &'a HashMap<TypeVarId, &'a str>,
    pub(super) command_body: Option<&'a SyntaxExprOutput>,
    pub(super) rigid_type_parameters: &'a HashMap<TypeVarId, &'a str>,
    pub(super) argument_sources: Option<(&'a CoreBindingIdentityEvidence, &'a SyntaxModuleOutput)>,
    pub(super) current_constructor_target: Option<&'a str>,
    pub(super) trait_lookup_cache: &'a RefCell<TraitLookupCache>,
    pub(super) effectful_calls: EffectfulCallFacts<'a>,
}

impl ExprInferContext<'_> {
    /// Each body owns its complete set of binders. A module inventory or
    /// the current locals alone cannot account for result-only variables.
    pub(super) fn with_type_var_floor(&self, first_free: TypeVarId) -> Self {
        Self {
            fresh_type_var_floor: self.fresh_type_var_floor.max(first_free),
            ..*self
        }
    }

    /// Keep a new instance disjoint from both the enclosing declaration
    /// and any earlier inference variables still in scope.
    pub(super) fn fresh_start(&self, first: TypeVarId) -> TypeVarId {
        first
            .max(self.fresh_type_var_floor)
            .max(self.next_inference_var.get())
    }

    /// Reserves variables even when a generic return has no bound substitution.
    pub(super) fn reserve_fresh_types<'b>(&self, types: impl IntoIterator<Item = &'b Type>) {
        let next = types
            .into_iter()
            .filter_map(max_type_var)
            .max()
            .map_or(0, |id| id + 1);
        self.next_inference_var
            .set(self.next_inference_var.get().max(next));
    }

    /// Slots absent from the exposed type still participate in explicit
    /// substitutions. Never reuse their IDs in a subsequent call.
    pub(super) fn reserve_declared_slots(&self, first: TypeVarId, count: usize) {
        self.next_inference_var
            .set(self.next_inference_var.get().max(first + count));
    }

    /// Instantiates a callee outside both live enclosing and prior callee IDs.
    pub(super) fn instantiate_function(
        &self,
        scheme: &FunctionScheme,
        first: TypeVarId,
    ) -> FunctionScheme {
        let first = self.fresh_start(first);
        let instantiated = instantiate_function_scheme_from(scheme, first);
        self.reserve_declared_slots(first, scheme.generic_params.len());
        self.reserve_fresh_types(
            instantiated
                .params
                .iter()
                .chain(std::iter::once(&instantiated.ret))
                .chain(
                    instantiated
                        .bounds
                        .iter()
                        .flat_map(|bound| bound.trait_args.iter()),
                ),
        );
        instantiated
    }
}

/// Creates an expression-inference context for one callable body.
///
/// Inputs:
/// - `ctx`: module-wide expression inference context.
/// - `current_bounds`: instantiated generic trait bounds declared by the
///   callable currently being checked.
///
/// Output:
/// - A shallow context view that shares all module-wide lookup tables while
///   exposing the active callable bounds to trait dispatch and bound checking.
///
/// Transformation:
/// - Copies immutable references from `ctx`, replaces only `current_bounds`,
///   and reuses the same trait-lookup cache so repeated lookups stay
///   deterministic within a typecheck pass.
pub(super) fn expr_ctx_with_current_bounds<'a, 'b>(
    ctx: &'a ExprInferContext<'a>,
    current_bounds: &'b [FunctionBound],
) -> ExprInferContext<'b>
where
    'a: 'b,
{
    ExprInferContext {
        current_bounds,
        ..*ctx
    }
}

/// Creates an expression-inference context for one constructor body.
///
/// Inputs:
/// - `ctx`: module-wide expression inference context.
/// - `constructor_target`: struct/type name whose constructor body is active.
///
/// Output:
/// - A shallow context view that marks the active constructor target.
///
/// Transformation:
/// - Preserves all lookup tables and callable bounds while setting the
///   constructor target used by default struct-initializer call validation.
pub(super) fn expr_ctx_with_current_constructor<'a, 'b>(
    ctx: &'a ExprInferContext<'a>,
    constructor_target: &'b str,
) -> ExprInferContext<'b>
where
    'a: 'b,
{
    ExprInferContext {
        current_constructor_target: Some(constructor_target),
        ..*ctx
    }
}

const SPANNED_EXPR_ERROR_PREFIX: &str = "\u{1f}terlan-span:";

/// Encodes an expression diagnostic with a precise source span override.
///
/// Inputs:
/// - `span`: source byte range that should be highlighted.
/// - `message`: diagnostic message.
///
/// Output:
/// - Internal expression-error string carrying span metadata.
///
/// Transformation:
/// - Prefixes the message with a private marker consumed only when expression
///   errors are converted back into public diagnostics.
fn spanned_expression_error(span: Span, message: impl Into<String>) -> String {
    // An enclosing expression must preserve a more precise inner diagnostic.
    let message = message.into();
    if message.starts_with(SPANNED_EXPR_ERROR_PREFIX) {
        return message;
    }
    format!(
        "{}{}:{}:{}",
        SPANNED_EXPR_ERROR_PREFIX, span.start, span.end, message
    )
}

/// Converts an internal expression error into a public diagnostic.
///
/// Inputs:
/// - `error`: expression-inference error string, optionally span-prefixed.
/// - `fallback_span`: source range used for ordinary expression diagnostics.
///
/// Output:
/// - Public diagnostic with severity `Error`.
///
/// Transformation:
/// - Decodes precise span overrides for selected expression errors and keeps
///   existing fallback-span behavior for all other expression diagnostics.
pub(super) fn expression_error_to_diagnostic(error: String, fallback_span: Span) -> Diagnostic {
    if let Some(rest) = error.strip_prefix(SPANNED_EXPR_ERROR_PREFIX) {
        if let Some((start_text, rest)) = rest.split_once(':') {
            if let Some((end_text, message)) = rest.split_once(':') {
                if let (Ok(start), Ok(end)) =
                    (start_text.parse::<usize>(), end_text.parse::<usize>())
                {
                    return Diagnostic {
                        span: Span::new(start, end),
                        message: message.to_string(),
                        severity: DiagSeverity::Error,
                    };
                }
            }
        }
    }

    Diagnostic {
        span: fallback_span,
        message: error,
        severity: DiagSeverity::Error,
    }
}

/// Infers the type of a syntax-output expression.
///
/// Inputs:
/// - `expr`: expression node to infer.
/// - `locals`, `ctx`, `subst`, and `errors`: local bindings, module inference
///   context, mutable type substitutions, and diagnostic text sink.
///
/// Output:
/// - Best-effort inferred type for the expression.
///
/// Transformation:
/// - Dispatches by expression kind, recursively infers children, records
///   recoverable type errors, and returns `Dynamic` for unsupported shapes.
pub(super) fn infer_syntax_expr(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    infer_syntax_expr_in_context(expr, None, locals, ctx, subst, errors)
}

/// The expected type supplies evidence to value-producing children only.
/// Infer the actual result even when a contract is available so the caller
/// can still reject incompatible annotations, arguments and branch results.
pub(super) fn infer_syntax_expr_in_context(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    // Every expression kind can reject its own operation. Attach the
    // innermost real source range before returning to its parent, including
    // early returns from contextual inference. Synthetic nodes inherit it.
    let before = errors.len();
    let result = infer_expression(expr, expected, locals, ctx, subst, errors);
    if expr.span.start < expr.span.end {
        for message in &mut errors[before..] {
            if !message.starts_with(SPANNED_EXPR_ERROR_PREFIX) {
                *message = spanned_expression_error(expr.span.into(), std::mem::take(message));
            }
        }
    }
    result
}

fn infer_expression(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let _call_observation = super::call_observations::expression(expr);
    // Unrelated live bindings still own their variable IDs. Callee generics
    // must not capture those IDs merely because they are absent from its args.
    let local_floor = locals
        .values()
        .filter_map(max_type_var)
        .max()
        .map_or(0, |id| id + 1);
    let scoped_ctx = ctx.with_type_var_floor(local_floor);
    let ctx = &scoped_ctx;
    if let Some(expected) = expected {
        if let Some(ty) = calls::infer_contextual_leaf(expr, expected, locals, ctx, subst, errors) {
            return ty;
        }
    }
    if let Some(union) = crate::value_lifecycle::folded_union_owner(expr) {
        let (module, name) = split_module_name(union);
        return Type::Named {
            module,
            name,
            args: Vec::new(),
        };
    }
    match expr.kind {
        SyntaxExprKind::Int => {
            Type::LiteralInt(expr.text.as_deref().unwrap_or("0").parse().unwrap_or(0))
        }
        SyntaxExprKind::Float => Type::Float,
        SyntaxExprKind::Binary => Type::Binary,
        SyntaxExprKind::Atom => {
            let name = expr.text.as_deref().unwrap_or_default();
            if is_reserved_lowercase_unit_spelling(name) && !is_explicit_atom_literal_expr(expr) {
                errors
                    .push("`unit` is not a built-in unit value; use uppercase `Unit`".to_string());
            }
            if is_literal_atom(name) {
                if name == "true" || name == "false" {
                    Type::Bool
                } else {
                    Type::LiteralAtom(name.to_string())
                }
            } else {
                Type::Atom
            }
        }
        SyntaxExprKind::Var => {
            let name = expr.text.as_deref().unwrap_or_default();
            if let Some(field) = name.strip_prefix("$unavailable_field_") {
                errors.push(format!("struct default can only read an earlier field with its declared visibility, found `self.{field}`"));
                return Type::Dynamic;
            }
            if name == "true" || name == "false" {
                return Type::Bool;
            }
            let inferred = infer_syntax_var(name, locals, ctx, errors);
            // The import map includes type names and unresolved selections.
            // Only a resolved value supplies evidence for expression typing.
            if inferred.is_none()
                && !is_reserved_lowercase_unit_spelling(name)
                && !is_reserved_uppercase_bool_literal_spelling(name)
            {
                errors.push(format!(
                    "unknown value `{name}`; import or declare it before use"
                ));
            }
            let inferred = inferred.unwrap_or(Type::Dynamic);
            if is_reserved_uppercase_bool_literal_spelling(name) && inferred == Type::Dynamic {
                errors.push(format!(
                    "`{name}` is not a built-in boolean literal; use lowercase `{}` or declare `{name}` explicitly",
                    name.to_ascii_lowercase()
                ));
            }
            if is_reserved_lowercase_unit_spelling(name) && inferred == Type::Dynamic {
                errors
                    .push("`unit` is not a built-in unit value; use uppercase `Unit`".to_string());
            }
            inferred
        }
        SyntaxExprKind::Tuple
        | SyntaxExprKind::List
        | SyntaxExprKind::ListCons
        | SyntaxExprKind::Array => infer_sequence(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::Index => infer_syntax_index(expr, locals, ctx, subst, errors),
        SyntaxExprKind::IndexAssign => infer_syntax_index_assign(expr, locals, ctx, subst, errors),
        SyntaxExprKind::Map => infer_syntax_map_expr(expr, &[], locals, ctx, subst, errors),
        SyntaxExprKind::BinaryLayout => infer_syntax_binary_layout(expr, locals, subst, errors),
        SyntaxExprKind::Case => infer_syntax_case_expr(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::Try => infer_syntax_try_expr(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::If => infer_syntax_if_expr(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::ListComprehension => {
            infer_syntax_list_comprehension(expr, locals, ctx, subst, errors)
        }
        SyntaxExprKind::Let => infer_syntax_let_expr(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::Cast => infer_syntax_cast_expr(expr, locals, ctx, subst, errors),
        SyntaxExprKind::Call => {
            let before = errors.len();
            let result = infer_syntax_call_expr(expr, locals, ctx, subst, errors);
            if errors.len() == before {
                super::checked_receiver_calls::record_result(expr, &result, ctx, subst);
            }
            result
        }
        SyntaxExprKind::FunctionCall => {
            infer_syntax_function_value_call(expr, locals, ctx, subst, errors)
        }
        SyntaxExprKind::Fun => infer_syntax_fun_expr(expr, expected, locals, ctx, subst, errors),
        SyntaxExprKind::RemoteFunRef => Type::Function {
            params: vec![Type::Dynamic; expr.arity],
            ret: Box::new(Type::Dynamic),
        },
        SyntaxExprKind::Macro => {
            let arg_types = expr
                .children
                .iter()
                .map(|arg| infer_syntax_expr(arg, locals, ctx, subst, errors))
                .collect::<Vec<_>>();

            if let Some(macro_name) = expr.text.as_deref() {
                if let Some(return_type) =
                    infer_syntax_macro_call(macro_name, &arg_types, ctx, subst, errors)
                {
                    return return_type;
                }
            }
            Type::Dynamic
        }
        SyntaxExprKind::RawMacro => {
            let parameter_types = expr
                .children
                .iter()
                .map(|child| infer_syntax_expr(child, locals, ctx, subst, errors))
                .collect::<Vec<_>>();
            if !validate_sql_form_parameter_types(expr, &parameter_types, ctx, subst, errors) {
                return Type::Dynamic;
            }
            validate_sql_form_row_type(expr, ctx, errors);
            let sql_result_type = infer_sql_form_result_type(expr, ctx, errors);
            if crate::terlan_typeck::raw_macros::raw_macro_requires_resolution_diagnostic(expr) {
                errors.push(
                    crate::terlan_typeck::raw_macros::raw_macro_resolution_message_for_expr(expr),
                );
            }
            sql_result_type.unwrap_or(Type::Dynamic)
        }
        SyntaxExprKind::HtmlBlock => infer_syntax_html_block(expr, locals, ctx, subst, errors),
        SyntaxExprKind::RecordConstruct => {
            infer_syntax_record_construct(expr, locals, ctx, subst, errors)
        }
        SyntaxExprKind::FieldAccess => {
            infer_syntax_field_access(expr, locals, ctx, subst, errors, None)
        }
        SyntaxExprKind::TemplateInstantiate => {
            infer_syntax_template_instantiation(expr, locals, ctx, subst, errors)
        }
        SyntaxExprKind::ConstructorChain => {
            infer_syntax_constructor_chain(expr, locals, ctx, subst, errors)
        }
        SyntaxExprKind::UnaryOp => infer_syntax_unary_op(expr, locals, ctx, subst, errors),
        SyntaxExprKind::BinaryOp => infer_syntax_binary_op(expr, locals, ctx, subst, errors),
        SyntaxExprKind::Quote => {
            let value_type = expr
                .children
                .first()
                .map(|inner| infer_syntax_expr(inner, locals, ctx, subst, errors))
                .unwrap_or(Type::Dynamic);
            Type::Named {
                module: None,
                name: "Ast".to_string(),
                args: vec![value_type],
            }
        }
        SyntaxExprKind::Unquote => expr
            .children
            .first()
            .map(|inner| infer_syntax_expr(inner, locals, ctx, subst, errors))
            .unwrap_or(Type::Dynamic),
        SyntaxExprKind::Sequence => {
            let Some((last, effects)) = expr.children.split_last() else {
                errors.push("sequence requires a result expression".to_string());
                return Type::Dynamic;
            };
            for effect in effects {
                infer_syntax_expr(effect, locals, ctx, subst, errors);
            }
            infer_syntax_expr_in_context(last, expected, locals, ctx, subst, errors)
        }
    }
}

fn infer_syntax_map_expr(
    expr: &SyntaxExprOutput,
    expected: &[MapFieldType],
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    Type::Map(
        expr.fields
            .iter()
            .map(|field| {
                let contract = expected
                    .iter()
                    .find(|candidate| candidate.key == field.key)
                    .map(|field| &field.value);
                let value = infer_syntax_expr_in_context(
                    &field.value,
                    contract,
                    locals,
                    ctx,
                    subst,
                    errors,
                );
                MapFieldType {
                    key: field.key.clone(),
                    value,
                    required: field.required,
                    readonly: false,
                }
            })
            .collect(),
    )
}

/// Project the declared shape into nested expressions. Infer each actual
/// element independently so a contextual type cannot hide a mismatch.
fn infer_sequence(
    expr: &SyntaxExprOutput,
    expected: Option<&Type>,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let context = expected.map(|ty| expand_type_aliases(&apply_subst(ty, subst), ctx.aliases));
    let element = match expr.kind {
        SyntaxExprKind::List | SyntaxExprKind::ListCons => {
            context.as_ref().and_then(portable_list_element)
        }
        SyntaxExprKind::Array => match &context {
            Some(Type::Array { elem, .. }) => Some(elem.as_ref()),
            _ => None,
        },
        _ => None,
    };
    match expr.kind {
        SyntaxExprKind::Tuple => {
            let items = match &context {
                Some(Type::Tuple(items)) if items.len() == expr.children.len() => items.as_slice(),
                _ => &[],
            };
            Type::Tuple(
                expr.children
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        infer_syntax_expr_in_context(
                            item,
                            items.get(index),
                            locals,
                            ctx,
                            subst,
                            errors,
                        )
                    })
                    .collect(),
            )
        }
        SyntaxExprKind::List => {
            let inferred = expr
                .children
                .iter()
                .map(|value| {
                    widen_list_literal_element_type(infer_syntax_expr_in_context(
                        value, element, locals, ctx, subst, errors,
                    ))
                })
                .collect::<Vec<_>>();
            Type::List(Box::new(normalize_union(inferred)))
        }
        SyntaxExprKind::ListCons => {
            let [head, tail] = expr.children.as_slice() else {
                errors.push("list cons requires a head and a tail".into());
                return Type::Dynamic;
            };
            let head_type = infer_syntax_expr_in_context(head, element, locals, ctx, subst, errors);
            let tail_type =
                infer_syntax_expr_in_context(tail, context.as_ref(), locals, ctx, subst, errors);
            // An empty tail has no element to constrain the head. This
            // also applies to an empty list reached through a binding.
            let resolved_tail = expand_type_aliases(&apply_subst(&tail_type, subst), ctx.aliases);
            if matches!(portable_list_element(&resolved_tail), Some(Type::Never)) {
                return Type::List(Box::new(widen_list_literal_element_type(apply_subst(
                    &head_type, subst,
                ))));
            }
            // Check the head against the existing element type. A singleton
            // head cannot narrow every element already present in the tail.
            let mut trial = subst.clone();
            let supplied = Type::List(Box::new(head_type.clone()));
            let item = portable_list_element(&resolved_tail);
            let result = if item.is_some() {
                function_inference::check_argument(&resolved_tail, &supplied, ctx, &mut trial)
            } else {
                // An unconstrained tail must itself be a list.
                unify(&supplied, &resolved_tail, &mut trial)
            };
            match result {
                Ok(()) => *subst = trial,
                Err(message) => errors.push(format!("list cons tail {message}")),
            }
            Type::List(Box::new(apply_subst(item.unwrap_or(&head_type), subst)))
        }
        SyntaxExprKind::Array => {
            let elem_type = normalize_union(
                expr.children
                    .iter()
                    .map(|elem| {
                        let ty =
                            infer_syntax_expr_in_context(elem, element, locals, ctx, subst, errors);
                        match widen_list_literal_element_type(ty) {
                            // Unit has its own layout even when an imported
                            // result spells it as the standard singleton atom.
                            ty if is_unit_literal_type(&ty) => ty,
                            Type::LiteralAtom(_) => Type::Atom,
                            other => other,
                        }
                    })
                    .collect(),
            );
            Type::Array {
                size: types::ArraySize::Known(expr.children.len()),
                elem: Box::new(elem_type),
            }
        }
        _ => unreachable!("only sequence literals have element context"),
    }
}
