//! Preserve the defining module's scope for inherited receiver bodies.
//!
//! An interface carries only a signature and the presence of a default.
//! The provider owns a hidden generic function. A concrete imported impl
//! forwards to it through ordinary checked trait dispatch and specialization.

use super::receiver_defaults::expression;
use crate::terlan_hir::{
    first_order_trait, public_type_path, qualify_syntax_type_text_with_binders, trait_application,
    ResolvedModule,
};
use crate::terlan_syntax::{
    SyntaxDeclarationOutput, SyntaxDeclarationPayload, SyntaxExprKind, SyntaxExprOutput,
    SyntaxFunctionClauseOutput, SyntaxImplMethodOutput, SyntaxModuleOutput, SyntaxParamOutput,
    SyntaxPatternKind, SyntaxPatternOutput, SyntaxTypeOutput,
};
use std::collections::HashMap;

const DEFAULT_PROVIDER: &str = "$trait_default$";

fn default_provider_symbol(owner: &str, method: &str) -> String {
    format!("{DEFAULT_PROVIDER}{owner}${method}")
}

fn default_provider_parts(symbol: &str) -> Option<(&str, &str)> {
    symbol.strip_prefix(DEFAULT_PROVIDER)?.split_once('$')
}

pub(in crate::compiler::typeck) fn callable_label(symbol: &str) -> String {
    match default_provider_parts(symbol) {
        Some((owner, method)) => format!("default method {owner}.{method}"),
        None => format!("function {symbol}"),
    }
}

/// Only compiler-generated forwarding calls use this reserved namespace.
pub(crate) fn default_provider_trait<'a>(symbol: &'a str, method: &str) -> Option<&'a str> {
    let (owner, name) = default_provider_parts(symbol)?;
    (name == method).then_some(owner)
}

fn clause(params: &[SyntaxParamOutput], body: SyntaxExprOutput) -> SyntaxFunctionClauseOutput {
    SyntaxFunctionClauseOutput {
        span: body.span,
        patterns: params
            .iter()
            .map(|param| SyntaxPatternOutput {
                kind: if param.name == "_" {
                    SyntaxPatternKind::Wildcard
                } else {
                    SyntaxPatternKind::Var
                },
                text: (param.name != "_").then(|| param.name.clone()),
                arity: 0,
                children: Vec::new(),
                fields: Vec::new(),
                span: None,
                expanded_from: Vec::new(),
            })
            .collect(),
        guard: None,
        has_guard: false,
        body,
    }
}

/// Typecheck the generic body with its own trait bound even when all
/// implementations live in other packages. Generate the same body for Core.
pub(in crate::compiler::typeck) fn providers(module: &mut SyntaxModuleOutput) {
    let mut providers = Vec::new();
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Trait {
            name,
            params,
            methods,
            is_public: true,
            ..
        } = &declaration.payload
        {
            if !first_order_trait(params) {
                continue;
            }
            for method in methods {
                let Some(body) = &method.default_body else {
                    continue;
                };
                if !method.has_receiver || method.params.iter().any(|p| p.is_mutable) {
                    continue;
                }
                let mut generic_params = params.clone();
                generic_params.extend(method.generic_params.clone());
                let mut generic_bounds = method.generic_bounds.clone();
                generic_bounds.push(format!("{name}[{}]", params.join(", ")));
                providers.push(SyntaxDeclarationOutput {
                    index: declaration.index,
                    class: terlan_grammar::OwnedRule::FunctionDecl,
                    span: method.span,
                    docs: Vec::new(),
                    annotations: Vec::new(),
                    payload: SyntaxDeclarationPayload::Function {
                        name: default_provider_symbol(name, &method.name),
                        generic_params,
                        generic_bounds,
                        params: method.params.clone(),
                        return_type: method.return_type.clone(),
                        is_public: true,
                        is_macro: false,
                        clauses: vec![clause(&method.params, body.clone())],
                    },
                });
            }
        }
    }
    module.declarations.extend(providers);
}

pub(super) fn materialize(module: &mut SyntaxModuleOutput, resolved: &ResolvedModule) {
    for declaration in &mut module.declarations {
        if let SyntaxDeclarationPayload::TraitImpl {
            trait_ref,
            generic_params,
            is_negative: false,
            methods,
            ..
        } = &mut declaration.payload
        {
            if generic_params.is_empty() {
                inherit(
                    trait_ref,
                    methods,
                    resolved,
                    &mut std::collections::HashSet::new(),
                );
            }
        }
    }
}

