use std::collections::{HashMap, HashSet};

use crate::terlan_purity::{local_syntax_call_identity, syntax_expression_defers_body};

mod receivers;
mod scopes;
use receivers::ReceiverTrial;

use super::calls::{imported_call_is_pure, local_direct_receiver_resolution, receiver_resolution};
use super::{
    apply_subst, check_syntax_pattern, expand_type_aliases, infer_syntax_expr,
    primitive_receiver_method_scheme, refine_by_syntax_guard, ExprInferContext, SyntaxExprKind,
    SyntaxExprOutput, TemplateScheme, Type, TypeVarId,
};

/// Facts tied to a syntax node, so a local value cannot inherit the effects
/// of a module or function that happens to have the same spelling.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallResolution {
    Pure,
    Receiver,
    Local { declared: usize, proven: bool },
    BoundCallback,
    UnprovenCallback,
    EffectfulConversion,
    EffectfulLocal,
}

/// A method name and arity do not identify its owner. The declaration
/// index is stable across local dispatch, inherited adapters and overloads.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compiler::typeck) enum LocalCall {
    Function((String, usize)),
    Method(usize),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct EffectfulCallFacts<'a> {
    pub(in crate::compiler::typeck) local: Option<&'a HashSet<LocalCall>>,
    pub(in crate::compiler::typeck) dependencies:
        Option<&'a std::cell::RefCell<HashSet<LocalCall>>>,
    pub(crate) conditional_local: Option<&'a HashSet<(String, usize)>>,
    pub(crate) function_values: Option<&'a HashSet<String>>,
    /// Function-valued parameters whose effects are inherited by the current
    /// callable rather than performed independently by it.
    pub(crate) conditional_function_values: Option<&'a HashSet<String>>,
    pub(crate) imported: Option<&'a HashSet<(String, usize)>>,
    pub(crate) qualified: Option<&'a HashSet<(String, String, usize)>>,
    pub(crate) local_methods: Option<&'a HashSet<(String, usize)>>,
    pub(crate) local_receiver_callbacks: Option<&'a HashSet<(String, usize)>>,
    pub(crate) imported_receiver: Option<&'a HashSet<(String, usize)>>,
    pub(crate) trait_qualified: Option<&'a HashSet<(String, String, usize)>>,
    pub(crate) trait_receiver: Option<&'a HashSet<(String, usize)>>,
    pub(crate) module_aliases: Option<&'a HashSet<String>>,
    pub(in crate::compiler::typeck) receiver_trial: Option<&'a ReceiverTrial<'a>>,
    pub(crate) call_resolutions: Option<&'a HashMap<usize, CallResolution>>,
}

impl EffectfulCallFacts<'_> {
    /// Record negative lookups too. A callee classified later may invalidate
    /// a proof for a direct call, a forwarded callback or a nested lambda.
    pub(super) fn local_has_effects(&self, identity: LocalCall) -> bool {
        if self.local.is_some_and(|calls| calls.contains(&identity)) {
            return true;
        }
        if let Some(reads) = self.dependencies {
            reads.borrow_mut().insert(identity);
        }
        false
    }
}

/// Appends a stable diagnostic when a guard contains an effect-only expression.
///
/// Inputs:
/// - `guard`: syntax-output expression used as a clause guard.
/// - `label`: user-facing guard context, for example `case guard`.
/// - `templates`: local template declarations whose generated calls render.
/// - `facts`: resolved local, imported, receiver, and trait effect identities.
/// - `errors`: mutable typecheck error sink.
///
/// Output:
/// - No direct return value; `errors` receives the first impure expression
///   diagnostic when one is found.
///
/// Transformation:
/// - Applies the same structural and resolved-call classifier used by `@pure`
///   bodies so guards cannot bypass imported or transitively local effects.
pub(crate) fn check_clause_guard_purity(
    guard: &SyntaxExprOutput,
    label: &str,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) {
    let mut call_resolutions = HashMap::new();
    collect_call_resolutions(guard, locals, ctx, subst, &mut call_resolutions);
    let facts = EffectfulCallFacts {
        call_resolutions: Some(&call_resolutions),
        ..ctx.effectful_calls
    };
    check_pure_expression_effects_with_call_facts(guard, label, ctx.templates, &facts, errors);
}

