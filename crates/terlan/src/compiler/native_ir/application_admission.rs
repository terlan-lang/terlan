//! Closed-world admission checks for direct-AOT application images.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreImportKind, CoreModule};

use super::{
    constructors::ApplicationLayouts, native_return_type, native_type,
    scalar_replacement::scalar_replace_fixed_aggregates, NativeExpr, NativeModule, NativeType,
};

#[path = "application/admission_diagnostics.rs"]
mod admission_diagnostics;

/// One function visible while resolving an application call.
#[derive(Clone, Copy)]
struct Provider<'a> {
    /// Module that owns the function.
    module: &'a str,
    /// Checked CoreIR function declaration.
    function: &'a CoreFunction,
}

/// Native call shape used to compare independently imported declarations.
#[derive(Debug, Eq, PartialEq)]
struct FunctionAbi {
    /// Ordered native parameter representations.
    params: Vec<Option<NativeType>>,
    /// Native result representation.
    result: Option<NativeType>,
}

/// Rejects ambiguous unqualified imports before typed normalization can choose
/// one provider and erase evidence of the conflicting source-level ABI.
pub(super) fn reject_ambiguous_source_import_calls(cores: &[CoreModule]) -> Result<(), String> {
    let index = AdmissionIndex::new(cores);
    for caller in cores {
        for function in &caller.functions {
            for clause in &function.clauses {
                for expression in clause
                    .guard
                    .as_ref()
                    .and_then(|guard| guard.core_expr.as_ref())
                    .into_iter()
                    .chain(clause.body.core_expr.iter())
                {
                    let mut conflict = None;
                    super::expression::free_variable_analysis::visit_free_calls(
                        function,
                        clause,
                        expression,
                        |name, arity| {
                            if conflict.is_none() {
                                conflict = conflicting_call_diagnostic(name, arity, caller, &index);
                            }
                        },
                    );
                    if let Some(conflict) = conflict {
                        return Err(conflict);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Validate call closure and scalar eligibility with one normalization per clause.
/// Preserve the first eligibility failure until every ABI and call has been checked.
pub(super) fn validate_core_application(
    cores: &[CoreModule],
    constructor_layouts: &ApplicationLayouts,
) -> Result<(), String> {
    reject_duplicate_modules(cores)?;
    let providers = AdmissionIndex::new(cores);
    let mut unsupported = None;
    for core in cores {
        reject_duplicate_functions(core)?;
        for function in &core.functions {
            if function.arity != function.params.len() {
                return Err(format!(
                    "error[native_ir.function_abi]: `{}.{}/{}` declares {} parameters",
                    core.module,
                    function.name,
                    function.arity,
                    function.params.len()
                ));
            }
            let layouts = constructor_layouts.get(&core.module).ok_or_else(|| {
                format!(
                    "error[native_ir.application_layout]: module `{}` has no constructor layout inventory",
                    core.module
                )
            })?;
            let source = function
                .source
                .as_ref()
                .map_or(&core.module, |source| &source.module);
            let mut first = None;
            for (index, clause) in function.clauses.iter().enumerate() {
                if let Some(body) = &clause.body.core_expr {
                    let body = scalar_replace_fixed_aggregates(body, layouts);
                    validate_expr_calls(&body, core, &providers, source)?;
                    if index == 0 {
                        first = Some(body);
                    }
                }
            }
            if unsupported.is_none() {
                unsupported = admission_diagnostics::candidate_admission_gap(function, layouts, first.as_ref())
                    .map(|admission| format!(
                        "error[native_ir.unsupported_application_function]: `{}.{}/{}` cannot be lowered into the native application image ({admission}); runtime CoreIR interpretation has been removed",
                        core.module, function.name, function.arity,
                    ));
            }
        }
    }
    unsupported.map_or(Ok(()), Err)
}

/// Rejects duplicate module identities that would otherwise be silently
/// collapsed by deterministic application ordering.
fn reject_duplicate_modules(cores: &[CoreModule]) -> Result<(), String> {
    let mut modules = HashSet::new();
    for core in cores {
        if !modules.insert(core.module.as_str()) {
            return Err(duplicate_module_diagnostic(&core.module));
        }
    }
    Ok(())
}

/// Returns the canonical diagnostic for a repeated application module identity.
pub(super) fn duplicate_module_diagnostic(module: &str) -> String {
    format!("error[native_ir.duplicate_module]: application contains duplicate module `{module}`")
}

/// Rejects duplicate local function identities before resolver construction.
fn reject_duplicate_functions(core: &CoreModule) -> Result<(), String> {
    let mut functions = HashSet::new();
    for function in &core.functions {
        if !functions.insert((function.name.as_str(), function.arity)) {
            return Err(format!(
                "error[native_ir.function_identity]: duplicate function `{}.{}/{}`",
                core.module, function.name, function.arity
            ));
        }
    }
    Ok(())
}

/// Validates all ordinary calls and references through the shared exhaustive walker.
fn validate_expr_calls(
    expr: &CoreExpr,
    caller: &CoreModule,
    index: &AdmissionIndex<'_>,
    source_module: &str,
) -> Result<(), String> {
    let mut result = Ok(());
    super::application::dynamic_targets::walk_expressions(expr, &mut |expression| {
        if result.is_err() {
            return;
        }
        result = match expression {
            CoreExpr::Call { function, args, .. } => {
                validate_call(function, args.len(), caller, index, source_module)
            }
            CoreExpr::RemoteFunRef {
                module,
                function,
                arity,
            } => validate_call(
                &format!("{module}.{function}"),
                *arity,
                caller,
                index,
                source_module,
            ),
            _ => Ok(()),
        };
    });
    result
}

/// Resolves one call and rejects missing or conflicting providers.
fn validate_call(
    name: &str,
    arity: usize,
    caller: &CoreModule,
    index: &AdmissionIndex<'_>,
    source_module: &str,
) -> Result<(), String> {
    let mut providers = index.providers(name, arity, caller);
    // A specialized body retains its checked declaration's private authority.
    // Only fully qualified calls into that original module receive this access;
    // ordinary callers and unqualified import lookup keep public visibility.
    if providers.is_empty() && source_module != caller.module {
        if let Some(local) = name
            .strip_prefix(source_module)
            .and_then(|name| name.strip_prefix('.'))
        {
            providers.extend(
                index
                    .named(local, arity)
                    .filter(|p| p.module == source_module),
            );
        }
    }
    match providers.as_slice() {
        [] => Err(format!(
            "error[native_ir.unresolved_call]: `{}.{name}/{arity}` has no function in the native application closure",
            caller.module
        )),
        [_] => Ok(()),
        [_, ..] => Err(conflicting_call_diagnostic_from_providers(
            name,
            arity,
            caller,
            &providers,
        )),
    }
}

/// Returns the canonical conflict diagnostic when a call has multiple visible
/// providers, preserving ABI incompatibility separately from plain ambiguity.
fn conflicting_call_diagnostic(
    name: &str,
    arity: usize,
    caller: &CoreModule,
    index: &AdmissionIndex<'_>,
) -> Option<String> {
    let providers = index.providers(name, arity, caller);
    // A single module may own several typed overloads. Their identities are
    // resolved by overload normalization, and exact duplicates remain subject
    // to final application admission. Only different source modules are an
    // import ambiguity at this early stage.
    providers
        .first()
        .is_some_and(|first| {
            providers
                .iter()
                .any(|provider| provider.module != first.module)
        })
        .then(|| conflicting_call_diagnostic_from_providers(name, arity, caller, &providers))
}

fn conflicting_call_diagnostic_from_providers(
    name: &str,
    arity: usize,
    caller: &CoreModule,
    providers: &[Provider<'_>],
) -> String {
    let first_abi = function_abi(providers[0].function);
    let incompatible = providers[1..]
        .iter()
        .any(|provider| function_abi(provider.function) != first_abi);
    let mut identities = providers
        .iter()
        .map(|provider| format!("{}.{name}/{arity}", provider.module))
        .collect::<Vec<_>>();
    identities.sort();
    let code = if incompatible {
        "native_ir.import_abi"
    } else {
        "native_ir.ambiguous_import"
    };
    format!(
        "error[{code}]: call `{name}/{arity}` in module `{}` resolves to {}",
        caller.module,
        identities.join(", ")
    )
}

/// Index one immutable CoreIR revision. Specialization changes both names
/// and visibility, so source and final admission each build their own index.
/// Preserve every overload until the appropriate phase has checked its ABI.
#[derive(Default)]
struct AdmissionIndex<'a> {
    named: HashMap<(&'a str, usize), Vec<Provider<'a>>>,
    qualified: HashMap<String, Vec<Provider<'a>>>,
}

impl<'a> AdmissionIndex<'a> {
    fn new(cores: &'a [CoreModule]) -> Self {
        let mut index = Self::default();
        for core in cores {
            for function in &core.functions {
                let provider = Provider {
                    module: &core.module,
                    function,
                };
                index
                    .named
                    .entry((&function.name, function.arity))
                    .or_default()
                    .push(provider);
                if function.public {
                    index
                        .qualified
                        .entry(format!("{}.{}", core.module, function.name))
                        .or_default()
                        .push(provider);
                }
            }
        }
        index
    }

    fn named<'b>(&'b self, name: &'b str, arity: usize) -> impl Iterator<Item = Provider<'a>> + 'b {
        self.named
            .get(&(name, arity))
            .into_iter()
            .flatten()
            .copied()
    }

    fn providers(&self, name: &str, arity: usize, caller: &CoreModule) -> Vec<Provider<'a>> {
        // Qualified captured calls into the caller retain local visibility.
        let local = name
            .strip_prefix(caller.module.as_str())
            .and_then(|suffix| suffix.strip_prefix('.'))
            .unwrap_or(name);
        if let Some(provider) = self.named(local, arity).find(|p| p.module == caller.module) {
            return vec![provider];
        }
        let public = self
            .qualified
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|p| p.function.arity == arity && p.module != caller.module);
        let imported = self.named(name, arity).filter(|p| {
            p.function.public
                && p.module != caller.module
                && caller.imports.iter().any(|import| {
                    import.kind == CoreImportKind::Module
                        && (import.module == p.module
                            || import
                                .module
                                .strip_prefix(p.module)
                                .and_then(|suffix| suffix.strip_prefix('.'))
                                == Some(name))
                })
        });
        public.chain(imported).collect()
    }
}

#[cfg(test)]
#[test]
fn admission_preserves_overload_abis_and_exact_selected_imports() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::lower_syntax_module_output_to_core;
    let core = |source: &str| {
        let syntax = parse_module_as_syntax_output(source).expect("admission source");
        let resolved = resolve_syntax_module_output(&syntax).module;
        lower_syntax_module_output_to_core(&syntax, &resolved)
    };
    let mut owner = core("module app.Owner. pub pick(x: Int): Int -> x.");
    let other = core("module app.Other. pub pick(x: Int): Int -> x.");
    let extra = core("module app.Owner. pub pick(x: Float): Float -> x.");
    owner.functions.extend(extra.functions);
    let mut caller = core("module app.User. pub run(): Int -> pick(1).");
    let import = |module: &str| crate::terlan_typeck::CoreImport {
        kind: CoreImportKind::Module,
        module: module.into(),
    };
    caller.imports.extend([
        import("app.Owner.pick"),
        import("app.Owner"),
        import("app.Other.pickMore"),
    ]);
    let mut cores = [caller, owner, other];
    reject_ambiguous_source_import_calls(&cores).expect("one overloaded provider");
    cores[0].imports.push(import("app.Other.pick"));
    let error =
        reject_ambiguous_source_import_calls(&cores).expect_err("different ABI among overloads");
    assert_eq!(error,"error[native_ir.import_abi]: call `pick/1` in module `app.User` resolves to app.Other.pick/1, app.Owner.pick/1, app.Owner.pick/1");
}

/// Projects a checked function declaration onto the direct-AOT ABI.
fn function_abi(function: &CoreFunction) -> FunctionAbi {
    FunctionAbi {
        params: function
            .params
            .iter()
            .map(|param| native_type(param.core_ty.as_ref(), &param.ty))
            .collect(),
        result: native_return_type(function),
    }
}

/// Rejects duplicate or dangling continuation identities in the fully lowered
/// application before an object file can be emitted.
pub(super) fn validate_continuation_graph(modules: &[NativeModule]) -> Result<(), String> {
    let mut owners = HashMap::new();
    for module in modules {
        for continuation in &module.continuations {
            if continuation.id == 0
                || owners
                    .insert(continuation.id, module.name.as_str())
                    .is_some()
            {
                return Err(format!(
                    "error[native_ir.continuation_graph]: continuation identity {} is ambiguous",
                    continuation.id
                ));
            }
        }
    }
    for module in modules {
        for function in &module.functions {
            validate_continuation_references(&function.body, &owners, &module.name).map_err(
                |error| {
                    format!(
                        "{error}; referenced by `{}.{}/{}`",
                        function.source_module, function.source_function, function.source_arity
                    )
                },
            )?;
        }
        for continuation in &module.continuations {
            validate_continuation_references(&continuation.body, &owners, &module.name).map_err(
                |error| format!("{error}; referenced by continuation {}", continuation.id),
            )?;
        }
    }
    Ok(())
}

/// Walks one NativeIR expression and verifies all resume identities.
fn validate_continuation_references(
    expr: &NativeExpr,
    owners: &HashMap<u64, &str>,
    module: &str,
) -> Result<(), String> {
    match expr {
        NativeExpr::Construct { fields, .. }
        | NativeExpr::ManagedOperation { args: fields, .. }
        | NativeExpr::MakeClosure {
            captures: fields, ..
        }
        | NativeExpr::Call { args: fields, .. }
        | NativeExpr::TailCall { args: fields, .. } => {
            validate_native_sequence(fields, owners, module)
        }
        NativeExpr::InvokeClosure { callee, args, .. } => {
            validate_continuation_references(callee, owners, module)?;
            validate_native_sequence(args, owners, module)
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            resumes,
            completion_continuation_id,
            values,
            ..
        } => {
            validate_continuation_references(callee, owners, module)?;
            for resume in resumes {
                require_continuation(resume.callee_continuation_id, owners, module)?;
                require_continuation(resume.continuation_id, owners, module)?;
            }
            require_continuation(*completion_continuation_id, owners, module)?;
            validate_native_sequence(args, owners, module)?;
            validate_native_sequence(values, owners, module)
        }
        NativeExpr::CallThen {
            failure,
            args,
            resumes,
            completion_continuation_id,
            values,
            ..
        } => {
            for resume in resumes {
                require_continuation(resume.callee_continuation_id, owners, module)?;
                require_continuation(resume.continuation_id, owners, module)?;
            }
            require_continuation(*completion_continuation_id, owners, module)?;
            if let Some(exit) = failure {
                require_continuation(exit.id, owners, module)?;
            }
            validate_native_sequence(args, owners, module)?;
            validate_native_sequence(values, owners, module)
        }
        NativeExpr::ContinuationTailCall {
            continuation_id,
            args,
        } => {
            require_continuation(*continuation_id, owners, module)?;
            validate_native_sequence(args, owners, module)
        }
        NativeExpr::Neg(operand)
        | NativeExpr::FloatNeg(operand)
        | NativeExpr::FloatFloor(operand)
        | NativeExpr::FloatCeil(operand)
        | NativeExpr::Reraise(operand)
        | NativeExpr::IntToFloat(operand)
        | NativeExpr::Not(operand) => validate_continuation_references(operand, owners, module),
        NativeExpr::Binary { left, right, .. } => {
            validate_continuation_references(left, owners, module)?;
            validate_continuation_references(right, owners, module)
        }
        NativeExpr::Let { bindings, body } => {
            validate_native_sequence(bindings, owners, module)?;
            validate_continuation_references(body, owners, module)
        }
        NativeExpr::If { clauses } => {
            for (condition, body) in clauses {
                validate_continuation_references(condition, owners, module)?;
                validate_continuation_references(body, owners, module)?;
            }
            Ok(())
        }
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            validate_continuation_references(protected, owners, module)?;
            validate_continuation_references(success, owners, module)?;
            validate_continuation_references(failure, owners, module)?;
            validate_native_sequence(cleanup, owners, module)
        }
        NativeExpr::Suspend {
            arguments,
            continuation_id,
            values,
            ..
        } => {
            require_continuation(*continuation_id, owners, module)?;
            validate_native_sequence(arguments, owners, module)?;
            validate_native_sequence(values, owners, module)
        }
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => Ok(()),
    }
}

/// Validates every expression in one NativeIR sequence.
fn validate_native_sequence(
    expressions: &[NativeExpr],
    owners: &HashMap<u64, &str>,
    module: &str,
) -> Result<(), String> {
    for expression in expressions {
        validate_continuation_references(expression, owners, module)?;
    }
    Ok(())
}

/// Requires one resume identity to exist in the closed application graph.
fn require_continuation(
    identity: u64,
    owners: &HashMap<u64, &str>,
    module: &str,
) -> Result<(), String> {
    if owners.contains_key(&identity) {
        Ok(())
    } else {
        Err(format!(
            "error[native_ir.continuation_graph]: module `{module}` references missing continuation {identity}"
        ))
    }
}
