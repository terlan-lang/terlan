//! Resolve selected function imports by local name and supplied argument count.
use crate::terlan_hir::{FunctionSignature, ModuleInterface};
use crate::terlan_syntax::{
    span::Span, SyntaxDeclarationPayload, SyntaxImportKind, SyntaxModuleOutput,
};
use std::collections::{HashMap, HashSet};

/// Selected function import target visible under a local call name.
///
/// Inputs:
/// - Produced from source imports such as `import std.io.Console.{println}` or
///   `import module.{source as local}`.
///
/// Output:
/// - Source module/function identity used by call inference.
///
/// Transformation:
/// - Keeps the source function separate from the local alias so selected
///   imports can be typechecked against the provider interface before backend
///   emission rewrites the call target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ImportedFunctionTarget {
    pub(super) module: String,
    pub(super) function: String,
    pub(super) arity: Option<usize>,
    pub(super) span: Span,
}

/// Returns public function signatures that accept one imported callable arity.
///
/// Inputs:
/// - `interface`: imported module interface.
/// - `function_name`: provider-side function name.
/// - `arity`: source call argument count.
///
/// Output:
/// - Public interface signatures matching the requested name and supplied
///   arity after considering trailing defaulted parameters.
///
/// Transformation:
/// - Prefers overload metadata and falls back to the compatibility single
///   signature map so named/default validation sees the same surface as
///   imported call inference.
pub(super) fn interface_function_signatures<'a>(
    interface: &'a ModuleInterface,
    function_name: &str,
    arity: usize,
) -> Vec<&'a FunctionSignature> {
    public_function_signatures(interface, function_name, Some(arity))
}

pub(super) fn public_function_signatures<'a>(
    interface: &'a ModuleInterface,
    function_name: &str,
    arity: Option<usize>,
) -> Vec<&'a FunctionSignature> {
    let overloads = interface
        .function_overloads
        .iter()
        .filter(|((name, _), _)| name == function_name)
        .flat_map(|(_, signatures)| signatures.iter())
        .filter(|signature| imported_signature_accepts_arity(signature, arity))
        .collect::<Vec<_>>();
    if !overloads.is_empty() {
        return overloads;
    }

    interface
        .functions
        .iter()
        .filter(|((name, _), signature)| {
            name == function_name && imported_signature_accepts_arity(signature, arity)
        })
        .map(|(_, signature)| signature)
        .collect()
}

/// Calls can omit any defaulted slot. Name validation determines which
/// slots were supplied once a declaration has been selected.
pub(super) fn parameter_arities(
    params: &[crate::terlan_hir::ParamSignature],
) -> std::ops::RangeInclusive<usize> {
    let required = params
        .iter()
        .filter(|param| param.default_text.is_none())
        .count();
    required..=params.len()
}

fn imported_signature_accepts_arity(signature: &FunctionSignature, arity: Option<usize>) -> bool {
    signature.public && arity.is_none_or(|n| parameter_arities(&signature.params).contains(&n))
}

/// Keep name lookup for values separate from lookup of an applied function.
/// A selected import keeps precedence only for arities its provider accepts.
/// Record just the collisions so checking and Core use the same decision.
#[derive(Debug, Clone, Default)]
pub(super) struct FunctionImports {
    pub(super) by_name: HashMap<String, Vec<ImportedFunctionTarget>>,
    local: HashMap<String, HashSet<usize>>,
}

impl FunctionImports {
    pub(super) fn collect(
        module: &SyntaxModuleOutput,
        interfaces: &HashMap<String, ModuleInterface>,
    ) -> Self {
        let by_name = collect_syntax_function_imports(module, interfaces);
        let mut local = HashMap::<String, HashSet<usize>>::new();
        if !by_name.is_empty() {
            for declaration in &module.declarations {
                let (name, params, receiver) = match &declaration.payload {
                    SyntaxDeclarationPayload::Function { name, params, .. } => (name, params, 0),
                    SyntaxDeclarationPayload::Method { name, params, .. } => (name, params, 1),
                    _ => continue,
                };
                let Some(targets) = by_name.get(name) else {
                    continue;
                };
                let required = params
                    .iter()
                    .filter(|param| param.default.is_none())
                    .count();
                for arity in required + receiver..=params.len() + receiver {
                    if targets.iter().all(|target| {
                        interfaces.get(&target.module).is_some_and(|interface| {
                            interface_function_signatures(interface, &target.function, arity)
                                .is_empty()
                        })
                    }) {
                        local.entry(name.clone()).or_default().insert(arity);
                    }
                }
            }
        }
        Self { by_name, local }
    }

    pub(super) fn overlaps_local(&self, name: &str) -> bool {
        self.local.contains_key(name)
    }

    pub(super) fn for_call(&self, name: &str, arity: usize) -> Option<&[ImportedFunctionTarget]> {
        let targets = self.by_name.get(name)?;
        if self
            .local
            .get(name)
            .is_some_and(|arities| arities.contains(&arity))
        {
            return None;
        }
        Some(targets)
    }
}

/// Collects selected function imports visible as local call names.
///
/// Inputs:
/// - `module`: syntax-output module containing source import declarations.
///
/// Output:
/// - Map from local call name to imported source module/function target.
///
/// Transformation:
/// - Scans module imports such as `import foo.Bar.{baz}` and
///   `import foo.Bar.{baz as qux}`, skips non-module
///   asset imports, and preserves aliases so local calls can be checked
///   against the provider interface.
fn collect_syntax_function_imports(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> HashMap<String, Vec<ImportedFunctionTarget>> {
    let mut imports = HashMap::new();
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Import {
            import_kind: SyntaxImportKind::Module,
            module_name,
            items,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        for item in items {
            if item.name == "*" {
                let Some(interface) = interfaces.get(module_name) else {
                    continue;
                };
                for signature in interface.functions.values() {
                    if !signature.public || signature.receiver_method {
                        continue;
                    }
                    imports.entry(signature.name.clone()).or_insert_with(|| {
                        vec![ImportedFunctionTarget {
                            module: module_name.clone(),
                            function: signature.name.clone(),
                            arity: Some(signature.params.len()),
                            span: item.span.into(),
                        }]
                    });
                }
                continue;
            }
            let local_name = item.as_alias.as_ref().unwrap_or(&item.name).clone();
            imports
                .entry(local_name)
                .or_insert_with(Vec::new)
                .push(ImportedFunctionTarget {
                    module: module_name.clone(),
                    function: item.name.clone(),
                    arity: unique_imported_function_arity(interfaces, module_name, &item.name),
                    span: item.span.into(),
                });
        }
    }
    imports
}

/// Returns the arity of one unambiguous selected function import.
fn unique_imported_function_arity(
    interfaces: &HashMap<String, ModuleInterface>,
    module_name: &str,
    function: &str,
) -> Option<usize> {
    let interface = interfaces.get(module_name)?;
    let candidates = interface
        .functions
        .iter()
        .filter(|((name, _), signature)| {
            name == function && signature.public && !signature.receiver_method
        })
        .collect::<Vec<_>>();
    let [((_, arity), _)] = candidates.as_slice() else {
        return None;
    };
    Some(*arity)
}