/// Record lexical dispatch while the parameter, let and pattern bindings
/// are available. The effect walk later visits the same syntax nodes.
pub(in crate::compiler::typeck) fn collect_call_resolutions(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut HashMap<usize, CallResolution>,
) {
    let _restore = crate::terlan_typeck::checked_receiver_calls::suspend_capture();
    collect_pure_calls(expr, locals, ctx, subst, calls);
}

fn collect_pure_calls(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut HashMap<usize, CallResolution>,
) {
    if syntax_expression_defers_body(expr) || scopes::collect(expr, locals, ctx, subst, calls) {
        return;
    }
    if expr.kind == SyntaxExprKind::Cast
        && super::casts::effectful_conversion(expr, locals, ctx, subst)
    {
        calls.insert(call_site_id(expr), CallResolution::EffectfulConversion);
    }
    if receiver_method_call_parts(expr).is_some() {
        receivers::collect(expr, locals, ctx, subst, calls);
        return;
    }
    collect_proven_pure_module_call(expr, locals, ctx, subst, calls);
    expr.children
        .iter()
        .for_each(|child| collect_pure_calls(child, locals, ctx, subst, calls));
    expr.fields
        .iter()
        .for_each(|field| collect_pure_calls(&field.value, locals, ctx, subst, calls));
    expr.clauses.iter().for_each(|clause| {
        if let Some(guard) = clause.guard.as_deref() {
            collect_pure_calls(guard, locals, ctx, subst, calls);
        }
        collect_pure_calls(&clause.body, locals, ctx, subst, calls);
    });
    expr.catch_clauses.iter().for_each(|clause| {
        if let Some(guard) = clause.guard.as_deref() {
            collect_pure_calls(guard, locals, ctx, subst, calls);
        }
        collect_pure_calls(&clause.body, locals, ctx, subst, calls);
    });
    if let Some(after) = expr.try_after.as_ref() {
        collect_pure_calls(&after.trigger, locals, ctx, subst, calls);
        collect_pure_calls(&after.body, locals, ctx, subst, calls);
    }
}

/// Records selected and module-qualified calls whose concrete callback
/// arguments satisfy a conditional purity contract.
fn collect_proven_pure_module_call(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
    calls: &mut HashMap<usize, CallResolution>,
) {
    let proven = if let Some((module_alias, function)) = module_member_call_identity(expr) {
        if expr.remote.is_none()
            && super::construction::module_receiver(&expr.children[0], locals, ctx).is_none()
        {
            return;
        }
        let Some(module) = ctx.module_aliases.get(module_alias) else {
            return;
        };
        imported_call_is_pure(module, function, expr, locals, ctx, subst)
    } else if let Some((function, arity)) = local_syntax_call_identity(expr) {
        if let Some(ty) = locals.get(function) {
            if matches!(
                expand_type_aliases(ty, ctx.aliases),
                Type::Function { .. } | Type::Callable { .. }
            ) {
                let known = ctx
                    .effectful_calls
                    .conditional_function_values
                    .is_some_and(|values| values.contains(function));
                calls.insert(
                    call_site_id(expr),
                    if known {
                        CallResolution::BoundCallback
                    } else {
                        CallResolution::UnprovenCallback
                    },
                );
            }
            return;
        }
        let mut identity = (function.to_string(), arity);
        if !ctx.local_fns.contains_key(&identity)
            && ctx.function_imports.for_call(function, arity).is_none()
        {
            if let Some(symbol) = ctx
                .call_arities
                .defaulted(function, arity)
                .filter(|s| !s.receiver_method)
            {
                identity.1 = symbol.arity;
            }
        }
        if ctx
            .effectful_calls
            .conditional_local
            .is_some_and(|calls| calls.contains(&identity))
        {
            let proven = ctx.signatures.get(&identity).is_some_and(|schemes| {
                !schemes.is_empty()
                    && schemes.iter().all(|scheme| {
                        scheme_callbacks_are_pure(&identity, scheme, expr, locals, ctx, subst)
                    })
            });
            calls.insert(
                call_site_id(expr),
                CallResolution::Local {
                    declared: identity.1,
                    proven,
                },
            );
            return;
        }
        if arity != identity.1 {
            calls.insert(
                call_site_id(expr),
                CallResolution::Local {
                    declared: identity.1,
                    proven: false,
                },
            );
            return;
        }
        if arity > 0
            && ctx
                .local_fns
                .get(&identity)
                .is_none_or(|symbol| symbol.receiver_method)
            && ctx.function_imports.for_call(function, arity).is_none()
            && !ctx.signatures.contains_key(&identity)
            && ctx
                .effectful_calls
                .local_methods
                .is_some_and(|methods| methods.contains(&identity))
        {
            if let Some(resolution) =
                local_direct_receiver_resolution(function, expr, locals, ctx, subst)
            {
                calls.insert(call_site_id(expr), resolution);
            } else if ctx
                .effectful_calls
                .local_receiver_callbacks
                .is_some_and(|methods| methods.contains(&(function.to_owned(), arity - 1)))
            {
                calls.insert(call_site_id(expr), CallResolution::UnprovenCallback);
            }
            return;
        }
        let Some(targets) = ctx.function_imports.for_call(function, arity) else {
            return;
        };
        !targets.is_empty()
            && targets.iter().all(|target| {
                let module = ctx
                    .module_aliases
                    .get(&target.module)
                    .map(String::as_str)
                    .unwrap_or(target.module.as_str());
                imported_call_is_pure(module, &target.function, expr, locals, ctx, subst)
            })
    } else {
        return;
    };
    if proven {
        calls.insert(call_site_id(expr), CallResolution::Pure);
    }
}

