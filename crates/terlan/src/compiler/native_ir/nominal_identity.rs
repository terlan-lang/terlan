//! Application-wide qualification of nominal CoreIR identities.
//!
//! The source typechecker deliberately retains short names for declarations
//! owned by the current module. Native image metadata cannot do that: managed
//! semantic IDs live application-wide and must not alias two modules that both
//! declare (for example) `State`.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{
    CoreExpr, CoreImportKind, CoreIntrinsicId, CoreModule, CorePattern, CoreType, CoreVisibility,
};

struct NominalScope<'a> {
    module: &'a str,
    local: &'a HashSet<String>,
    imported: &'a HashMap<String, String>,
    parameters: &'a [String],
}

fn nominal_declarations(core: &CoreModule, public_only: bool) -> HashSet<String> {
    core.types
        .iter()
        .filter(|declaration| {
            (!public_only || declaration.visibility != CoreVisibility::Private)
                && (matches!(declaration.core_body, Some(CoreType::Struct { .. }))
                    || matches!(declaration.visibility, CoreVisibility::Opaque))
        })
        .map(|declaration| declaration.name.clone())
        .collect()
}

/// Qualifies local and uniquely imported nominal types before application AOT.
///
/// CoreIR intentionally stores only module-level import facts, so qualification
/// admits an imported short name only when exactly one visible provider exports
/// that nominal declaration. Ambiguous names remain unresolved and are rejected
/// by the ordinary native type admission path instead of acquiring an arbitrary
/// application-wide semantic identity.
pub(crate) fn qualify_application_nominal_types(cores: &mut [CoreModule]) {
    let providers = cores
        .iter()
        .map(|core| (core.module.clone(), nominal_declarations(core, true)))
        .collect::<Vec<_>>();
    let declared = providers
        .iter()
        .flat_map(|(module, names)| names.iter().map(move |name| format!("{module}.{name}")))
        .collect::<HashSet<_>>();
    let imported = cores
        .iter()
        .map(|core| {
            let mut candidates = HashMap::<String, HashSet<String>>::new();
            for import in core.imports.iter().filter(|import| {
                matches!(
                    import.kind,
                    CoreImportKind::Module | CoreImportKind::TypeModule
                )
            }) {
                for (provider, declarations) in &providers {
                    for declaration in declarations {
                        if import.module == *provider
                            || import.module == format!("{provider}.{declaration}")
                        {
                            let module_name = provider.rsplit('.').next().expect("module name");
                            let mut names =
                                vec![declaration.clone(), format!("{module_name}.{declaration}")];
                            if module_name == declaration {
                                names.push(provider.clone());
                            }
                            for name in names {
                                candidates
                                    .entry(name)
                                    .or_default()
                                    .insert(format!("{provider}.{declaration}"));
                            }
                        }
                    }
                }
            }
            // Fully qualified references may use a module's default nominal
            // without an import. Preserve an exact declaration if a parent
            // module owns that same qualified name.
            for (provider, declarations) in &providers {
                let primary = provider.rsplit('.').next().expect("module name");
                if declarations.contains(primary) && !declared.contains(provider) {
                    candidates
                        .entry(provider.clone())
                        .or_default()
                        .insert(format!("{provider}.{primary}"));
                }
            }
            // Imports describe entire modules, including implicit script
            // imports. Leave local aliases available for expansion even
            // when a provider exports a nominal with the same short name.
            for declaration in &core.types {
                candidates.remove(&declaration.name);
            }
            candidates
                .into_iter()
                .filter_map(|(name, candidates)| {
                    (candidates.len() == 1)
                        .then(|| (name, candidates.into_iter().next().expect("one candidate")))
                })
                .collect::<HashMap<_, _>>()
        })
        .collect::<Vec<_>>();
    for (core, imported) in cores.iter_mut().zip(&imported) {
        qualify_nominal_types(core, imported);
    }
}

/// Qualifies every checked reference to a struct owned by this module.
#[cfg(test)]
pub(super) fn qualify_local_nominal_types(core: &mut CoreModule) {
    qualify_nominal_types(core, &HashMap::new());
}

