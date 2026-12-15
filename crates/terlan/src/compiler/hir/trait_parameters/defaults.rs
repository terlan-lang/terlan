//! Give local concrete implementations the receiver bodies they inherit.

use super::*;
use crate::terlan_syntax::{
    SyntaxExprOutput, SyntaxFunctionClauseOutput, SyntaxImplMethodOutput, SyntaxPatternKind,
    SyntaxPatternOutput, SyntaxTraitMethodOutput,
};

/// Expand before checking and lowering so both passes see the same implementation.
/// An interface describes a default but does not carry its defining module's body.
pub(super) fn materialize(module: &mut SyntaxModuleOutput) {
    let mut defaults = HashMap::new();
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Trait {
            name,
            params,
            methods,
            ..
        } = &declaration.payload
        {
            for method in methods {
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
    let substitute =
        |text: &str| qualify_syntax_type_text_with_binders(text, bindings, &method.generic_params);
    let mut body = method.default_body.clone().expect("selected default body");
    substitute_body(&mut body, &substitute);
    let mut params = method.params.clone();
    for param in &mut params {
        param.annotation.text = substitute(&param.annotation.text);
        if let Some(default) = &mut param.default {
            substitute_body(default, &substitute);
        }
    }
    let mut return_type = method.return_type.clone();
    return_type.text = substitute(&return_type.text);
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
        generic_bounds: method
            .generic_bounds
            .iter()
            .map(|bound| substitute(bound))
            .collect(),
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
