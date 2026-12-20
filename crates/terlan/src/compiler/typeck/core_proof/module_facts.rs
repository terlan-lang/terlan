use super::*;

/// Collects explicit source imports into deterministic CoreIR import summaries.
///
/// Inputs:
/// - `module`: compiler-facing syntax output.
///
/// Output:
/// - Sorted Core import summaries for imports written in source.
///
/// Transformation:
/// - Converts syntax-output import declarations into backend-neutral module
///   imports and excludes implicit/builtin interface-map entries.
pub(crate) fn core_syntax_imports(module: &SyntaxModuleOutput) -> Vec<CoreImport> {
    let mut imports = module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                import_kind,
                module_name,
                items,
                source_path,

                is_selected,
            } => Some(CoreImport {
                module: core_import_identity(
                    import_kind,
                    module_name,
                    items,
                    source_path,
                    *is_selected,
                ),
                kind: core_import_kind(*import_kind),
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    imports.sort_by(|left, right| {
        left.module
            .cmp(&right.module)
            .then_with(|| format!("{:?}", left.kind).cmp(&format!("{:?}", right.kind)))
    });
    imports.dedup_by(|left, right| left.module == right.module && left.kind == right.kind);
    imports
}

/// Collects provider modules that were resolved through type or trait imports.
///
/// Inputs:
/// - `resolved`: resolver artifact containing imported type and trait aliases.
///
/// Output:
/// - Core type-module imports for the actual provider modules backing those
///   aliases.
///
/// Transformation:
/// - Converts alias-level resolver facts such as `Task -> std.core.Task.Task`
///   into type-module CoreIR imports such as `std.core.Task`. Executable source
///   imports are preserved separately by `core_syntax_imports`, so resolved
///   type facts do not force runtime target-profile support by themselves.
pub(crate) fn core_resolved_imported_modules(resolved: &ResolvedModule) -> Vec<CoreImport> {
    let mut imports = resolved
        .imported_types
        .values()
        .chain(resolved.imported_traits.values())
        .map(|imported| CoreImport {
            module: imported.source_module.clone(),
            kind: CoreImportKind::TypeModule,
        })
        .collect::<Vec<_>>();
    imports.sort_by(|left, right| left.module.cmp(&right.module));
    imports.dedup_by(|left, right| left.module == right.module && left.kind == right.kind);
    imports
}

/// Collects exact executable providers from grouped imports and qualified calls.
///
/// A formatter-canonical import such as `import std.vm.{Process, Task}.`
/// names two executable modules even though its syntax prefix is `std.vm`.
/// Resolution already knows which nested names are real modules, so CoreIR
/// records those concrete providers for dependency-closure loading and native
/// call admission. Fully qualified references also establish dependencies even
/// when no import declaration is needed to name their provider.
pub(crate) fn core_resolved_executable_modules(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<CoreImport> {
    let mut imports = module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Import {
                import_kind: SyntaxImportKind::Module,
                module_name,
                items,
                ..
            } => Some((module_name, items)),
            _ => None,
        })
        .flat_map(|(module_name, items)| {
            let mut providers = Vec::new();
            if resolved.interface_map.contains_key(module_name) {
                providers.push(module_name.clone());
            }
            providers.extend(items.iter().filter_map(|item| {
                let nested = format!("{module_name}.{}", item.name);
                resolved
                    .interface_map
                    .contains_key(&nested)
                    .then_some(nested)
            }));
            providers
        })
        .map(|module| CoreImport {
            module,
            kind: CoreImportKind::Module,
        })
        .collect::<Vec<_>>();
    // Qualified types need their provider's representation at native lowering
    // just as qualified calls need their provider's implementation.
    let referenced = crate::terlan_syntax::syntax_dependency_modules(module);
    imports.extend(
        referenced
            .into_iter()
            .filter(|provider| provider != &module.module_name)
            .filter(|provider| resolved.interface_map.contains_key(provider))
            .map(|module| CoreImport {
                module,
                kind: CoreImportKind::Module,
            }),
    );
    imports.sort_by(|left, right| left.module.cmp(&right.module));
    imports.dedup_by(|left, right| left.module == right.module && left.kind == right.kind);
    imports
}

/// Merges CoreIR imports while preserving deterministic order and uniqueness.
///
/// Inputs:
/// - `imports`: mutable base import list.
/// - `extra`: additional imports discovered after initial syntax lowering.
///
/// Output:
/// - No direct return value; `imports` is sorted and deduplicated in place.
///
/// Transformation:
/// - Appends resolved-provider imports to syntax imports, then normalizes by
///   module identity and import kind so contract text remains stable.
pub(crate) fn merge_core_imports(imports: &mut Vec<CoreImport>, extra: Vec<CoreImport>) {
    imports.extend(extra);
    imports.sort_by(|left, right| {
        left.module
            .cmp(&right.module)
            .then_with(|| format!("{:?}", left.kind).cmp(&format!("{:?}", right.kind)))
    });
    imports.dedup_by(|left, right| left.module == right.module && left.kind == right.kind);
}

