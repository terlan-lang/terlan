use std::collections::{HashMap, HashSet};

use crate::terlan_syntax::{
    SyntaxDeclarationOutput, SyntaxDeclarationPayload, SyntaxExprKind, SyntaxExprOutput,
    SyntaxFunctionClauseOutput, SyntaxModuleOutput, SyntaxParamOutput,
};

/// Local callable identity represented as source name and effective arity.
pub(crate) type CallableIdentity = (String, usize);

/// Proofs are local to the declarations in one syntax module. A name and
/// arity select an overload set, never an individual purity contract.
pub(crate) struct PureCallables<'a> {
    overloads: HashMap<CallableIdentity, Vec<&'a SyntaxDeclarationOutput>>,
}

impl PureCallables<'_> {
    pub(crate) fn contains(&self, declaration: &SyntaxDeclarationOutput) -> bool {
        syntax_declaration_callable_identity(declaration)
            .and_then(|key| self.overloads.get(&key))
            .is_some_and(|group| group.iter().any(|d| std::ptr::eq(*d, declaration)))
    }
}

/// Infer purity per declaration. Before type selection a direct call can
/// rely on a name and arity only when every possible target is pure.
pub(crate) fn infer_pure_callables(module: &SyntaxModuleOutput) -> PureCallables<'_> {
    let mut groups = HashMap::<CallableIdentity, Vec<_>>::new();
    for declaration in &module.declarations {
        if let Some(key) = syntax_declaration_callable_identity(declaration) {
            let explicit = declaration_has_pure_annotation(declaration);
            let possible = explicit || callable_can_infer_purity(module, declaration);
            groups
                .entry(key)
                .or_default()
                .push((declaration, explicit, possible));
        }
    }
    let mut proven = groups
        .iter()
        .filter(|(_, group)| group.iter().all(|(_, _, possible)| *possible))
        .map(|(key, _)| key.clone())
        .collect::<HashSet<_>>();
    loop {
        let mut changed = false;
        for (key, group) in &mut groups {
            for (declaration, explicit, possible) in group {
                if *possible && !*explicit && !callable_is_pure_under(declaration, &proven) {
                    *possible = false;
                    changed |= proven.remove(key);
                }
            }
        }
        if !changed {
            break;
        }
    }
    let overloads = groups
        .into_iter()
        .map(|(key, group)| {
            let pure = group
                .into_iter()
                .filter_map(|(decl, _, proved)| proved.then_some(decl))
                .collect();
            (key, pure)
        })
        .collect();
    PureCallables { overloads }
}

/// Only a reviewed intrinsic can supply a proof without a source body.
fn callable_can_infer_purity(
    module: &SyntaxModuleOutput,
    declaration: &SyntaxDeclarationOutput,
) -> bool {
    if declaration_has_annotation(declaration, &["compiler", "native"]) {
        return false;
    }
    if !declaration_has_annotation(declaration, &["compiler", "intrinsic"]) {
        return callable_has_body(declaration);
    }
    // A pure persistent operation can still write back to a mutable receiver.
    if matches!(&declaration.payload, SyntaxDeclarationPayload::Method { receiver, .. } if receiver.is_mutable)
    {
        return false;
    }
    let Some((function, arity)) = syntax_declaration_callable_identity(declaration) else {
        return false;
    };
    crate::terlan_typeck::core_intrinsic_is_pure(&module.module_name, &function, arity)
}

/// Extracts a direct local call identity from syntax output.
pub(crate) fn local_syntax_call_identity(expr: &SyntaxExprOutput) -> Option<(&str, usize)> {
    if expr.kind != SyntaxExprKind::Call || expr.remote.is_some() {
        return None;
    }
    let callee = expr.children.first()?;
    if callee.kind != SyntaxExprKind::Var {
        return None;
    }
    Some((callee.text.as_deref()?, expr.arity))
}

/// Reports whether evaluating an expression only constructs a deferred body.
///
/// Function bodies do not execute when a closure value is created. Purity
/// analysis must therefore classify the closure expression independently from
/// the effects that may occur when the resulting function value is invoked.
pub(crate) fn syntax_expression_defers_body(expr: &SyntaxExprOutput) -> bool {
    expr.kind == SyntaxExprKind::Fun
}

