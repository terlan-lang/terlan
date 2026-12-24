//! Remote-call normalization for closed native application images.

use super::*;
use crate::terlan_typeck::{visit_core_expr_mut, CoreImport};
use std::cell::OnceCell;

/// Receiver identity outlives module-call normalization until types specialize.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteCallPhase {
    Early,
    BeforeSpecialization,
    Final,
}

type ProviderIndex<'a> = HashMap<(&'a str, usize), Vec<&'a str>>;

/// Collect borrowed declarations only for the phase that can select a
/// receiver. A provider may be imported both as a module and individually.
#[derive(Default)]
struct ReceiverExports<'a> {
    public: Vec<(&'a str, &'a str, usize)>,
    providers: OnceCell<ProviderIndex<'a>>,
}

impl ReceiverExports<'_> {
    fn resolve(
        &self,
        owner: &str,
        imports: &HashSet<&str>,
        name: &str,
        arity: usize,
    ) -> Option<String> {
        if imports.is_empty() {
            return None;
        }
        let providers = self.providers.get_or_init(|| {
            let mut by_call = HashMap::<_, Vec<_>>::new();
            for &(module, function, arity) in &self.public {
                by_call.entry((function, arity)).or_default().push(module);
            }
            by_call
        });
        let mut selected = None;
        for &module in providers.get(&(name, arity))? {
            if module == owner || selected == Some(module) {
                continue;
            }
            if imports.contains(module) || imports.contains(format!("{module}.{name}").as_str()) {
                if selected.is_some() {
                    return None;
                }
                selected = Some(module);
            }
        }
        selected.map(|module| format!("{module}.{name}"))
    }
}

pub(super) fn normalize_application_calls(cores: &mut [CoreModule], phase: RemoteCallPhase) {
    if phase != RemoteCallPhase::Final {
        for clause in cores
            .iter_mut()
            .flat_map(|core| &mut core.functions)
            .flat_map(|f| &mut f.clauses)
        {
            if let Some(body) = &mut clause.body.core_expr {
                normalize_remote_expr(body, phase, &|_, _| None);
            }
        }
        return;
    }

    // Keep names borrowed while rewriting disjoint bodies. Build the shared
    // lookup only if a receiver survives typed dispatch, and the import set
    // only for modules that actually need it.
    let mut exports = ReceiverExports::default();
    let mut bodies = Vec::new();
    let mut modules = Vec::with_capacity(cores.len());
    for core in cores {
        let start = bodies.len();
        for function in &mut core.functions {
            if function.public {
                exports
                    .public
                    .push((core.module.as_str(), function.name.as_str(), function.arity));
            }
            bodies.extend(
                function
                    .clauses
                    .iter_mut()
                    .filter_map(|clause| clause.body.core_expr.as_mut()),
            );
        }
        modules.push((&core.module, &core.imports, start..bodies.len()));
    }
    for (owner, imports, range) in modules {
        let visible = OnceCell::new();
        let resolve = |name: &str, arity| {
            let imports = visible.get_or_init(|| module_imports(imports));
            exports.resolve(owner, imports, name, arity)
        };
        for body in &mut bodies[range] {
            normalize_remote_expr(body, phase, &resolve);
        }
    }
}

fn module_imports(imports: &[CoreImport]) -> HashSet<&str> {
    imports
        .iter()
        .filter(|import| import.kind == CoreImportKind::Module)
        .map(|import| import.module.as_str())
        .collect()
}

fn normalize_remote_expr(
    body: &mut CoreExpr,
    phase: RemoteCallPhase,
    resolve: &impl Fn(&str, usize) -> Option<String>,
) {
    visit_core_expr_mut(body, &mut |expr| match expr {
        CoreExpr::RemoteCall {
            type_args,
            module,
            function,
            args,
        } => {
            if module == "std.test.Test" {
                if let Some(lowered) = test_assertion_expr(function, args) {
                    *expr = lowered;
                    return;
                }
            }
            if module == "__receiver__" {
                // Receiver identity is type-directed unless the caller gave
                // one unique provider explicit import authority. Never use a
                // sole application-wide survivor here: pruning can leave an
                // unrelated provider with the same name and arity.
                if phase == RemoteCallPhase::Final {
                    if let Some(target) = resolve(function, args.len()) {
                        *expr = CoreExpr::Call {
                            type_args: std::mem::take(type_args),
                            function: target,
                            args: std::mem::take(args),
                        };
                    }
                }
                return;
            }
            if phase == RemoteCallPhase::Early
                && matches!(
                    module.as_str(),
                    "std.collections.List" | "std.collections.Map"
                )
            {
                return;
            }
            if crate::compiler::native_ir::template_values::is_managed_template_module(module) {
                return;
            }
            *expr = CoreExpr::Call {
                type_args: std::mem::take(type_args),
                function: format!("{module}.{function}"),
                args: std::mem::take(args),
            };
        }
        CoreExpr::Call { function, args, .. } => {
            if let Some(function) = function.strip_prefix("std.test.Test.") {
                if let Some(lowered) = test_assertion_expr(function, args) {
                    *expr = lowered;
                }
            }
            if phase == RemoteCallPhase::Final {
                normalize_selected_primitive(expr);
            }
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            ..
        } if phase == RemoteCallPhase::Final => {
            if let Some(target) = resolve(method, args.len().saturating_add(1)) {
                let receiver =
                    std::mem::replace(receiver.as_mut(), CoreExpr::Atom("Unit".to_string()));
                let mut call_args = vec![receiver];
                call_args.append(args);
                *expr = CoreExpr::Call {
                    type_args: Vec::new(),
                    function: target,
                    args: call_args,
                };
            }
        }
        _ => {}
    });
}

/// Late receiver resolution must not execute registered primitive placeholder bodies.
fn normalize_selected_primitive(expr: &mut CoreExpr) {
    let CoreExpr::Call {
        type_args,
        function,
        args,
    } = expr
    else {
        return;
    };
    if !type_args.is_empty() {
        return;
    }
    let Some((module, name)) = function.rsplit_once('.') else {
        return;
    };
    use crate::terlan_typeck::core_intrinsic_lowering::{
        core_primitive_expr, core_primitive_intrinsic,
    };
    if let Some(intrinsic) = core_primitive_intrinsic(module, name, args.len()) {
        *expr = core_primitive_expr(
            intrinsic,
            std::mem::take(args),
            crate::terlan_syntax::span::Span::new(0, 0),
        );
    }
}

pub(super) fn test_assertion_expr(function: &str, args: &mut Vec<CoreExpr>) -> Option<CoreExpr> {
    match (function, args.len()) {
        ("assert" | "assert_true", 1) => std::mem::take(args).pop(),
        ("assert_false", 1) => Some(CoreExpr::UnaryOp {
            operator: "not".to_string(),
            operand: Box::new(std::mem::take(args).pop()?),
        }),
        ("assert_equal" | "assert_not_equal", 2) => {
            let mut values = std::mem::take(args);
            let right = values.pop()?;
            let left = values.pop()?;
            Some(CoreExpr::BinaryOp {
                operator: if function == "assert_equal" {
                    "==".to_string()
                } else {
                    "!=".to_string()
                },
                left: Box::new(left),
                right: Box::new(right),
            })
        }
        ("fail", 0) => Some(CoreExpr::Atom("false".to_string())),
        _ => None,
    }
}

#[cfg(test)]
#[path = "remote_calls_test.rs"]
mod tests;
