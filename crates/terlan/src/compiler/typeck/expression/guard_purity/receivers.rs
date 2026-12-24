//! Keep receiver evidence for one lexical chain during the purity walk.
use super::*;
use std::cell::{Cell, RefCell};

type Bindings = HashMap<TypeVarId, Type>;

struct Evidence {
    site: usize,
    ty: Type,
    bindings: Bindings,
}

/// Ordinary inference descends from the outer receiver to its base. Only
/// observe that exact path. Arguments and speculative calls can have other
/// bindings even when they use the same source span.
pub(in crate::compiler::typeck) struct ReceiverTrial<'a> {
    next: Cell<usize>,
    initial: &'a Bindings,
    results: RefCell<Vec<Evidence>>,
}

impl ReceiverTrial<'_> {
    pub(in super::super) fn enter(
        &self,
        call: &SyntaxExprOutput,
        receiver: &SyntaxExprOutput,
        subst: &Bindings,
    ) -> bool {
        if self.next.get() != call_site_id(call) || self.initial != subst {
            return false;
        }
        self.next.set(call_site_id(receiver));
        true
    }

    pub(in super::super) fn record(&self, expr: &SyntaxExprOutput, ty: &Type, subst: &Bindings) {
        self.results.borrow_mut().push(Evidence {
            site: call_site_id(expr),
            ty: apply_subst(ty, subst),
            bindings: subst.clone(),
        });
    }
}

pub(super) fn collect(
    mut expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext<'_>,
    subst: &Bindings,
    calls: &mut HashMap<usize, CallResolution>,
) {
    let trial = ReceiverTrial {
        next: Cell::new(0),
        initial: subst,
        results: RefCell::default(),
    };
    while let Some((receiver, method)) = receiver_method_call_parts(expr) {
        collect_proven_pure_module_call(expr, locals, ctx, subst, calls);
        let mut trial_errors = Vec::new();
        // Receiver observations unwind in the reverse order of this walk.
        let prior = trial
            .results
            .borrow_mut()
            .pop_if(|item| item.site == call_site_id(expr));
        let (receiver_type, trial_subst) = if let Some(item) = prior {
            (item.ty, item.bindings)
        } else {
            trial.next.set(call_site_id(receiver));
            let mut probe = *ctx;
            probe.effectful_calls.receiver_trial = Some(&trial);
            let mut bindings = subst.clone();
            let ty = infer_syntax_expr(receiver, locals, &probe, &mut bindings, &mut trial_errors);
            (apply_subst(&ty, &bindings), bindings)
        };
        let primitive =
            primitive_receiver_method_scheme(&receiver_type, method, expr.arity).is_some();
        let shadowed = receiver
            .text
            .as_deref()
            .is_some_and(|name| locals.contains_key(name) && ctx.module_aliases.contains_key(name));
        if shadowed {
            calls.insert(call_site_id(expr), CallResolution::Receiver);
        }
        let resolution = if primitive {
            Some(CallResolution::Pure)
        } else if trial_errors.is_empty() {
            receiver_resolution(method, expr, &receiver_type, locals, ctx, &trial_subst)
        } else {
            None
        };
        if let Some(resolution) = resolution {
            calls.insert(call_site_id(expr), resolution);
        } else if trial_errors.is_empty()
            && super::super::construction::public_record_field(receiver_type, method, ctx)
                .is_some_and(|ty| {
                    matches!(
                        expand_type_aliases(&ty, ctx.aliases),
                        Type::Function { .. } | Type::Callable { .. }
                    )
                })
        {
            calls.insert(call_site_id(expr), CallResolution::UnprovenCallback);
        }

        for arg in expr.children.iter().skip(1) {
            collect_pure_calls(arg, locals, ctx, subst, calls);
        }
        expr = receiver;
    }
    collect_pure_calls(expr, locals, ctx, subst, calls);
}