fn qualify_nominal_types(core: &mut CoreModule, imported: &HashMap<String, String>) {
    let local = nominal_declarations(core, false);
    let module = core.module.clone();
    let scope = NominalScope {
        module: &module,
        local: &local,
        imported,
        parameters: &[],
    };
    for declaration in &mut core.types {
        let parameters = declaration.parameter_names();
        let scope = NominalScope {
            parameters: &parameters,
            ..scope
        };
        if let Some(body) = &mut declaration.core_body {
            qualify_type(body, &scope);
        }
    }
    for declaration in &mut core.constructors {
        let parameters = declaration
            .implementation
            .as_ref()
            .map(|implementation| implementation.generic_params.as_slice())
            .unwrap_or_default();
        let scope = NominalScope {
            parameters,
            ..scope
        };
        declaration
            .params
            .iter_mut()
            .filter_map(|parameter| parameter.core_ty.as_mut())
            .for_each(|ty| qualify_type(ty, &scope));
        if let Some(parameter) = &mut declaration.vararg {
            if let Some(ty) = &mut parameter.core_ty {
                qualify_type(ty, &scope);
            }
        }
        if let Some(ty) = &mut declaration.core_return_type {
            qualify_type(ty, &scope);
        }
    }
    for function in &mut core.functions {
        let parameters = function.generic_parameter_names();
        let scope = NominalScope {
            parameters: &parameters,
            ..scope
        };
        for bound in &mut function.generic_bounds {
            qualify_type(bound, &scope);
        }
        function
            .params
            .iter_mut()
            .filter_map(|parameter| parameter.core_ty.as_mut())
            .for_each(|ty| qualify_type(ty, &scope));
        if let Some(ty) = &mut function.core_return_type {
            qualify_type(ty, &scope);
        }
        for clause in &mut function.clauses {
            for pattern in clause.core_patterns.iter_mut().flatten() {
                qualify_pattern(pattern, &scope);
            }
            if let Some(guard) = clause
                .guard
                .as_mut()
                .and_then(|guard| guard.core_expr.as_mut())
            {
                qualify_expr(guard, &scope);
            }
            if let Some(body) = &mut clause.body.core_expr {
                qualify_expr(body, &scope);
            }
        }
    }
}

fn qualify_name(name: &mut String, scope: &NominalScope<'_>) {
    if !name.contains('.') && scope.local.contains(name) {
        *name = format!("{}.{}", scope.module, name);
    } else if name == scope.module
        && scope
            .module
            .rsplit('.')
            .next()
            .is_some_and(|local| scope.local.contains(local))
    {
        let local = scope.module.rsplit('.').next().expect("module name");
        *name = format!("{}.{}", scope.module, local);
    } else if let Some(canonical) = scope.imported.get(name) {
        *name = canonical.clone();
    }
    // Compiler-owned collections have one established ABI spelling, whether
    // their opaque declaration is loaded or only an intrinsic refers to them.
    // User-defined types with the same suffix retain their qualified identity.
    match name.as_str() {
        "std.collections.Map.Map" => *name = "Map".to_string(),
        "std.collections.Set.Set" => *name = "Set".to_string(),
        _ => {}
    }
}

fn qualify_type(ty: &mut CoreType, scope: &NominalScope<'_>) {
    // Lexical parameters shadow short type names only in type positions.
    // Qualified references and constructor identities keep their provider.
    ty.visit_names_mut(&mut |name| {
        if !scope.parameters.contains(name) {
            qualify_name(name, scope);
        }
    });
}