/// Extracts the effective local identity of a function or receiver method.
pub(crate) fn syntax_declaration_callable_identity(
    declaration: &SyntaxDeclarationOutput,
) -> Option<CallableIdentity> {
    match &declaration.payload {
        SyntaxDeclarationPayload::Function { name, params, .. } => {
            Some((name.clone(), params.len()))
        }
        SyntaxDeclarationPayload::Method { name, params, .. } => {
            Some((name.clone(), params.len() + 1))
        }
        _ => None,
    }
}

/// Reports whether a callable declaration exposes clauses for purity analysis.
fn callable_has_body(declaration: &SyntaxDeclarationOutput) -> bool {
    match &declaration.payload {
        SyntaxDeclarationPayload::Function { clauses, .. }
        | SyntaxDeclarationPayload::Method { clauses, .. } => !clauses.is_empty(),
        _ => false,
    }
}

/// Checks one callable under the current fixed-point set of proven identities.
fn callable_is_pure_under(
    declaration: &SyntaxDeclarationOutput,
    proven: &HashSet<CallableIdentity>,
) -> bool {
    let (params, clauses) = match &declaration.payload {
        SyntaxDeclarationPayload::Function {
            params, clauses, ..
        }
        | SyntaxDeclarationPayload::Method {
            params, clauses, ..
        } => (params, clauses),
        _ => return false,
    };

    params
        .iter()
        .all(|param| param_default_is_pure(param, proven))
        && clauses
            .iter()
            .all(|clause| clause_is_pure_under(clause, proven))
}

/// Checks an optional parameter default under the current purity proof set.
fn param_default_is_pure(param: &SyntaxParamOutput, proven: &HashSet<CallableIdentity>) -> bool {
    param
        .default
        .as_ref()
        .is_none_or(|default| expression_is_pure_under(default, proven))
}

/// Checks a callable clause guard and body under known purity proofs.
fn clause_is_pure_under(
    clause: &SyntaxFunctionClauseOutput,
    proven: &HashSet<CallableIdentity>,
) -> bool {
    clause
        .guard
        .as_ref()
        .is_none_or(|guard| expression_is_pure_under(guard, proven))
        && expression_is_pure_under(&clause.body, proven)
}

/// Conservatively proves one syntax expression free of observable effects.
fn expression_is_pure_under(expr: &SyntaxExprOutput, proven: &HashSet<CallableIdentity>) -> bool {
    if syntax_expression_defers_body(expr) {
        return true;
    }
    if matches!(
        expr.kind,
        SyntaxExprKind::IndexAssign
            | SyntaxExprKind::FunctionCall
            | SyntaxExprKind::Macro
            | SyntaxExprKind::RawMacro
            | SyntaxExprKind::HtmlBlock
            | SyntaxExprKind::TemplateInstantiate
    ) || (expr.kind == SyntaxExprKind::Var && expr.text.as_deref() == Some("native"))
    {
        return false;
    }
    if expr.kind == SyntaxExprKind::Call {
        let Some((name, arity)) = local_syntax_call_identity(expr) else {
            return false;
        };
        if !proven.contains(&(name.to_string(), arity)) {
            return false;
        }
    }

    expr.children
        .iter()
        .all(|child| expression_is_pure_under(child, proven))
        && expr
            .fields
            .iter()
            .all(|field| expression_is_pure_under(&field.value, proven))
        && expr.clauses.iter().all(|clause| {
            clause
                .guard
                .as_deref()
                .is_none_or(|guard| expression_is_pure_under(guard, proven))
                && expression_is_pure_under(&clause.body, proven)
        })
        && expr.catch_clauses.iter().all(|clause| {
            clause
                .guard
                .as_deref()
                .is_none_or(|guard| expression_is_pure_under(guard, proven))
                && expression_is_pure_under(&clause.body, proven)
        })
        && expr.try_after.as_ref().is_none_or(|after| {
            expression_is_pure_under(&after.trigger, proven)
                && expression_is_pure_under(&after.body, proven)
        })
}

/// Reports whether a declaration carries the compiler-validated `@pure`
/// metadata contract.
fn declaration_has_pure_annotation(declaration: &SyntaxDeclarationOutput) -> bool {
    declaration_has_annotation(declaration, &["pure"])
}

fn declaration_has_annotation(declaration: &SyntaxDeclarationOutput, path: &[&str]) -> bool {
    declaration.annotations.iter().any(|annotation| {
        annotation.path.len() == path.len()
            && annotation
                .path
                .iter()
                .map(String::as_str)
                .eq(path.iter().copied())
    })
}