fn inherit(
    reference: &SyntaxTypeOutput,
    methods: &mut Vec<SyntaxImplMethodOutput>,
    resolved: &ResolvedModule,
    visited: &mut std::collections::HashSet<String>,
) {
    let Some((head, args)) = trait_application(&reference.text) else {
        return;
    };
    let Some((module, name)) = resolved
        .imported_traits
        .get(head)
        .map(|import| (import.source_module.as_str(), import.source_name.as_str()))
        .or_else(|| head.rsplit_once('.'))
    else {
        return;
    };
    let Some(provider) = resolved.interface_map.get(module) else {
        return;
    };
    let Some(signature) = provider.traits.get(name) else {
        return;
    };
    if signature.type_params.len() != args.len() || !first_order_trait(&signature.type_params) {
        return;
    }
    if !visited.insert(public_type_path(module, name)) {
        return;
    }
    let mut bindings = provider
        .public_types
        .iter()
        .map(|ty| (ty.clone(), public_type_path(module, ty)))
        .collect::<HashMap<_, _>>();
    bindings.extend(
        signature
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().map(|arg| arg.to_string())),
    );
    // An inherited default stays in the scope that defines its body.
    // Supply the concrete parent arguments and prefer every nearer override.
    for parent in signature.super_traits.iter().rev() {
        let mut next = reference.clone();
        let mut names = bindings.clone();
        names.extend(
            provider
                .traits
                .keys()
                .map(|name| (name.clone(), format!("{module}.{name}"))),
        );
        next.text = qualify_syntax_type_text_with_binders(parent, &names, &[]);
        let mut inherited = Vec::new();
        inherit(&next, &mut inherited, resolved, visited);
        for method in inherited {
            if !signature.methods.contains_key(&method.name)
                && !methods.iter().any(|own| own.name == method.name)
            {
                methods.push(method);
            }
        }
    }
    let mut inherited = signature
        .methods
        .iter()
        .filter(|(name, method)| {
            method.has_default
                && method.has_receiver
                && !method.params.iter().any(|p| p.is_mutable)
                && !methods.iter().any(|item| item.name == **name)
        })
        .collect::<Vec<_>>();
    inherited.sort_by_key(|(name, _)| *name);
    let span = reference.span;
    let ty = |text| SyntaxTypeOutput {
        text,
        docs: Vec::new(),
        span,
    };
    for (method_name, method) in inherited {
        let mut generic_params = method.generic_params.clone();
        let mut method_bindings = bindings.clone();
        crate::terlan_hir::avoid_trait_capture(&[], &mut generic_params, &mut method_bindings);
        let bind = |text: &str| {
            qualify_syntax_type_text_with_binders(text, &method_bindings, &generic_params)
        };
        let mut call = expression(SyntaxExprKind::Call, None);
        call.span = span;
        call.remote = Some(module.to_owned());
        call.children.push(expression(
            SyntaxExprKind::Var,
            Some(default_provider_symbol(name, method_name)),
        ));
        call.type_args = args
            .iter()
            .map(|arg| ty(arg.to_string()))
            .chain(generic_params.iter().cloned().map(ty))
            .collect();
        let params = method
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let name = format!("$argument{index}");
                call.children
                    .push(expression(SyntaxExprKind::Var, Some(name.clone())));
                SyntaxParamOutput {
                    name,
                    annotation: ty(bind(&param.annotation)),
                    is_mutable: false,
                    has_default: false,
                    default: None,
                    default_text: None,
                    pattern_text: None,
                    span,
                }
            })
            .collect::<Vec<_>>();
        call.arity = params.len();
        call.arg_names = vec![None; call.arity];
        methods.push(SyntaxImplMethodOutput {
            docs: Vec::new(),
            name: method_name.clone(),
            has_receiver: true,
            generic_params: generic_params.clone(),
            generic_bounds: method
                .generic_bounds
                .iter()
                .map(|bound| bind(bound))
                .collect(),
            return_type: ty(bind(&method.return_type)),
            clauses: vec![clause(&params, call)],
            params,
            span,
        });
    }
}
