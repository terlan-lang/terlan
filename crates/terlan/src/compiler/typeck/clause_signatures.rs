//! Infer a standalone clause group before publishing a signature. A preceding
//! typed header is already paired with its clauses by the parser.
use super::*;

struct Signature {
    parameters: Vec<String>,
    result: String,
    generics: Vec<String>,
}

/// A clause group that still needs a signature must stay out of public interfaces.
pub(crate) fn omitted(declaration: &SyntaxDeclarationOutput) -> bool {
    matches!(&declaration.payload,
        SyntaxDeclarationPayload::Function {return_type, clauses, params, ..}
        if return_type.text.is_empty() && !clauses.is_empty()
        && params.iter().all(|p| p.annotation.text.is_empty()))
}

pub(super) fn diagnostics(module: &SyntaxModuleOutput) -> Vec<Diagnostic> {
    module
        .declarations
        .iter()
        .filter(|d| omitted(d))
        .filter_map(|decl| {
            let SyntaxDeclarationPayload::Function { name, .. } = &decl.payload else {
                return None;
            };
            Some(Diagnostic {
                span: decl.span.into(),
                message: format!(
                    "cannot infer one signature for `{name}` from its clauses; declare a typed header"
                ),
                severity: DiagSeverity::Error,
            })
        })
        .collect()
}

/// A pending declaration never participates in overload or effect selection.
/// Each round may use only signatures proved in an earlier round. Cycles or
/// ambiguous contracts are reported by declaration checking at their source.
pub(crate) fn infer(
    module: &mut SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) {
    if !module.declarations.iter().any(omitted) {
        return;
    }
    let _capture = checked_receiver_calls::suspend_capture();
    let mut scope = module.clone();
    scope.declarations.retain(|d| !omitted(d));
    loop {
        let resolved =
            crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&scope, interfaces)
                .module;
        let additions = expression_context::with_module_context(&scope, &resolved, |ctx| {
            let mut ready = Vec::new();
            for decl in module.declarations.iter_mut().filter(|d| omitted(d)) {
                let SyntaxDeclarationPayload::Function {
                    params,
                    return_type,
                    clauses,
                    generic_params,
                    ..
                } = &mut decl.payload
                else {
                    continue;
                };
                let Some(signature) = infer_group(params.len(), clauses, ctx) else {
                    continue;
                };
                for (param, text) in params.iter_mut().zip(signature.parameters) {
                    param.annotation.text = text;
                }
                return_type.text = signature.result;
                *generic_params = signature.generics;
                ready.push(decl.clone());
            }
            ready
        });
        if additions.is_empty() || !module.declarations.iter().any(omitted) {
            break;
        }
        scope.declarations.extend(additions);
    }
}

/// Keep the declared variant aliases when a parameter is destructured
/// by constructors. Binding the parameter to the first tag alone makes
/// later alternatives fail and loses the provider's generic parameters.
fn variant_parameter(
    clauses: &[SyntaxFunctionClauseOutput],
    position: usize,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let mut variants = Vec::new();
    let mut names = HashSet::new();
    let mut tags = HashSet::new();
    for clause in clauses {
        let pattern = clause.patterns.get(position)?;
        if pattern.kind != SyntaxPatternKind::Constructor {
            continue;
        }
        let name = pattern.text.as_deref()?;
        if !names.insert(name) {
            continue;
        }
        if ctx.constructors.contains_key(name) {
            return None;
        }
        let alias = ctx.aliases.get(name)?;
        let schemes = alias_constructor_schemes(name, ctx.aliases)?;
        let [scheme] = schemes.as_slice() else {
            return None;
        };
        let tag = match &scheme.ret {
            Type::Tuple(items) => items.first()?,
            atom => atom,
        };
        let Type::LiteralAtom(tag) = tag else {
            return None;
        };
        if !tags.insert(tag.clone()) {
            return None;
        }
        let first = ctx.fresh_start(0);
        let variant = Type::Named {
            module: None,
            name: name.into(),
            args: (first..first + alias.params.len()).map(Type::Var).collect(),
        };
        ctx.reserve_fresh_types([&variant]);
        variants.push(variant);
    }
    (!variants.is_empty()).then(|| normalize_union(variants))
}

