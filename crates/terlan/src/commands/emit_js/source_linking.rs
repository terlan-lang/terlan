//! Links reachable source bodies before JavaScript emission, without API substitutions.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use crate::compiler::native_ir::{
    lower_atom_alias_values, prune_application_to_function_roots, resolve_selected_imports,
    resolve_typed_source_calls,
};
use crate::terlan_typeck::{visit_core_expr_mut, CoreExpr, CoreModule};

#[path = "source_linking_error.rs"]
mod error;
use error::SourceLinkError;

#[cfg(test)]
pub(super) fn link_libraries(
    root: &CoreModule,
    source_path: &Path,
) -> Result<CoreModule, SourceLinkError> {
    JsLinker::new(
        crate::validation::target_profile::TargetProfile::JsShared,
        None,
    )
    .link(root, source_path)
}

/// One directory build has one profile, registry and interface directory.
/// Only unlinked provider cores are shared. Each root still performs its own
/// import resolution, specialization and reachability analysis.
pub(crate) struct JsLinker<'a> {
    profile: crate::validation::target_profile::TargetProfile,
    cache_dir: Option<&'a Path>,
    summaries: crate::formal_pipeline::LinkInterfaces,
    bindings: BTreeMap<std::path::PathBuf, (String, CoreModule)>,
    source_bytes: usize,
}

impl<'a> JsLinker<'a> {
    pub(crate) fn new(
        profile: crate::validation::target_profile::TargetProfile,
        cache_dir: Option<&'a Path>,
    ) -> Self {
        Self {
            profile,
            cache_dir,
            summaries: crate::formal_pipeline::LinkInterfaces::project_roots(),
            bindings: BTreeMap::new(),
            source_bytes: 0,
        }
    }

    fn provider(&mut self, module: &str, path: &Path) -> Result<CoreModule, SourceLinkError> {
        let source = std::fs::read_to_string(path).map_err(|source| SourceLinkError::Read {
            path: path.to_owned(),
            source,
        })?;
        if let Some((original, core)) = self.bindings.get(path) {
            if core.module == module && *original == source {
                return Ok(core.clone());
            }
            self.source_bytes -= original.len();
            self.bindings.remove(path);
        }
        let mut compiled = crate::formal_pipeline::compile_syntax_module_with_interface_graph(
            &path.to_string_lossy(),
            &source,
            crate::DiagnosticFormat::default(),
            crate::formal_pipeline::InterfaceInputs::linked(self.cache_dir, &mut self.summaries),
            crate::validation::native_policy::NativePolicy::default(),
            self.profile,
            Default::default(),
        )
        .map_err(|_| SourceLinkError::Compile {
            module: module.to_owned(),
        })?;
        if compiled.core.module != module {
            return Err(SourceLinkError::ModuleMismatch {
                expected: module.to_owned(),
                actual: compiled.core.module,
            });
        }
        super::js_bindings::materialize(&mut compiled.core);
        // Keep handwritten application bodies out of the binding cache.
        if super::js_bindings::is_binding_module(module)
            && self.source_bytes + source.len() <= 16 * 1024 * 1024
            && self.bindings.len() < 4096
        {
            self.source_bytes += source.len();
            self.bindings
                .insert(path.to_owned(), (source, compiled.core.clone()));
        }
        Ok(compiled.core)
    }

    pub(super) fn link(
        &mut self,
        root: &CoreModule,
        source_path: &Path,
    ) -> Result<CoreModule, SourceLinkError> {
        let mut lookup = crate::commands::source_libraries::SourceLookup::new(source_path);
        let mut cores = vec![root.clone()];
        super::js_bindings::materialize(&mut cores[0]);
        let mut seen = BTreeSet::from([root.module.clone()]);
        let mut pending = root
            .imports
            .iter()
            .map(|import| import.module.clone())
            .collect::<VecDeque<_>>();
        while let Some(module) = pending.pop_front() {
            if !seen.insert(module.clone()) {
                continue;
            }
            let Some(path) = lookup.resolve(&module) else {
                continue;
            };
            let provider = self.provider(&module, &path)?;
            pending.extend(provider.imports.iter().map(|import| import.module.clone()));
            cores.push(provider);
        }
        self.summaries.report();
        link_cores(cores)
    }
}