/// Collects source trait conformance facts into deterministic CoreIR summaries.
///
/// Inputs:
/// - `resolved`: resolved module whose interface contains canonical identities.
///
/// Output:
/// - Sorted, deduplicated Core trait conformance summaries.
///
/// Transformation:
/// - Converts checked interface conformances into backend-neutral facts while
///   preserving canonical imported trait identities, source category, and
///   visibility. Negative facts remain type-checking evidence and are omitted
///   because they have no executable implementation body.
pub(crate) fn core_syntax_trait_conformances(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<CoreTraitConformance> {
    use super::super::interface_contract::{receiver_parameters, signature_type_names};

    let mut names = None;
    let mut positions = None;
    let mut conformances = resolved
        .interface
        .trait_conformances
        .iter()
        .filter(|conformance| !conformance.is_negative)
        .map(|conformance| CoreTraitConformance {
            trait_ref: normalize_trait_type_text(&conformance.trait_ref),
            receiver_position: {
                let name = conformance
                    .trait_ref
                    .split('[')
                    .next()
                    .unwrap_or_default()
                    .trim();
                let provider = super::concrete_impl::canonical_trait_name(name, resolved);
                positions
                    .get_or_insert_with(|| crate::terlan_hir::receiver_positions(resolved))
                    .get(&provider)
                    .copied()
            },
            generic_params: {
                // A concrete owner can implement a trait over a generic input.
                // Keep those binders before aliases lose their source spelling.
                let names = names.get_or_insert_with(|| signature_type_names(module, resolved));
                let mut params = conformance
                    .generic_params
                    .iter()
                    .map(|param| normalize_type_param_name(param))
                    .collect::<Vec<_>>();
                params.extend(receiver_parameters(&conformance.trait_ref, names, &params));
                params
            },
            for_type: normalize_trait_type_text(&conformance.for_type),
            source: match conformance.source {
                crate::terlan_hir::TraitConformanceSource::Implements => {
                    CoreTraitConformanceSource::Implements
                }
                crate::terlan_hir::TraitConformanceSource::ExplicitImpl => {
                    CoreTraitConformanceSource::ExplicitImpl
                }
            },
            public: conformance.public,
        })
        .collect::<Vec<_>>();

    conformances.sort_by(|left, right| {
        left.trait_ref
            .cmp(&right.trait_ref)
            .then_with(|| left.for_type.cmp(&right.for_type))
            .then_with(|| left.generic_params.cmp(&right.generic_params))
            .then_with(|| format!("{:?}", left.source).cmp(&format!("{:?}", right.source)))
            .then_with(|| left.public.cmp(&right.public))
    });
    conformances.dedup();
    conformances
}

/// Converts syntax-output import kind into CoreIR import kind.
///
/// Inputs:
/// - `kind`: parser-preserved syntax import kind.
///
/// Output:
/// - Matching CoreIR import kind.
///
/// Transformation:
/// - Copies the source import family tag. Type provider dependencies are
///   recorded separately from resolved interface identities.
fn core_import_kind(kind: SyntaxImportKind) -> CoreImportKind {
    match kind {
        SyntaxImportKind::Module => CoreImportKind::Module,
        SyntaxImportKind::File => CoreImportKind::File,
        SyntaxImportKind::Css => CoreImportKind::Css,
        SyntaxImportKind::Markdown => CoreImportKind::Markdown,
    }
}

/// Builds a stable CoreIR identity for a syntax import declaration.
///
/// Inputs:
/// - `kind`: syntax import family.
/// - `module_name`: dotted module path for normal imports.
/// - `items`: imported items or asset alias.
/// - `source_path`: asset source path when present.
///
/// Output:
/// - Import identity string used by CoreIR contract text and target validation.
///
/// Transformation:
/// - Keeps module imports keyed by module path and asset imports keyed by
///   `alias<-source` so multiple assets remain distinguishable without reading
///   the filesystem.
fn core_import_identity(
    kind: &SyntaxImportKind,
    module_name: &str,
    items: &[crate::terlan_syntax::SyntaxImportItem],
    source_path: &Option<String>,
    is_selected: bool,
) -> String {
    match kind {
        SyntaxImportKind::Module => {
            crate::terlan_syntax::syntax_module_import_identity(module_name, items, is_selected)
        }
        SyntaxImportKind::File | SyntaxImportKind::Css | SyntaxImportKind::Markdown => {
            let alias = items
                .first()
                .map(|item| item.name.as_str())
                .unwrap_or("<missing-alias>");
            let source = source_path.as_deref().unwrap_or("<missing-source>");
            format!("{alias}<-{source}")
        }
    }
}