fn qualify_intrinsic_id(id: &mut CoreIntrinsicId, scope: &NominalScope<'_>) {
    match id {
        CoreIntrinsicId::VmProcessSendMessage(ty)
        | CoreIntrinsicId::VmProcessReceiveMessage(ty)
        | CoreIntrinsicId::VmProcessSpawn(ty)
        | CoreIntrinsicId::VmProcessSpawnDetached(ty)
        | CoreIntrinsicId::VmProcessEntry(ty)
        | CoreIntrinsicId::VmProcessCurrent(ty)
        | CoreIntrinsicId::VmProcessLink(ty)
        | CoreIntrinsicId::VmProcessUnlink(ty)
        | CoreIntrinsicId::VmProcessMonitor(ty)
        | CoreIntrinsicId::VmProcessDemonitor(ty)
        | CoreIntrinsicId::VmProcessAcquireResource(ty)
        | CoreIntrinsicId::VmProcessReleaseResource(ty)
        | CoreIntrinsicId::VmProcessCancel(ty)
        | CoreIntrinsicId::MemoryLayoutOf(ty)
        | CoreIntrinsicId::MemoryShallowSize(ty)
        | CoreIntrinsicId::MemoryRetainedSize(ty)
        | CoreIntrinsicId::ErasedValueIs(ty) => qualify_type(ty, scope),
        CoreIntrinsicId::NativeOperation {
            parameter_types, ..
        } => parameter_types
            .iter_mut()
            .for_each(|ty| qualify_type(ty, scope)),
        CoreIntrinsicId::Primitive(_)
        | CoreIntrinsicId::Runtime(_)
        | CoreIntrinsicId::VmEffectFail => {}
    }
}

fn qualify_expr(expr: &mut CoreExpr, scope: &NominalScope<'_>) {
    match expr {
        CoreExpr::Tuple(values) | CoreExpr::List(values) | CoreExpr::Array(values) => values
            .iter_mut()
            .for_each(|value| qualify_expr(value, scope)),
        CoreExpr::ListCons { head, tail } => {
            qualify_expr(head, scope);
            qualify_expr(tail, scope);
        }
        CoreExpr::Index { base, index } => {
            qualify_expr(base, scope);
            qualify_expr(index, scope);
        }
        CoreExpr::ListComprehension {
            expr,
            generators,
            guards,
            ..
        } => {
            qualify_expr(expr, scope);
            generators.iter_mut().for_each(|item| {
                qualify_pattern(&mut item.pattern, scope);
                qualify_expr(&mut item.source, scope);
            });
            guards
                .iter_mut()
                .for_each(|guard| qualify_expr(guard, scope));
        }
        CoreExpr::Let { bindings, body } => {
            bindings.iter_mut().for_each(|item| {
                qualify_pattern(&mut item.pattern, scope);
                qualify_expr(&mut item.value, scope);
            });
            qualify_expr(body, scope);
        }
        CoreExpr::Map(fields) => fields
            .iter_mut()
            .for_each(|field| qualify_expr(&mut field.value, scope)),
        CoreExpr::RecordConstruct { name, fields }
        | CoreExpr::TemplateInstantiate { name, fields } => {
            qualify_name(name, scope);
            fields
                .iter_mut()
                .for_each(|field| qualify_expr(&mut field.value, scope))
        }
        CoreExpr::FieldAccess { base, .. } => qualify_expr(base, scope),
        CoreExpr::RecordAccess { base, name, .. } => {
            qualify_name(name, scope);
            qualify_expr(base, scope)
        }
        CoreExpr::RecordUpdate { base, name, fields } => {
            qualify_name(name, scope);
            qualify_expr(base, scope);
            fields
                .iter_mut()
                .for_each(|field| qualify_expr(&mut field.value, scope));
        }
        CoreExpr::ConstructorChain {
            type_args,
            base,
            base_constructor_identity,
            args,
            record,
        } => {
            qualify_name(base, scope);
            type_args.iter_mut().for_each(|ty| qualify_type(ty, scope));
            if let Some(identity) = base_constructor_identity {
                qualify_name(identity, scope);
            }
            args.iter_mut()
                .for_each(|argument| qualify_expr(argument, scope));
            qualify_expr(record, scope);
        }
        CoreExpr::RemoteCall {
            type_args, args, ..
        }
        | CoreExpr::Call {
            type_args, args, ..
        }
        | CoreExpr::ConstructorCall {
            type_args, args, ..
        } => {
            type_args.iter_mut().for_each(|ty| qualify_type(ty, scope));
            args.iter_mut()
                .for_each(|argument| qualify_expr(argument, scope));
        }
        CoreExpr::MutableReceiverCall { receiver, args, .. } => {
            qualify_expr(receiver, scope);
            args.iter_mut()
                .for_each(|argument| qualify_expr(argument, scope));
        }
        CoreExpr::FunctionCall { callee, args } => {
            qualify_expr(callee, scope);
            args.iter_mut()
                .for_each(|argument| qualify_expr(argument, scope));
        }
        CoreExpr::Cast { expr, target_type } => {
            qualify_expr(expr, scope);
            qualify_type(target_type, scope);
        }
        CoreExpr::Intrinsic(call) => {
            qualify_intrinsic_id(&mut call.id, scope);
            qualify_type(&mut call.return_type, scope);
            call.args
                .iter_mut()
                .for_each(|argument| qualify_expr(argument, scope));
        }
        CoreExpr::SqlQuery { parameters, .. } => parameters
            .iter_mut()
            .for_each(|parameter| qualify_expr(parameter, scope)),
        CoreExpr::Case { scrutinee, clauses } => {
            qualify_expr(scrutinee, scope);
            for clause in clauses {
                qualify_pattern(&mut clause.pattern, scope);
                if let Some(guard) = &mut clause.guard {
                    qualify_expr(guard, scope);
                }
                qualify_expr(&mut clause.body, scope);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            after_clause,
        } => {
            qualify_expr(body, scope);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                qualify_pattern(&mut clause.pattern, scope);
                if let Some(guard) = &mut clause.guard {
                    qualify_expr(guard, scope);
                }
                qualify_expr(&mut clause.body, scope);
            }
            if let Some(after) = after_clause {
                qualify_expr(&mut after.trigger, scope);
                qualify_expr(&mut after.body, scope);
            }
        }
        CoreExpr::If { clauses } => {
            for clause in clauses {
                qualify_expr(&mut clause.condition, scope);
                qualify_expr(&mut clause.body, scope);
            }
        }
        CoreExpr::Lam {
            parameter_types,
            body,
            ..
        } => {
            parameter_types
                .iter_mut()
                .flatten()
                .for_each(|ty| qualify_type(ty, scope));
            qualify_expr(body, scope);
        }
        CoreExpr::UnaryOp { operand, .. } => qualify_expr(operand, scope),
        CoreExpr::BinaryOp { left, right, .. } => {
            qualify_expr(left, scope);
            qualify_expr(right, scope);
        }
        CoreExpr::Int(_)
        | CoreExpr::Float(_)
        | CoreExpr::Binary(_)
        | CoreExpr::Atom(_)
        | CoreExpr::Var(_)
        | CoreExpr::RemoteFunRef { .. } => {}
    }
}

