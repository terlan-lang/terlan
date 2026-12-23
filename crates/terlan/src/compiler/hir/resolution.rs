use super::imports::{finish_type_imports, resolve_syntax_import, ImportResolutionTables};
use super::interface_conversion::{
    add_syntax_function_symbol, builtin_interfaces, collect_export_payloads,
    resolve_exports_against_defs, syntax_module_output_to_prepared_interface,
};
use super::*;

/// Bind imports for interface field expansion using ordinary import rules.
/// Callable normalization leaves the exported type names and field tables
/// unchanged. Borrow them from the consumer's current provider graph.
pub(crate) fn resolve_type_imports(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> HashMap<String, ImportedItem> {
    let mut types = HashMap::new();
    let mut implicit_types = HashMap::new();
    let mut tables = ImportResolutionTables {
        types: &mut types,
        implicit_types: &mut implicit_types,
        traits: &mut HashMap::new(),
        constants: &mut HashMap::new(),
        diagnostics: &mut Vec::new(),
    };
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Import {
            module_name, items, ..
        } = &declaration.payload
        {
            resolve_syntax_import(module_name, items, false, interfaces, &mut tables);
        }
    }
    finish_type_imports(module, implicit_types, &mut types);
    types
}

/// Resolves syntax output using built-in interfaces only.
///
/// Inputs: syntax-output module. Output: resolver result. Transformation:
/// loads built-in interfaces and delegates to the interface-aware resolver.
pub fn resolve_syntax_module_output(module: &SyntaxModuleOutput) -> ResolveResult {
    let interfaces = builtin_interfaces();
    resolve_syntax_module_output_with_interfaces(module, &interfaces)
}

/// Resolves syntax output with explicit external interfaces.
///
/// Inputs: syntax-output module and external interface map. Output: resolver
/// result. Transformation: merges built-ins with external interfaces, resolves
/// imports/types/functions/exports, and builds the module interface.
pub fn resolve_syntax_module_output_with_interfaces(
    module: &SyntaxModuleOutput,
    external_interfaces: &HashMap<String, ModuleInterface>,
) -> ResolveResult {
    ResolutionInterfaces::new(external_interfaces).resolve(module)
}

/// The normalized view belongs to one immutable source graph. The original
/// interfaces remain available for expansion, manifests and dependency hashes.
pub(crate) struct ResolutionInterfaces(std::sync::Arc<HashMap<String, ModuleInterface>>);

impl ResolutionInterfaces {
    pub(crate) fn new(external: &HashMap<String, ModuleInterface>) -> Self {
        let mut interfaces = builtin_interfaces();
        interfaces.extend(external.clone());
        super::trait_parameters::normalize_trait_parameter_interfaces(&mut interfaces);
        Self(interfaces.into())
    }

    pub(crate) fn interfaces(&self) -> &std::sync::Arc<HashMap<String, ModuleInterface>> {
        &self.0
    }

    pub(crate) fn resolve(&self, module: &SyntaxModuleOutput) -> ResolveResult {
        resolve_module(module, self.0.clone())
    }
}