fn scheme_callbacks_are_pure(
    identity: &(String, usize),
    scheme: &super::super::FunctionScheme,
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let Some(symbol) = ctx.local_fns.get(identity) else {
        return false;
    };
    let names = symbol
        .params
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>();
    let Some(slots) = super::argument_slots(expr.arity, &expr.arg_names, &names) else {
        return false;
    };
    scheme.params.iter().enumerate().all(|(index, parameter)| {
        let argument = slots
            .get(index)
            .copied()
            .flatten()
            .and_then(|i| expr.children.get(i + 1));
        callback_is_proven_pure(argument, parameter, locals, ctx, subst)
    })
}

/// Proves that invoking a callback expression cannot perform an effect.
pub(super) fn callback_is_proven_pure(
    callback: Option<&SyntaxExprOutput>,
    contract: &Type,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> bool {
    let contract = expand_type_aliases(contract, ctx.aliases);
    let (Type::Function { params, .. } | Type::Callable { params, .. }) = &contract else {
        return true;
    };
    let Some(callback) = callback else {
        return false;
    };
    let arity = params.len();
    let facts = &ctx.effectful_calls;
    let imported_is_pure = |module: &str, name: &str| {
        ctx.interface_map
            .get(module)
            .and_then(|interface| interface.function_overloads.get(&(name.to_owned(), arity)))
            .is_some_and(|signatures| {
                let mut public = signatures
                    .iter()
                    .filter(|signature| signature.public)
                    .peekable();
                public.peek().is_some() && public.all(|signature| signature.pure)
            })
    };
    match callback.kind {
        SyntaxExprKind::Fun => scopes::lambda_is_pure(callback, &contract, locals, ctx, subst),
        SyntaxExprKind::Var => {
            let Some(name) = callback.text.as_deref() else {
                return false;
            };
            if facts
                .conditional_function_values
                .is_some_and(|values| values.contains(name))
            {
                return true;
            }
            if locals.contains_key(name) {
                return false;
            }
            let identity = (name.to_string(), arity);
            if ctx.signatures.contains_key(&identity) {
                return !facts.local_has_effects(LocalCall::Function(identity));
            }
            ctx.function_imports
                .for_call(name, arity)
                .is_some_and(|targets| {
                    !targets.is_empty()
                        && targets.iter().all(|target| {
                            let module = ctx
                                .module_aliases
                                .get(&target.module)
                                .map(String::as_str)
                                .unwrap_or(target.module.as_str());
                            imported_is_pure(module, &target.function)
                        })
                })
        }
        SyntaxExprKind::FieldAccess => {
            let Some((_, module)) = super::construction::module_receiver(callback, locals, ctx)
            else {
                return false;
            };
            callback
                .text
                .as_deref()
                .is_some_and(|member| imported_is_pure(module, member))
        }
        _ => false,
    }
}

/// Extracts receiver and method name from a local receiver-call expression.
fn receiver_method_call_parts(expr: &SyntaxExprOutput) -> Option<(&SyntaxExprOutput, &str)> {
    if expr.kind != SyntaxExprKind::Call || expr.remote.is_some() {
        return None;
    }
    let callee = expr.children.first()?;
    if callee.kind != SyntaxExprKind::FieldAccess {
        return None;
    }
    Some((callee.children.first()?, callee.text.as_deref()?))
}

/// Returns the in-memory identity of one syntax expression during a purity pass.
///
/// Collection and validation traverse the same immutable syntax tree, so this
/// identity distinguishes nested calls even when a parser assigns them the same
/// coarse source span.
fn call_site_id(expr: &SyntaxExprOutput) -> usize {
    std::ptr::from_ref(expr).addr()
}

/// Appends a stable diagnostic when a pure context calls known effectful locals.
///
/// Inputs:
/// - `expr`: syntax-output expression used inside a pure context.
/// - `label`: user-facing context, for example `function foo annotated @pure`.
/// - `templates`: local template declarations whose generated calls render.
/// - `facts`: resolved local, imported, receiver, and trait effect identities.
/// - `errors`: mutable typecheck error sink.
///
/// Output:
/// - No direct return value; `errors` receives the first impure expression
///   diagnostic when one is found.
///
/// Transformation:
/// - Extends the structural purity walk with a first same-module call graph
///   check, so an `@pure` function cannot hide effects behind a local helper.
pub(crate) fn check_pure_expression_effects_with_call_facts(
    expr: &SyntaxExprOutput,
    label: &str,
    templates: &HashMap<String, TemplateScheme>,
    facts: &EffectfulCallFacts<'_>,
    errors: &mut Vec<String>,
) {
    if let Some(impure) = first_impure_expr(expr, templates, facts) {
        errors.push(format!(
            "{label} must be pure; found {}",
            impure_guard_expr_label(impure)
        ));
    }
}

/// Returns whether an expression contains a direct effect or a known effectful local call.
///
/// Inputs:
/// - `expr`: syntax-output expression subtree.
/// - `templates`: local template declarations whose generated calls render.
/// - `facts`: resolved local, imported, receiver, and trait effect identities.
///
/// Output:
/// - `true` when the expression contains an effect-only syntax form or calls a
///   known effectful local helper.
///
/// Transformation:
/// - Reuses the same classifier as `@pure` validation so the local purity
///   inference pre-pass can be iterated to a fixed point instead of stopping at
///   direct structural effects.
pub(crate) fn expression_has_effects_with_call_facts(
    expr: &SyntaxExprOutput,
    templates: &HashMap<String, TemplateScheme>,
    facts: &EffectfulCallFacts<'_>,
) -> bool {
    first_impure_expr(expr, templates, facts).is_some()
}

/// Returns the first expression classified as impure for a pure context.
///
/// Inputs:
/// - `expr`: syntax-output expression subtree.
/// - `templates`: local template declarations whose generated calls render.
/// - `facts`: resolved local, imported, receiver, and trait effect identities.
///
/// Output:
/// - `Some(impure)` for the first effectful expression or effectful local call;
///   otherwise `None`.
///
/// Transformation:
/// - Walks the expression tree and checks both direct syntax effects and the
///   first local call graph purity facts available to the typechecker.
fn first_impure_expr(
    expr: &SyntaxExprOutput,
    templates: &HashMap<String, TemplateScheme>,
    facts: &EffectfulCallFacts<'_>,
) -> Option<ImpureGuardExpr> {
    if syntax_expression_defers_body(expr) {
        return None;
    }
    if guard_expr_kind_is_impure(expr.kind) {
        return Some(ImpureGuardExpr::Kind(expr.kind));
    }
    if syntax_expr_is_template_call(expr, templates) {
        return Some(ImpureGuardExpr::TemplateCall);
    }
    let resolution = facts
        .call_resolutions
        .and_then(|calls| calls.get(&call_site_id(expr)))
        .copied();
    if resolution == Some(CallResolution::EffectfulLocal) {
        return Some(ImpureGuardExpr::EffectfulLocalCall);
    }
    if resolution == Some(CallResolution::EffectfulConversion) {
        return Some(ImpureGuardExpr::EffectfulTraitReceiverCall);
    }
    if resolution == Some(CallResolution::UnprovenCallback) {
        return Some(ImpureGuardExpr::UnprovenFunctionValueCall);
    }
    let proven = resolution == Some(CallResolution::Pure);
    if let Some((function_name, arity)) = local_syntax_call_identity(expr) {
        if resolution == Some(CallResolution::BoundCallback)
            || facts
                .conditional_function_values
                .is_some_and(|names| names.contains(function_name))
        {
            return expr
                .children
                .iter()
                .skip(1)
                .find_map(|child| first_impure_expr(child, templates, facts));
        }
        if facts
            .function_values
            .is_some_and(|names| names.contains(function_name))
        {
            return Some(ImpureGuardExpr::UnprovenFunctionValueCall);
        }
        let (declared, proven) = match resolution {
            Some(CallResolution::Local { declared, proven }) => (declared, proven),
            _ => (arity, proven),
        };
        if facts.local_has_effects(LocalCall::Function((function_name.to_owned(), declared))) {
            return Some(ImpureGuardExpr::EffectfulLocalCall);
        }
        if !proven
            && facts
                .conditional_local
                .is_some_and(|calls| calls.contains(&(function_name.to_string(), declared)))
        {
            return Some(ImpureGuardExpr::EffectfulLocalCall);
        }
        if !proven
            && facts
                .imported
                .is_some_and(|calls| calls.contains(&(function_name.to_string(), arity)))
        {
            return Some(ImpureGuardExpr::EffectfulImportedCall);
        }
    }
    if let Some((module_alias, function_name)) =
        module_member_call_identity(expr).filter(|_| resolution != Some(CallResolution::Receiver))
    {
        let identity = (
            module_alias.to_string(),
            function_name.to_string(),
            expr.arity,
        );
        if !proven
            && facts
                .qualified
                .is_some_and(|calls| calls.contains(&identity))
        {
            return Some(ImpureGuardExpr::EffectfulImportedCall);
        }
        if !facts
            .module_aliases
            .is_some_and(|aliases| aliases.contains(module_alias))
            && facts
                .trait_qualified
                .is_some_and(|calls| calls.contains(&identity))
        {
            return Some(ImpureGuardExpr::EffectfulTraitCall);
        }
    }
    let empty_aliases = HashSet::new();
    let module_aliases = facts
        .module_aliases
        .filter(|_| resolution != Some(CallResolution::Receiver))
        .unwrap_or(&empty_aliases);
    if let Some((method, arity)) = receiver_method_call_identity(expr, module_aliases) {
        let identity = (method.to_string(), arity);
        if !proven
            && facts
                .local_receiver_callbacks
                .is_some_and(|methods| methods.contains(&identity))
        {
            return Some(ImpureGuardExpr::UnprovenFunctionValueCall);
        }
        if !proven
            && facts
                .imported_receiver
                .is_some_and(|calls| calls.contains(&identity))
        {
            return Some(ImpureGuardExpr::EffectfulImportedReceiverCall);
        }
        if !proven
            && facts
                .trait_receiver
                .is_some_and(|calls| calls.contains(&identity))
        {
            return Some(ImpureGuardExpr::EffectfulTraitReceiverCall);
        }
    }

    expr.children
        .iter()
        .find_map(|child| first_impure_expr(child, templates, facts))
        .or_else(|| {
            expr.fields
                .iter()
                .find_map(|field| first_impure_expr(&field.value, templates, facts))
        })
        .or_else(|| {
            expr.clauses.iter().find_map(|clause| {
                clause
                    .guard
                    .as_deref()
                    .and_then(|guard| first_impure_expr(guard, templates, facts))
                    .or_else(|| first_impure_expr(&clause.body, templates, facts))
            })
        })
        .or_else(|| {
            expr.catch_clauses.iter().find_map(|clause| {
                clause
                    .guard
                    .as_deref()
                    .and_then(|guard| first_impure_expr(guard, templates, facts))
                    .or_else(|| first_impure_expr(&clause.body, templates, facts))
            })
        })
        .or_else(|| {
            expr.try_after.as_ref().and_then(|after| {
                first_impure_expr(&after.trigger, templates, facts)
                    .or_else(|| first_impure_expr(&after.body, templates, facts))
            })
        })
}

/// Extracts a module-member call identity from `Module.member(...)`.
///
/// Inputs:
/// - `expr`: syntax-output expression subtree.
///
/// Output:
/// - `Some((module_alias, member))` for module-shaped member calls.
/// - `None` for local calls, receiver calls, or malformed call expressions.
///
/// Transformation:
/// - Reads syntax-output call metadata only; semantic import resolution remains
///   in the normal typechecker path.
fn module_member_call_identity(expr: &SyntaxExprOutput) -> Option<(&str, &str)> {
    if expr.kind != SyntaxExprKind::Call {
        return None;
    }
    if let Some(remote) = expr.remote.as_deref() {
        return Some((remote, expr.children.first()?.text.as_deref()?));
    }
    let callee = expr.children.first()?;
    if callee.kind != SyntaxExprKind::FieldAccess {
        return None;
    }
    let receiver = callee.children.first()?;
    match receiver.kind {
        SyntaxExprKind::Atom | SyntaxExprKind::Var => {
            Some((receiver.text.as_deref()?, callee.text.as_deref()?))
        }
        _ => None,
    }
}

fn receiver_method_call_identity<'a>(
    expr: &'a SyntaxExprOutput,
    imported_module_aliases: &HashSet<String>,
) -> Option<(&'a str, usize)> {
    let (receiver, method) = receiver_method_call_parts(expr)?;
    if matches!(receiver.kind, SyntaxExprKind::Atom | SyntaxExprKind::Var)
        && receiver
            .text
            .as_ref()
            .is_some_and(|name| imported_module_aliases.contains(name))
    {
        return None;
    }
    Some((method, expr.arity))
}

