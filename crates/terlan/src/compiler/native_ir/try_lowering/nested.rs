//! Give nested protected expressions the same two exits as a function body.
//! The enclosing expression resumes through ordinary typed call composition.

use std::sync::Arc;

use super::super::{
    application::dynamic_targets::walk_expressions,
    dynamic_return::{callable_results, visible_results},
    expression::free_variable_analysis::lexical_captures,
    structured_case::{core_expr_type, rebind_pattern},
    NativeFunctionCoreTypes, VariableTypes,
};
use crate::terlan_typeck::{
    visit_core_expr_children_mut, CoreCaseClause, CoreExpr, CoreFunction, CoreModule, CoreParam,
    CoreType,
};

pub(in crate::compiler::native_ir) fn outline_nested(cores: &mut [CoreModule]) {
    // Avoid constructing an application-wide signature table for programs
    // without nested protection.
    let mut results = None;
    for i in 0..cores.len() {
        let indices: Vec<_> = cores[i]
            .functions
            .iter()
            .enumerate()
            .filter_map(|(index, function)| needs_wrapper(function).then_some(index))
            .collect();
        if indices.is_empty() {
            continue;
        }
        let results =
            results.get_or_insert_with(|| callable_results(cores, |f| f.core_return_type.clone()));
        let core = &mut cores[i];
        let mut visible = visible_results(core, results);
        let mut generated = Vec::new();
        for index in indices {
            let function = &mut core.functions[index];
            let owner = function.clone();
            let locals = owner
                .params
                .iter()
                .filter_map(|p| Some((p.name.clone(), p.core_ty.clone()?)))
                .collect();
            let mut pass = Outline {
                owner: &owner,
                visible: &mut visible,
                generated: &mut generated,
            };
            if let Some(value) = &mut function.clauses[0].body.core_expr {
                pass.walk(value, &locals, true);
            }
        }
        core.functions.extend(generated);
    }
}

fn needs_wrapper(function: &CoreFunction) -> bool {
    let [clause] = function.clauses.as_slice() else {
        return false;
    };
    let Some(body) = &clause.body.core_expr else {
        return false;
    };
    let mut nested = false;
    walk_expressions(body, &mut |value| {
        nested |= matches!(value, CoreExpr::Try { .. }) && !std::ptr::eq(body, value);
    });
    nested
}

struct Outline<'a> {
    owner: &'a CoreFunction,
    visible: &'a mut NativeFunctionCoreTypes,
    generated: &'a mut Vec<CoreFunction>,
}

impl Outline<'_> {
    fn walk(&mut self, value: &mut CoreExpr, scope: &VariableTypes, root: bool) {
        match value {
            CoreExpr::Let { bindings, body } => {
                let mut local = scope.clone();
                for binding in bindings {
                    self.walk(&mut binding.value, &local, false);
                    let ty = core_expr_type(&binding.value, &local, self.visible);
                    rebind_pattern(&mut local, &binding.pattern, ty);
                }
                self.walk(body, &local, false);
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.walk(scrutinee, scope, false);
                self.arms(
                    clauses,
                    core_expr_type(scrutinee, scope, self.visible),
                    scope,
                );
            }
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let mut local = scope.clone();
                for (i, pattern) in params.iter().enumerate() {
                    rebind_pattern(
                        &mut local,
                        pattern,
                        parameter_types.get(i).cloned().flatten(),
                    );
                }
                self.walk(body, &local, false);
            }
            CoreExpr::Try {
                body,
                of_clauses,
                catch_clauses,
                after_clause,
            } => {
                self.walk(body, scope, false);
                self.arms(of_clauses, core_expr_type(body, scope, self.visible), scope);
                self.arms(catch_clauses, Some(CoreType::Int), scope);
                if let Some(cleanup) = after_clause {
                    self.walk(&mut cleanup.trigger, scope, false);
                    self.walk(&mut cleanup.body, scope, false);
                }
                if !root {
                    self.extract(value, scope);
                }
            }
            _ => visit_core_expr_children_mut(value, &mut |child| self.walk(child, scope, false)),
        }
    }

    fn arms(
        &mut self,
        clauses: &mut [CoreCaseClause],
        ty: Option<CoreType>,
        scope: &VariableTypes,
    ) {
        for clause in clauses {
            let mut local = scope.clone();
            rebind_pattern(&mut local, &clause.pattern, ty.clone());
            if let Some(guard) = &mut clause.guard {
                self.walk(guard, &local, false);
            }
            self.walk(&mut clause.body, &local, false);
        }
    }

    fn extract(&mut self, value: &mut CoreExpr, scope: &VariableTypes) {
        // Unresolved joins stay visible to admission. Inventing a Dynamic
        // result here would change both the return ABI and the root map.
        let Some(result) = core_expr_type(value, scope, self.visible) else {
            return;
        };
        let captures = lexical_captures(value, &scope.keys().cloned().collect());
        let mut function = self.owner.clone();
        function.name = format!(
            "$try_nested_{}_{}_{}",
            self.generated.len(),
            self.owner.name,
            self.owner.arity
        );
        function.params = captures
            .into_iter()
            .map(|name| {
                let ty = scope[&name].clone();
                CoreParam {
                    name,
                    ty: ty.contract_text(),
                    core_ty: Some(ty),
                }
            })
            .collect();
        function.return_type = result.contract_text();
        function.core_return_type = Some(result.clone());
        self.visible.insert(
            (function.name.clone(), function.params.len()),
            Arc::new(result),
        );
        *value = super::regions::emit(
            function,
            value.clone(),
            "native-try-wrapper",
            self.generated,
        );
    }
}