fn qualify_pattern(pattern: &mut CorePattern, scope: &NominalScope<'_>) {
    match pattern {
        CorePattern::Record { name, fields } => {
            qualify_name(name, scope);
            fields
                .iter_mut()
                .for_each(|field| qualify_pattern(&mut field.value, scope));
        }
        CorePattern::Constructor {
            name,
            constructor_identity,
            args,
        } => {
            qualify_name(name, scope);
            if let Some(identity) = constructor_identity {
                qualify_name(identity, scope);
            }
            args.iter_mut().for_each(|arg| qualify_pattern(arg, scope));
        }
        CorePattern::Tuple(items) | CorePattern::List(items) => {
            items
                .iter_mut()
                .for_each(|item| qualify_pattern(item, scope));
        }
        CorePattern::Alias { pattern, .. } => qualify_pattern(pattern, scope),
        CorePattern::ListCons { head, tail } => {
            qualify_pattern(head, scope);
            qualify_pattern(tail, scope);
        }
        CorePattern::Map(fields) => {
            fields
                .iter_mut()
                .for_each(|field| qualify_pattern(&mut field.value, scope));
        }
        CorePattern::Wildcard
        | CorePattern::Var(_)
        | CorePattern::Int(_)
        | CorePattern::Float(_)
        | CorePattern::String(_)
        | CorePattern::StringPattern(_)
        | CorePattern::Atom(_)
        | CorePattern::BinaryLayout { .. } => {}
    }
}

#[cfg(test)]
#[path = "nominal_identity_test.rs"]
mod tests;