fn resolve_module(
    module: &SyntaxModuleOutput,
    interfaces: std::sync::Arc<HashMap<String, ModuleInterface>>,
) -> ResolveResult {
    let mut diagnostics = Vec::new();
    let (normalized, _) = super::trait_parameters::normalize_trait_parameters_for_resolution(
        module,
        &interfaces,
        Some(&mut diagnostics),
    );
    let invalid_trait_headers = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.span)
        .collect();
    let module = &normalized;

    let mut function_symbols = HashMap::new();
    let mut constructor_names = HashSet::new();
    let mut local_type_names = HashMap::new();
    let mut imported_types = HashMap::new();
    let mut implicit_types = HashMap::new();
    let mut imported_traits = HashMap::new();
    let mut imported_constants = HashMap::new();

    let mut exported_fns = HashSet::new();
    let mut exported_types = HashSet::new();
    let mut private_types = HashSet::new();
    let mut exported_opaques = HashSet::new();

    for declaration in &module.declarations {
        match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                module_name,
                items,
                import_kind,
                is_selected,
                ..
            } => {
                resolve_syntax_import(
                    module_name,
                    items,
                    *is_selected && *import_kind == crate::terlan_syntax::SyntaxImportKind::Module,
                    &interfaces,
                    &mut ImportResolutionTables {
                        types: &mut imported_types,
                        implicit_types: &mut implicit_types,
                        traits: &mut imported_traits,
                        constants: &mut imported_constants,
                        diagnostics: &mut diagnostics,
                    },
                );
            }
            SyntaxDeclarationPayload::Export { items } => collect_export_payloads(
                module.source_kind,
                items,
                declaration.span.into(),
                &mut exported_fns,
                &mut diagnostics,
            ),
            SyntaxDeclarationPayload::Type {
                name,
                is_public,
                is_opaque,
                ..
            } => {
                let existing = local_type_names.get(name).cloned();
                if existing.is_some() {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("duplicate type declaration: {name}"),
                    });
                } else {
                    let visibility = if *is_public {
                        TypeVisibility::Public
                    } else {
                        TypeVisibility::Private
                    };
                    local_type_names.insert(name.clone(), visibility);
                    if visibility == TypeVisibility::Public {
                        exported_types.insert(name.clone());
                    } else {
                        private_types.insert(name.clone());
                    }
                    if *is_opaque && visibility == TypeVisibility::Public {
                        exported_opaques.insert(name.clone());
                    }
                }
            }
            SyntaxDeclarationPayload::Struct {
                name, is_public, ..
            } => {
                let existing = local_type_names.get(name).cloned();
                if existing.is_some() {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("duplicate type declaration: {name}"),
                    });
                } else {
                    let visibility = if *is_public {
                        TypeVisibility::Public
                    } else {
                        TypeVisibility::Private
                    };
                    local_type_names.insert(name.clone(), visibility);
                    if visibility == TypeVisibility::Public {
                        exported_types.insert(name.clone());
                    } else {
                        private_types.insert(name.clone());
                    }
                }
            }
            SyntaxDeclarationPayload::Function { .. } | SyntaxDeclarationPayload::Method { .. } => {
                if !crate::terlan_typeck::clause_signatures::omitted(declaration) {
                    add_syntax_function_symbol(
                        declaration,
                        &mut function_symbols,
                        &mut diagnostics,
                    );
                }
            }
            SyntaxDeclarationPayload::Constructor { name, .. } => {
                // Both the exported signature and local clause indices belong
                // to one declaration. A second block would overwrite the first.
                if !constructor_names.insert(name) {
                    diagnostics.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!(
                            "duplicate constructor declaration `{name}`. Combine its clauses in one block"
                        ),
                    });
                }
            }
            SyntaxDeclarationPayload::Constant { .. }
            | SyntaxDeclarationPayload::ConstFunction { .. }
            | SyntaxDeclarationPayload::Trait { .. }
            | SyntaxDeclarationPayload::TraitImpl { .. }
            | SyntaxDeclarationPayload::AnnotationSchema { .. }
            | SyntaxDeclarationPayload::Template { .. }
            | SyntaxDeclarationPayload::Config { .. }
            | SyntaxDeclarationPayload::Raw { .. } => {}
        }
    }

    finish_type_imports(module, implicit_types, &mut imported_types);
    let mut interface = syntax_module_output_to_interface(module);
    for symbol in function_symbols.values() {
        let key = (symbol.name.clone(), symbol.arity);
        let inferred_pure = interface
            .functions
            .get(&key)
            .is_some_and(|signature| signature.pure);
        let signature = FunctionSignature {
            name: symbol.name.clone(),
            generic_params: symbol.generic_params.clone(),
            params: symbol.params.clone(),
            return_type: symbol.return_type.clone(),
            generic_bounds: symbol.generic_bounds.clone(),
            receiver_method: symbol.receiver_method,
            receiver_mutable: symbol.receiver_mutable,
            public: symbol.public,
            pure: symbol.pure || inferred_pure,
            docs: symbol.docs.clone(),
        };
        interface.functions.insert(key.clone(), signature.clone());
        interface
            .function_overloads
            .entry(key)
            .or_insert_with(|| vec![signature]);
    }

    interface.public_types = exported_types;
    interface.private_types = private_types;
    interface.opaque_types = exported_opaques;

    resolve_exports_against_defs(&exported_fns, &mut function_symbols, &mut diagnostics);

    // Interpolation introduces qualified String calls. Supply their standard
    // trait without adding a String dependency to unrelated scalar modules:
    // doing so would disable dependency-free native reuse for every module.
    let mut referenced_modules = std::collections::BTreeSet::new();
    crate::terlan_syntax::collect_remote_modules(module, &mut referenced_modules);
    if module.module_name != "std.core.String"
        && referenced_modules.contains("std.core.String")
        && !module.declarations.iter().any(|declaration| {
            matches!(&declaration.payload, SyntaxDeclarationPayload::Trait { name, .. } if name == "Show")
        })
        && interfaces.get("std.core.String").is_some_and(|interface| interface.traits.contains_key("Show"))
    {
        imported_traits.entry("Show".into()).or_insert_with(|| ImportedItem {
            local_name: "Show".into(),
            source_module: "std.core.String".into(),
            source_name: "Show".into(),
            visibility: TypeVisibility::Public,
            span: module.span.into(),
        });
    }

    ResolveResult {
        module: ResolvedModule {
            name: module.module_name.clone(),
            function_symbols,
            local_type_names,
            imported_types,
            imported_traits,
            imported_constants,
            interface_map: interfaces,
            interface,
            invalid_trait_headers,
            diagnostics,
        },
    }
}

/// Converts syntax output to an importable module interface.
///
/// Inputs: syntax-output module. Output: module interface. Transformation:
/// collects public/private types, type bodies, struct fields, traits,
/// conformances, constructors, functions, overloads, docs, and module metadata.
pub fn syntax_module_output_to_interface(module: &SyntaxModuleOutput) -> ModuleInterface {
    syntax_module_output_to_interface_with_traits(module, &HashMap::new())
}

/// Project the public interface using the same imported trait parameters as
/// resolution. Keep the original source untouched for header diagnostics.
pub(crate) fn syntax_module_output_to_interface_with_traits(
    module: &SyntaxModuleOutput,
    traits: &HashMap<String, ModuleInterface>,
) -> ModuleInterface {
    let normalized = super::normalize_trait_parameters(module, traits);
    let module = &normalized;
    if module.source_kind == SyntaxSourceKind::Module
        && crate::value_lifecycle::module_requires_value_lifecycle_pass(module, &HashMap::new())
    {
        let mut prepared = module.clone();
        let _ = crate::value_lifecycle::evaluate_and_substitute_module_constants(&mut prepared);
        return syntax_module_output_to_prepared_interface(&prepared);
    }
    syntax_module_output_to_prepared_interface(module)
}
