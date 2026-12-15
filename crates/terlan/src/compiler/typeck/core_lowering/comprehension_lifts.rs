//! GuardResult container inference for comprehension lowering.

use super::*;

/// Attaches typechecked `GuardResult` lift containers before CoreIR lowering.
pub(super) fn annotate_syntax_comprehension_lifts(
    module: &mut SyntaxModuleOutput,
    resolved: &ResolvedModule,
) {
    let mut lifts = Vec::new();
    for interface in std::iter::once(&resolved.interface).chain(resolved.interface_map.values()) {
        for conformance in &interface.trait_conformances {
            if conformance.is_negative {
                continue;
            }
            let Some(instance) = parse_trait_instance_from_text(&conformance.trait_ref) else {
                continue;
            };
            if instance.name.rsplit('.').next() != Some("GuardResult") {
                continue;
            }
            let [result, container] = instance.type_args.as_slice() else {
                continue;
            };
            lifts.push((type_constructor_head(result), container.clone()));
        }
    }

    for declaration in &mut module.declarations {
        let clauses = match &mut declaration.payload {
            SyntaxDeclarationPayload::Function { clauses, .. }
            | SyntaxDeclarationPayload::Method { clauses, .. } => clauses,
            _ => continue,
        };
        for clause in clauses {
            annotate_comprehension_lifts_in_expr(&mut clause.body, resolved, &lifts);
            if let Some(guard) = &mut clause.guard {
                annotate_comprehension_lifts_in_expr(guard, resolved, &lifts);
            }
        }
    }
}

fn annotate_comprehension_lifts_in_expr(
    expr: &mut SyntaxExprOutput,
    resolved: &ResolvedModule,
    lifts: &[(String, String)],
) {
    if expr.kind == SyntaxExprKind::ListComprehension {
        let guard_start = expr.patterns.len() + 1;
        let mut selected: Option<String> = None;
        for guard in expr.children.iter().skip(guard_start) {
            let Some(result) = syntax_call_return_type(guard, resolved) else {
                continue;
            };
            let head = type_constructor_head(result);
            for (result_head, container) in lifts {
                if type_heads_match(&head, result_head) {
                    selected.get_or_insert_with(|| container.clone());
                }
            }
        }
        expr.comprehension_lift = selected;
    }

    for child in &mut expr.children {
        annotate_comprehension_lifts_in_expr(child, resolved, lifts);
    }
    for guard in expr.let_guards.iter_mut().flatten() {
        annotate_comprehension_lifts_in_expr(guard, resolved, lifts);
    }
    for field in &mut expr.fields {
        annotate_comprehension_lifts_in_expr(&mut field.value, resolved, lifts);
    }
    for clause in expr.clauses.iter_mut().chain(&mut expr.catch_clauses) {
        if let Some(guard) = &mut clause.guard {
            annotate_comprehension_lifts_in_expr(guard, resolved, lifts);
        }
        annotate_comprehension_lifts_in_expr(&mut clause.body, resolved, lifts);
    }
    if let Some(after) = &mut expr.try_after {
        annotate_comprehension_lifts_in_expr(&mut after.trigger, resolved, lifts);
        annotate_comprehension_lifts_in_expr(&mut after.body, resolved, lifts);
    }
}

fn syntax_call_return_type<'a>(
    expr: &SyntaxExprOutput,
    resolved: &'a ResolvedModule,
) -> Option<&'a str> {
    if expr.kind != SyntaxExprKind::Call {
        return None;
    }
    let name = expr.children.first()?.text.as_deref()?;
    if let Some(module) = expr.remote.as_deref() {
        return resolved
            .interface_map
            .get(module)
            .and_then(|interface| interface.functions.get(&(name.to_string(), expr.arity)))
            .map(|signature| signature.return_type.as_str());
    }
    if let Some(symbol) = resolved
        .function_symbols
        .get(&(name.to_string(), expr.arity))
    {
        return Some(symbol.return_type.as_str());
    }
    let mut matches = resolved.interface_map.values().filter_map(|interface| {
        interface
            .functions
            .get(&(name.to_string(), expr.arity))
            .map(|signature| signature.return_type.as_str())
    });
    let first = matches.next()?;
    matches.all(|candidate| candidate == first).then_some(first)
}

fn type_constructor_head(ty: &str) -> String {
    ty.split_once('[')
        .map(|(head, _)| head)
        .unwrap_or(ty)
        .trim()
        .to_string()
}

fn type_heads_match(left: &str, right: &str) -> bool {
    left == right || left.rsplit('.').next() == right.rsplit('.').next()
}
