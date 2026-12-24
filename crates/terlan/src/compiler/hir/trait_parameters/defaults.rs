//! Give local concrete implementations the receiver bodies they inherit.

use super::*;
use crate::terlan_syntax::{
    SyntaxExprOutput, SyntaxFunctionClauseOutput, SyntaxImplMethodOutput, SyntaxPatternKind,
    SyntaxPatternOutput, SyntaxTraitMethodOutput,
};

/// Expand before checking and lowering so both passes see the same implementation.
/// An interface describes a default but does not carry its defining module's body.
pub(super) fn materialize(module: &mut SyntaxModuleOutput, inherited: &inheritance::Inherited) {
    let mut defaults = HashMap::new();
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Trait {
            name,
            params,
            methods,
            ..
        } = &declaration.payload
        {
            for method in methods
                .iter()
                .chain(inherited.get(name).into_iter().flatten())
            {
                if method.has_receiver && method.default_body.is_some() {
                    defaults
                        .entry(name.clone())
                        .or_insert_with(Vec::new)
                        .push((params.clone(), method.clone()));
                }
            }
        }
    }
    if defaults.is_empty() {
        return;
    }
    for declaration in &mut module.declarations {
        let SyntaxDeclarationPayload::TraitImpl {
            trait_ref,
            generic_params,
            is_negative: false,
            methods,
            ..
        } = &mut declaration.payload
        else {
            continue;
        };
        if !generic_params.is_empty() {
            continue;
        }
        let Some((name, args)) = trait_application(&trait_ref.text) else {
            continue;
        };
        let Some(inherited) = defaults.get(name) else {
            continue;
        };
        for (params, method) in inherited {
            if params.len() != args.len()
                || !first_order_trait(params)
                || methods.iter().any(|item| item.name == method.name)
            {
                continue;
            }
            let bindings = params
                .iter()
                .cloned()
                .zip(args.iter().map(|arg| arg.to_string()))
                .collect();
            methods.push(instantiate(method, &bindings));
        }
    }
}

fn instantiate(
    method: &SyntaxTraitMethodOutput,
    bindings: &HashMap<String, String>,
) -> SyntaxImplMethodOutput {
    let mut method = method.clone();
    let mut bindings = bindings.clone();
    inheritance::avoid_capture(&[], &mut method.generic_params, &mut bindings);
    specialize(&mut method, &bindings);
    let params = method.params;
    let return_type = method.return_type;
    let body = method.default_body.expect("selected default body");
    let patterns = params
        .iter()
        .map(|param| {
            let wildcard = param.name == "_";
            SyntaxPatternOutput {
                kind: if wildcard {
                    SyntaxPatternKind::Wildcard
                } else {
                    SyntaxPatternKind::Var
                },
                text: (!wildcard).then(|| param.name.clone()),
                arity: 0,
                children: Vec::new(),
                fields: Vec::new(),
                span: None,
                expanded_from: Vec::new(),
            }
        })
        .collect();
    SyntaxImplMethodOutput {
        docs: method.docs.clone(),
        name: method.name.clone(),
        has_receiver: method.has_receiver,
        generic_params: method.generic_params.clone(),
        params,
        return_type,
        generic_bounds: method.generic_bounds,
        clauses: vec![SyntaxFunctionClauseOutput {
            patterns,
            guard: None,
            has_guard: false,
            body,
            span: method.span,
        }],
        span: method.span,
    }
}

/// Keep the signature, explicit call arguments and typed closures in one scope.
pub(super) fn specialize(method: &mut SyntaxTraitMethodOutput, bindings: &HashMap<String, String>) {
    let substitute =
        |text: &str| qualify_syntax_type_text_with_binders(text, bindings, &method.generic_params);
    if let Some(body) = &mut method.default_body {
        substitute_body(body, &substitute);
    }
    for param in &mut method.params {
        param.annotation.text = substitute(&param.annotation.text);
        if let Some(default) = &mut param.default {
            substitute_body(default, &substitute);
        }
    }
    method.return_type.text = substitute(&method.return_type.text);
    for bound in &mut method.generic_bounds {
        *bound = substitute(bound);
    }
}

fn substitute_body(expr: &mut SyntaxExprOutput, substitute: &impl Fn(&str) -> String) {
    for arg in &mut expr.type_args {
        arg.text = substitute(&arg.text);
    }
    for child in &mut expr.children {
        substitute_body(child, substitute);
    }
    for guard in expr.let_guards.iter_mut().flatten() {
        substitute_body(guard, substitute);
    }
    for field in &mut expr.fields {
        substitute_body(&mut field.value, substitute);
    }
    for clause in expr.clauses.iter_mut().chain(&mut expr.catch_clauses) {
        for ty in clause.parameter_types.iter_mut().flatten() {
            ty.text = substitute(&ty.text);
        }
        if let Some(guard) = &mut clause.guard {
            substitute_body(guard, substitute);
        }
        substitute_body(&mut clause.body, substitute);
    }
    if let Some(after) = &mut expr.try_after {
        substitute_body(&mut after.trigger, substitute);
        substitute_body(&mut after.body, substitute);
    }
}