fn link_cores(mut cores: Vec<CoreModule>) -> Result<CoreModule, SourceLinkError> {
    for core in &mut cores {
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                for summary in clause
                    .guard
                    .iter_mut()
                    .chain(std::iter::once(&mut clause.body))
                {
                    if let Some(expression) = &mut summary.core_expr {
                        visit_core_expr_mut(expression, &mut |expression| {
                            let (CoreExpr::Call { function, .. }
                            | CoreExpr::RemoteCall { function, .. }) = expression
                            else {
                                return;
                            };
                            if function.ends_with(']') {
                                if let Some(index) = function.find('[') {
                                    function.truncate(index);
                                }
                            }
                        });
                    }
                }
            }
        }
    }
    super::constructors::lower_tagged_tuples(&mut cores);
    crate::compiler::native_ir::qualify_application_nominal_types(&mut cores);
    let roots = cores[0]
        .functions
        .iter()
        .filter(|function| function.public)
        .map(|function| {
            (
                cores[0].module.clone(),
                function.name.clone(),
                function.arity,
            )
        })
        .collect::<Vec<_>>();
    resolve_selected_imports(&mut cores)?;
    lower_atom_alias_values(&mut cores);
    resolve_typed_source_calls(&mut cores)?;
    prune_application_to_function_roots(&mut cores, &roots)?;
    let root_name = cores[0].module.clone();
    let symbols = cores.iter().flat_map(|core| {
        let is_root = core.module == root_name;
        core.functions.iter().map(move |function| {
            let qualified = format!("{}.{}", core.module, function.name);
            let name = if is_root {
                function.name.replace('.', "$")
            } else {
                format!(
                    "$library${}${}",
                    qualified.replace('.', "$"),
                    function.arity
                )
            };
            ((qualified, function.arity), name)
        })
    });
    let mut names = BTreeMap::new();
    let mut emitted_names = BTreeSet::new();
    for (identity, name) in symbols {
        if names.contains_key(&identity) || !emitted_names.insert(name.clone()) {
            return Err(SourceLinkError::DuplicateSymbol {
                function: identity.0,
                arity: identity.1,
            });
        }
        names.insert(identity, name);
    }
    for core in &mut cores {
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                for summary in clause
                    .guard
                    .iter_mut()
                    .chain(std::iter::once(&mut clause.body))
                {
                    if let Some(expr) = &mut summary.core_expr {
                        visit_core_expr_mut(expr, &mut |expr| match expr {
                            CoreExpr::RemoteCall {
                                module,
                                function,
                                args,
                                type_args,
                            } => {
                                if let Some(name) =
                                    names.get(&(format!("{module}.{function}"), args.len()))
                                {
                                    *expr = CoreExpr::Call {
                                        function: name.clone(),
                                        args: std::mem::take(args),
                                        type_args: std::mem::take(type_args),
                                    };
                                }
                            }
                            CoreExpr::Call { function, args, .. } => {
                                let local = (format!("{}.{}", core.module, function), args.len());
                                if let Some(name) = names
                                    .get(&local)
                                    .or_else(|| names.get(&(function.clone(), args.len())))
                                {
                                    *function = name.clone();
                                }
                            }
                            CoreExpr::RemoteFunRef {
                                module,
                                function,
                                arity,
                            } => {
                                if let Some(name) =
                                    names.get(&(format!("{module}.{function}"), *arity))
                                {
                                    *expr = CoreExpr::Var(name.clone());
                                }
                            }
                            _ => {}
                        });
                    }
                }
            }
            function.name =
                names[&(format!("{}.{}", core.module, function.name), function.arity)].clone();
            if core.module != root_name {
                function.public = false;
            }
        }
    }
    let mut linked = cores.remove(0);
    for provider in cores {
        linked.functions.extend(provider.functions);
    }
    super::cast_semantics::prepare_linked_expressions(&mut linked);
    Ok(linked)
}

#[cfg(test)]
#[path = "source_linking_test.rs"]
mod tests;