fn infer_group(
    arity: usize,
    clauses: &[SyntaxFunctionClauseOutput],
    ctx: &ExprInferContext<'_>,
) -> Option<Signature> {
    let first = ctx.fresh_start(0);
    let result = Type::Var(first + arity);
    ctx.reserve_fresh_types([&result]);
    let params = (0..arity)
        .map(|i| variant_parameter(clauses, i, ctx).unwrap_or(Type::Var(first + i)))
        .collect::<Vec<_>>();
    let mut subst = HashMap::new();
    for clause in clauses {
        if clause.patterns.len() != arity {
            return None;
        }
        let mut locals = HashMap::new();
        for (pattern, parameter) in clause.patterns.iter().zip(&params) {
            check_syntax_pattern(
                pattern,
                parameter,
                ctx.aliases,
                Some(ctx),
                &mut locals,
                &mut subst,
            )
            .ok()?;
        }
        if let Some(guard) = &clause.guard {
            // A valid guard can constrain an input. An invalid guard cannot
            // supply evidence, but the body can still prove a signature so
            // declaration checking reports the precise type or purity error.
            let mut trial = subst.clone();
            let mut narrowed = locals.clone();
            let mut errors = Vec::new();
            refine_by_syntax_guard(guard, &mut narrowed, ctx.aliases, &mut trial);
            let actual = infer_syntax_expr(guard, &narrowed, ctx, &mut trial, &mut errors);
            if errors.is_empty() && unify(&Type::Bool, &actual, &mut trial).is_ok() {
                subst = trial;
                locals = narrowed;
            }
        }
        let mut errors = Vec::new();
        let actual = infer_syntax_expr(&clause.body, &locals, ctx, &mut subst, &mut errors);
        if !errors.is_empty() || !has_evidence(&actual) {
            return None;
        }
        unify(&result, &widen_type_var_binding(actual), &mut subst).ok()?;
    }
    let ty = apply_subst(
        &Type::Function {
            params,
            ret: Box::new(result),
        },
        &subst,
    );
    let Type::Function { params, ret } = canonical_observation_type(&ty) else {
        return None;
    };
    let count = params
        .iter()
        .filter_map(max_type_var)
        .max()
        .map_or(0, |id| id + 1);
    // Only parameter variables can be generalized. A result-only variable is
    // missing evidence, even when a caller could supply a contextual type.
    if max_type_var(&ret).is_some_and(|id| id >= count) {
        return None;
    }
    let generics = (0..count).map(|id| format!("T{id}")).collect::<Vec<_>>();
    let (mut vars, mut next) = generic_type_variables(&generics);
    let mut render = |ty: &Type| {
        if !has_evidence(ty) {
            return None;
        }
        let text = types::signature_type(ty);
        let checked = parse_type_expr(&text, ctx.alias_names, &mut vars, &mut next)?;
        (checked == *ty || type_system::are_unit_equivalent_types(&checked, ty)).then_some(text)
    };
    Some(Signature {
        parameters: params.iter().map(&mut render).collect::<Option<_>>()?,
        result: render(&ret)?,
        generics,
    })
}

fn has_evidence(ty: &Type) -> bool {
    match ty {
        Type::Dynamic | Type::Placeholder => false,
        Type::List(item)
        | Type::Array { elem: item, .. }
        | Type::Existential { body: item, .. } => has_evidence(item),
        Type::Tuple(items)
        | Type::Union(items)
        | Type::Named { args: items, .. }
        | Type::Apply { args: items, .. } => items.iter().all(has_evidence),
        Type::Map(fields) => fields.iter().all(|field| has_evidence(&field.value)),
        Type::Function { params, ret } => params.iter().all(has_evidence) && has_evidence(ret),
        Type::Callable {
            params,
            ret,
            effects,
        } => params.iter().all(has_evidence) && has_evidence(ret) && has_evidence(effects),
        Type::Bool
        | Type::Int
        | Type::Float
        | Type::Number
        | Type::Atom
        | Type::Binary
        | Type::Never
        | Type::Term
        | Type::Var(_)
        | Type::LiteralInt(_)
        | Type::LiteralAtom(_)
        | Type::LiteralBool(_) => true,
    }
}