/// Returns whether an expression kind is categorically invalid inside guards.
///
/// Inputs:
/// - `kind`: syntax-output expression kind.
///
/// Output:
/// - `true` when the expression form implies mutation, raw side effects, or
///   rendering/runtime work rather than pure guard selection.
///
/// Transformation:
/// - Keeps the first guard-purity rule explicit and auditable until full
///   inferred purity and effect typing are available.
fn guard_expr_kind_is_impure(kind: SyntaxExprKind) -> bool {
    matches!(
        kind,
        SyntaxExprKind::IndexAssign
            | SyntaxExprKind::FunctionCall
            | SyntaxExprKind::RawMacro
            | SyntaxExprKind::HtmlBlock
            | SyntaxExprKind::TemplateInstantiate
    )
}

/// Returns whether an expression is a direct generated template function call.
///
/// Inputs:
/// - `expr`: syntax-output expression.
/// - `templates`: template declarations visible in the current module.
///
/// Output:
/// - `true` when the expression is `Page(...)` for a declared local template.
///
/// Transformation:
/// - Mirrors template-call normalization early enough for guard and `@pure`
///   validation, before expression inference rewrites the call to an explicit
///   template-instantiation node.
fn syntax_expr_is_template_call(
    expr: &SyntaxExprOutput,
    templates: &HashMap<String, TemplateScheme>,
) -> bool {
    if expr.kind != SyntaxExprKind::Call || expr.remote.is_some() {
        return false;
    }

    expr.children.first().is_some_and(|callee| {
        callee.kind == SyntaxExprKind::Var
            && callee
                .text
                .as_deref()
                .is_some_and(|name| templates.contains_key(name))
    })
}

/// One expression form classified as effectful for guards and pure contexts.
#[derive(Clone, Copy)]
enum ImpureGuardExpr {
    Kind(SyntaxExprKind),
    UnprovenFunctionValueCall,
    TemplateCall,
    EffectfulLocalCall,
    EffectfulImportedCall,
    EffectfulImportedReceiverCall,
    EffectfulTraitCall,
    EffectfulTraitReceiverCall,
}

/// Returns the diagnostic label for one impure guard expression kind.
///
/// Inputs:
/// - `kind`: expression kind already classified as impure for guards.
///
/// Output:
/// - Stable, source-facing expression label.
///
/// Transformation:
/// - Avoids leaking Rust enum names into diagnostics.
fn impure_guard_expr_label(impure: ImpureGuardExpr) -> &'static str {
    match impure {
        ImpureGuardExpr::TemplateCall => "template instantiation",
        ImpureGuardExpr::UnprovenFunctionValueCall => "unproven function-value call",
        ImpureGuardExpr::EffectfulLocalCall => "effectful local function call",
        ImpureGuardExpr::EffectfulImportedCall => "effectful imported function call",
        ImpureGuardExpr::EffectfulImportedReceiverCall => "effectful imported receiver method call",
        ImpureGuardExpr::EffectfulTraitCall => "effectful trait call without a purity contract",
        ImpureGuardExpr::EffectfulTraitReceiverCall => {
            "effectful receiver-style trait call without a purity contract"
        }
        ImpureGuardExpr::Kind(SyntaxExprKind::IndexAssign) => "indexed assignment",
        ImpureGuardExpr::Kind(SyntaxExprKind::FunctionCall) => "unproven function-value call",
        ImpureGuardExpr::Kind(SyntaxExprKind::RawMacro) => "raw macro",
        ImpureGuardExpr::Kind(SyntaxExprKind::HtmlBlock) => "html block",
        ImpureGuardExpr::Kind(SyntaxExprKind::TemplateInstantiate) => "template instantiation",
        _ => "impure expression",
    }
}
