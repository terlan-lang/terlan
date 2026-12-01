//! Resolves local declaration imports before binding plans are constructed.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::super::ts_input_manifest::{TsInputFile, TsInputManifest};
use super::super::ts_type_mapping::TsTypeRef;
use super::declarations::*;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;

#[path = "ambient_core.rs"]
mod ambient_core;
#[path = "browser_heritage.rs"]
mod browser_heritage;
#[path = "conditional_types.rs"]
mod conditional_types;
pub(in crate::commands::bind) use conditional_types::{
    literal_method_program_name, MethodProgram, TypeProgram,
};
#[path = "graph_types.rs"]
mod graph_types;
#[path = "host_record_properties.rs"]
mod host_record_properties;
#[path = "indexed_methods.rs"]
pub(super) mod indexed_methods;
#[path = "inline_tuples.rs"]
mod inline_tuples;
#[path = "partial_objects.rs"]
mod partial_objects;
#[path = "primitive_literals.rs"]
mod primitive_literals;
#[path = "readonly_objects.rs"]
pub(super) mod readonly_objects;
#[path = "receiver_functions.rs"]
mod receiver_functions;
#[path = "string_literal_properties.rs"]
mod string_literal_properties;
#[path = "value_queries.rs"]
mod value_queries;
pub(in crate::commands::bind) use conditional_types::union as combine_union_types;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Reference {
    file: PathBuf,
    name: String,
}
#[derive(Default)]
struct File {
    namespace: String,
    declarations: Vec<TsDeclaration>,
    ambient_receivers: BTreeMap<String, TsTypeRef>,
    string_constants: BTreeMap<String, String>,
    constant_object_keys: BTreeMap<String, TsTypeRef>,
    readonly_object_constants: BTreeMap<String, TsTypeRef>,
    private_symbols: BTreeSet<String>,
    value_exports: BTreeMap<String, Reference>,
    function_signatures: BTreeMap<String, Vec<Option<TsMethodDeclaration>>>,
    class_values: BTreeMap<String, Vec<TsInterfaceMember>>,
    declared_values: BTreeMap<String, TsTypeRef>,
    declared_value_docs: BTreeMap<String, String>,
    export_docs: BTreeMap<String, String>,
    imports: BTreeMap<String, Option<Reference>>,
    inline_imports: BTreeMap<String, PathBuf>,
    exports: BTreeMap<String, Reference>,
    stars: Vec<PathBuf>,
    value_stars: Vec<PathBuf>,
    globals: BTreeSet<String>,
    namespace_roots: BTreeSet<String>,
    lexical_bindings: BTreeSet<String>,
    ambient_bindings: BTreeSet<String>,
}

#[derive(Default)]
struct BindingNames {
    lexical: BTreeSet<String>,
    ambient: BTreeSet<String>,
    in_global: bool,
    inline_imports: BTreeSet<String>,
}

impl<'a> Visit<'a> for BindingNames {
    fn visit_binding_identifier(&mut self, identifier: &BindingIdentifier<'a>) {
        if self.in_global {
            self.ambient.insert(identifier.name.to_string());
        } else {
            self.lexical.insert(identifier.name.to_string());
        }
    }

    fn visit_ts_global_declaration(&mut self, declaration: &TSGlobalDeclaration<'a>) {
        let was_global = std::mem::replace(&mut self.in_global, true);
        oxc_ast_visit::walk::walk_ts_global_declaration(self, declaration);
        self.in_global = was_global;
    }

    fn visit_ts_import_type(&mut self, import: &TSImportType<'a>) {
        if import.qualifier.is_some() && import.options.is_none() && !import.source.lone_surrogates
        {
            self.inline_imports.insert(import.source.value.to_string());
        }
        oxc_ast_visit::walk::walk_ts_import_type(self, import);
    }
}
struct Graph {
    resolve_ambient_core: bool,
    root: PathBuf,
    prefix: String,
    explicit: BTreeMap<PathBuf, String>,
    pins: BTreeMap<PathBuf, String>,
    files: BTreeMap<PathBuf, File>,
    inputs: Vec<TsInputFile>,
    declaration_segments: BTreeMap<PathBuf, BTreeMap<String, String>>,
}

fn declaration_segments(parent: &Path) -> BTreeMap<String, String> {
    let names = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if entry.path().is_dir() {
                Some(name)
            } else {
                name.strip_suffix(".d.ts").map(str::to_owned)
            }
        })
        .collect::<BTreeSet<_>>();
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for name in names {
        let segment = crate::terlan_hir::source_name_to_terlan_identifier(&name);
        groups.entry(segment).or_default().push(name);
    }
    let mut assigned = groups.keys().cloned().collect::<BTreeSet<_>>();
    let mut segments = BTreeMap::new();
    for (segment, mut sources) in groups {
        // Keep the plain spelling when a decorated sibling normalizes to it.
        let primary = sources
            .iter()
            .position(|name| name == &segment)
            .unwrap_or(0);
        segments.insert(sources.remove(primary), segment.clone());
        for source in sources {
            let digest = super::super::ts_generated_artifact::sha256_hex(source.as_bytes());
            let suffix = format!("{segment}_{}", &digest[..8]);
            let mut distinct = suffix.clone();
            let mut ordinal = 2;
            while !assigned.insert(distinct.clone()) {
                distinct = format!("{suffix}_{ordinal}");
                ordinal += 1;
            }
            segments.insert(source, distinct);
        }
    }
    segments
}

pub(in crate::commands::bind) fn load_declaration_graph(
    root: &Path,
    manifest: &mut TsInputManifest,
) -> Result<TsDeclarationFile, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let mut graph = Graph {
        resolve_ambient_core: manifest.generator.profile != "typescript-standard-js-dom",
        prefix: manifest.inputs[0].namespace.clone(),
        root: root.clone(),
        explicit: BTreeMap::new(),
        pins: BTreeMap::new(),
        files: BTreeMap::new(),
        inputs: Vec::new(),
        declaration_segments: BTreeMap::new(),
    };
    for input in &manifest.inputs {
        let path = root
            .join(&input.path)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if graph
            .explicit
            .get(&path)
            .is_some_and(|namespace| namespace != &input.namespace)
        {
            return Err(format!(
                "ts_bindgen.conflicting_input_namespace: {}",
                path.display()
            ));
        }
        graph.pins.insert(path.clone(), input.sha256.clone());
        graph.explicit.insert(path, input.namespace.clone());
    }
    for input in &manifest.inputs {
        graph.load(&root.join(&input.path))?;
    }
    let mut exports = Vec::new();
    let mut exported_values = BTreeSet::new();
    for entry in &manifest.module_exports {
        let path = root
            .join(&entry.path)
            .canonicalize()
            .map_err(|error| format!("ts_bindgen.read_module_exports: {}: {error}", entry.path))?;
        graph.load(&path)?;
        let (namespace, name) = entry
            .module
            .rsplit_once('.')
            .expect("validated binding module");
        let mut members = Vec::new();
        for (reference, signature_path, operations) in graph.exported_operations(&path) {
            for method in operations {
                let mut member = TsInterfaceMember::Method(method);
                graph_types::transform_member(&mut member, &[], |bound, ty| {
                    graph_types::resolve(&graph, &signature_path, "", bound, ty);
                });
                members.push(member);
            }
            exported_values.insert(reference);
        }
        if !members.is_empty() {
            exports.push((
                entry.module.clone(),
                entry.specifier.clone(),
                TsInterfaceDeclaration {
                    namespace: namespace.into(),
                    name: name.into(),
                    members,
                    parents: Vec::new(),
                    plain_record: false,
                    implicit_index_signatures: false,
                    structural_record: false,
                    partial_projection: None,
                    constructor_object_bounds: Vec::new(),
                    type_constraints: Vec::new(),
                    raw_record_constructor: false,
                    alias: None,
                    doc: None,
                    type_params: Vec::new(),
                    type_defaults: Vec::new(),
                },
            ));
        }
    }
    manifest.inputs.extend(
        graph
            .inputs
            .iter()
            .filter(|input| {
                !manifest
                    .inputs
                    .iter()
                    .any(|existing| existing.path == input.path)
            })
            .cloned()
            .collect::<Vec<_>>(),
    );
    let mut declarations = Vec::new();
    let mut explicit_aliases = BTreeSet::new();
    let mut readonly_tables = graph_types::ReadonlyTables::default();
    // Keep explicit input order; dependencies follow deterministically.
    let mut paths = manifest
        .inputs
        .iter()
        .map(|input| root.join(&input.path))
        .collect::<Vec<_>>();
    paths.dedup();
    for path in paths {
        let Some(file) = graph.files.get(&path) else {
            continue;
        };
        let mut nested_objects = Vec::new();
        for declaration in &file.declarations {
            if matches!(declaration, TsDeclaration::Unsupported(value)
            if matches!(value.reason, "ts_bindgen.unsupported_top_level_function" | "ts_bindgen.unsupported_top_level_variable")
                && exported_values.contains(&Reference {
                    file: path.clone(),
                    name: value.source.clone(),
                }))
            {
                continue;
            }
            let mut declaration = declaration.clone();
            graph_types::qualify(
                &graph,
                &path,
                &mut declaration,
                &mut nested_objects,
                &mut readonly_tables,
            );
            if graph.explicit.contains_key(&path) {
                if let TsDeclaration::TypeAlias(alias) = &declaration {
                    explicit_aliases.insert(graph_types::join(
                        &alias.namespace,
                        &super::super::ts_dom_module_mapping::terlan_type_name(&alias.name),
                    ));
                }
            }
            declarations.push(declaration);
        }
        declarations.extend(nested_objects);
        // Named re-exports expose the same identity and operations as their source.
        for name in graph.public_names(&path, &mut BTreeSet::new()) {
            if file
                .declarations
                .iter()
                .any(|declaration| match declaration {
                    TsDeclaration::Interface(value) => {
                        value.namespace.is_empty()
                            && super::super::ts_dom_module_mapping::terlan_type_name(&value.name)
                                == super::super::ts_dom_module_mapping::terlan_type_name(&name)
                    }
                    TsDeclaration::TypeAlias(value) => {
                        value.namespace.is_empty()
                            && super::super::ts_dom_module_mapping::terlan_type_name(&value.name)
                                == super::super::ts_dom_module_mapping::terlan_type_name(&name)
                    }
                    _ => false,
                })
            {
                continue;
            }
            if let Some(target) = graph.export(&path, &name, &mut BTreeSet::new()) {
                let (type_params, type_constraints, type_defaults) =
                    graph.type_parameter_declarations(&target);
                let ty = if type_params.is_empty() {
                    TsTypeRef::Named(target)
                } else {
                    TsTypeRef::Generic {
                        name: target,
                        args: type_params.iter().cloned().map(TsTypeRef::Named).collect(),
                    }
                };
                declarations.push(TsDeclaration::TypeAlias(Box::new(TsTypeAliasDeclaration {
                    dependent_record: false,
                    query_record_constructor: false,
                    specialized_record_fields: None,
                    closed_record_union: None,
                    open_exclusive_record: false,
                    record_selection: false,
                    record_fields: Vec::new(),
                    record_getters: Vec::new(),
                    imported: false,
                    host_record: false,
                    method_query: None,
                    indexed_methods: Vec::new(),
                    projected_properties: Vec::new(),
                    type_constraints,
                    namespace: file.namespace.clone(),
                    name: name.clone(),
                    doc: file.export_docs.get(&name).cloned(),
                    record_field_docs: Default::default(),
                    type_defaults,
                    type_params,
                    ty,
                })));
            } else if !graph
                .value_reference(&path, &name, true, &mut BTreeSet::new())
                .is_some_and(|reference| exported_values.contains(&reference))
            {
                declarations.push(TsDeclaration::Unsupported(TsUnsupportedDeclaration {
                    source: format!("{}.{name}", file.namespace),
                    reason: "ts_bindgen.unresolved_export",
                    detail:
                        "public re-export does not resolve uniquely to a supported type declaration"
                            .into(),
                }));
            }
        }
    }
    let mut module_specifiers = BTreeMap::new();
    for (module, specifier, declaration) in exports {
        let occupied = declarations.iter().any(|existing| {
            let (namespace, name) = match existing {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                _ => return false,
            };
            *namespace == declaration.namespace
                && super::super::ts_dom_module_mapping::terlan_type_name(name) == declaration.name
        });
        if occupied {
            return Err(format!("ts_bindgen.module_export_conflict: {module}"));
        }
        module_specifiers.insert(module, specifier);
        declarations.push(TsDeclaration::Interface(Box::new(declaration)));
    }
    declarations.extend(readonly_tables.constants);
    graph_types::apply_generic_defaults(&mut declarations);
    graph_types::inherit(&mut declarations);
    browser_heritage::preserve_referenced_literals(&mut declarations);
    let mut indexed_receiver_lookups = indexed_methods::project(&mut declarations);
    readonly_objects::project_explicit_intersections(&mut declarations, &graph.prefix);
    let computed_aliases = manifest
        .computed_aliases
        .iter()
        .map(|entry| {
            (
                entry.source.clone(),
                entry.module.clone().unwrap_or_else(|| entry.source.clone()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut programs = conditional_types::ProgramInventory {
        aliases: computed_aliases
            .keys()
            .cloned()
            .map(|path| (path, None))
            .collect(),
        methods: BTreeMap::new(),
    };
    let method_applications = conditional_types::normalize_declarations(
        &mut declarations,
        &explicit_aliases,
        &mut [],
        ambient_core::namespace_declarations(graph.resolve_ambient_core),
        &mut indexed_receiver_lookups,
        Some(&mut programs),
    );
    let type_programs = programs
        .aliases
        .into_iter()
        .map(|(path, program)| {
            let program =
                program.ok_or_else(|| format!("ts_bindgen.unknown_computed_alias: {path}"))?;
            serde_json::to_value(&program).map_err(|error| {
                format!("ts_bindgen.unsupported_computed_alias: {path}: {error}")
            })?;
            Ok((path, program))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    let readonly_dictionary =
        readonly_objects::project_inline_dictionaries(&mut declarations, &graph.prefix);
    browser_heritage::preserve_referenced_literals(&mut declarations);
    receiver_functions::project(&mut declarations, &graph.prefix);
    inline_tuples::project(&mut declarations, &graph.prefix);
    string_literal_properties::project(&mut declarations, &graph.prefix);
    let primitive_literals = primitive_literals::project(&mut declarations, &graph.prefix);
    host_record_properties::project(
        &mut declarations,
        &graph.prefix,
        readonly_dictionary.as_deref(),
    );
    Ok(TsDeclarationFile {
        declarations,
        module_specifiers,
        method_applications,
        method_programs: programs.methods,
        primitive_literals,
        indexed_receiver_lookups,
        type_programs,
        computed_aliases,
    })
}

/// Replaces TypeScript's polymorphic `this` marker in one neutral type.
pub(in crate::commands::bind) fn specialize_this_type(
    ty: &TsTypeRef,
    this: &TsTypeRef,
) -> TsTypeRef {
    let mut specialized = ty.clone();
    let substitutions = BTreeMap::from([("$this".into(), this.clone())]);
    graph_types::substitute(&mut specialized, &substitutions);
    specialized
}

pub(in crate::commands::bind) fn specialize_type_arguments(
    ty: &mut TsTypeRef,
    parameters: &[String],
    arguments: &[TsTypeRef],
) {
    let substitutions = parameters
        .iter()
        .cloned()
        .zip(arguments.iter().cloned())
        .collect();
    graph_types::substitute(ty, &substitutions);
}

impl Graph {
    fn declaration_namespace(&mut self, relative: &Path) -> String {
        let mut parent = self.root.clone();
        let mut components = relative.components().peekable();
        let mut namespace = format!("{}.declarations", self.prefix);
        while let Some(component) = components.next() {
            let name = component.as_os_str().to_string_lossy();
            let stem = if components.peek().is_none() {
                name.strip_suffix(".d.ts").unwrap_or(&name)
            } else {
                &name
            };
            let segments = self
                .declaration_segments
                .entry(parent.clone())
                .or_insert_with(|| declaration_segments(&parent));
            namespace.push('.');
            if let Some(segment) = segments.get(stem) {
                namespace.push_str(segment);
            } else {
                namespace.push_str("source_");
                namespace.push_str(&super::super::ts_generated_artifact::sha256_hex(
                    stem.as_bytes(),
                ));
            }
            parent.push(component.as_os_str());
        }
        namespace
    }

    fn constant_key(
        &self,
        path: &Path,
        name: &str,
        seen: &mut BTreeSet<(PathBuf, String)>,
    ) -> Option<String> {
        let file = self.files.get(path)?;
        if let Some(value) = file.string_constants.get(name) {
            return Some(value.clone());
        }
        let imported = file.imports.get(name)?.as_ref()?;
        self.exported_constant(&imported.file, &imported.name, seen)
    }

    fn exported_constant(
        &self,
        path: &Path,
        name: &str,
        seen: &mut BTreeSet<(PathBuf, String)>,
    ) -> Option<String> {
        if !seen.insert((path.into(), name.into())) {
            return None;
        }
        let reference = self.files.get(path)?.value_exports.get(name)?;
        if reference.file == path {
            self.constant_key(path, &reference.name, seen)
        } else {
            self.exported_constant(&reference.file, &reference.name, seen)
        }
    }

    fn public_names(&self, path: &Path, seen: &mut BTreeSet<PathBuf>) -> BTreeSet<String> {
        if !seen.insert(path.into()) {
            return BTreeSet::new();
        }
        let file = &self.files[path];
        let mut names = file.exports.keys().cloned().collect::<BTreeSet<_>>();
        for star in &file.stars {
            names.extend(
                self.public_names(star, seen)
                    .into_iter()
                    .filter(|name| name != "default"),
            );
        }
        names
    }

    fn type_parameter_declarations(
        &self,
        target: &str,
    ) -> (Vec<String>, Vec<Option<TsTypeRef>>, Vec<Option<TsTypeRef>>) {
        for (path, file) in &self.files {
            for declaration in &file.declarations {
                let (namespace, name, parameters, constraints, defaults) = match declaration {
                    TsDeclaration::Interface(value) => (
                        &value.namespace,
                        &value.name,
                        &value.type_params,
                        &value.type_constraints,
                        &value.type_defaults,
                    ),
                    TsDeclaration::TypeAlias(value) => (
                        &value.namespace,
                        &value.name,
                        &value.type_params,
                        &value.type_constraints,
                        &value.type_defaults,
                    ),
                    _ => continue,
                };
                let source = if namespace.is_empty() {
                    name.clone()
                } else {
                    format!("{namespace}.{name}")
                };
                if self.local(path, &source).as_deref() == Some(target) {
                    let mut constraints = constraints.clone();
                    let mut defaults = defaults.clone();
                    for constraint in constraints.iter_mut().flatten() {
                        graph_types::resolve(self, path, namespace, parameters, constraint);
                    }
                    graph_types::qualify_defaults(self, path, namespace, parameters, &mut defaults);
                    return (parameters.clone(), constraints, defaults);
                }
            }
        }
        (Vec::new(), Vec::new(), Vec::new())
    }
    fn load(&mut self, path: &Path) -> Result<(), String> {
        let path = path.canonicalize().map_err(|error| {
            format!("ts_bindgen.read_input_failed: {}: {error}", path.display())
        })?;
        if self.files.contains_key(&path) {
            return Ok(());
        }
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| format!("ts_bindgen.import_outside_root: {}", path.display()))?;
        let namespace = self
            .explicit
            .get(&path)
            .cloned()
            .unwrap_or_else(|| self.declaration_namespace(relative));
        let source = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let source_hash = super::super::ts_generated_artifact::sha256_hex(source.as_bytes());
        if self.pins.get(&path).is_some_and(|pin| pin != &source_hash) {
            return Err(format!(
                "ts_bindgen.input_manifest_sha256_mismatch: {} changed while loading",
                path.display()
            ));
        }
        let parsed = parse_ts_declaration_file(&source)
            .map_err(|error| format!("{}: {}: {}", error.reason, path.display(), error.message))?;
        let allocator = oxc_allocator::Allocator::default();
        let program =
            oxc_parser::Parser::new(&allocator, &source, oxc_span::SourceType::d_ts()).parse();
        let mut imports = BTreeMap::new();
        let mut exports = BTreeMap::new();
        let mut stars = Vec::new();
        let mut value_stars = Vec::new();
        let mut dependencies = BTreeSet::new();
        let mut resolved_imports = BTreeSet::new();
        let mut unresolved_exports = Vec::new();
        let mut ambient_receivers = BTreeMap::new();
        let mut string_constants = BTreeMap::new();
        let mut constant_object_keys = BTreeMap::new();
        let mut readonly_object_constants = BTreeMap::new();
        let mut private_symbols = BTreeSet::new();
        let mut value_exports = BTreeMap::new();
        let mut function_signatures = BTreeMap::<String, Vec<_>>::new();
        let mut class_values = BTreeMap::new();
        let mut declared_values = BTreeMap::new();
        let mut declared_value_docs = BTreeMap::new();
        let mut export_docs = BTreeMap::new();
        let unhandled_export = program.program.body.iter().any(|statement| {
            matches!(
                statement,
                Statement::TSExportAssignment(_) | Statement::TSNamespaceExportDeclaration(_)
            )
        });
        let mut globals = BTreeSet::new();
        let mut namespace_roots = BTreeSet::new();
        let is_script = !program.program.body.iter().any(|statement| {
            matches!(
                statement,
                Statement::ImportDeclaration(_)
                    | Statement::ExportNamedDeclaration(_)
                    | Statement::ExportAllDeclaration(_)
                    | Statement::ExportDefaultDeclaration(_)
                    | Statement::TSExportAssignment(_)
            )
        });
        let mut binding_names = BindingNames::default();
        binding_names.visit_program(&program.program);
        let inline_imports = binding_names
            .inline_imports
            .into_iter()
            .filter_map(|specifier| {
                let target = self.resolve_file(&path, &specifier)?;
                dependencies.insert(target.clone());
                Some((specifier, target))
            })
            .collect();
        if is_script {
            binding_names
                .ambient
                .extend(binding_names.lexical.iter().cloned());
            for declaration in &parsed.declarations {
                let (scope, name) = match declaration {
                    TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                    TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                    _ => continue,
                };
                globals.insert(if scope.is_empty() {
                    name.clone()
                } else {
                    scope.split('.').next().unwrap().into()
                });
            }
        }
        for statement in &program.program.body {
            let declaration = match statement {
                Statement::ExportNamedDeclaration(export) => export.declaration.as_ref(),
                _ => statement.as_declaration(),
            };
            let statement_doc =
                || leading_jsdoc(&source, &program.program.comments, statement.span());
            let declaration_doc = || {
                let inner = declaration.filter(|node| node.span().start != statement.span().start);
                join_jsdoc(
                    statement_doc(),
                    inner.and_then(|node| {
                        leading_jsdoc(&source, &program.program.comments, node.span())
                    }),
                )
            };
            let class = match statement {
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => match declaration {
                    Some(Declaration::ClassDeclaration(class)) => Some(class.as_ref()),
                    _ => None,
                },
            };
            if let Some(class) = class {
                if let Some(id) = &class.id {
                    let name = id.name.to_string();
                    let export_name = match statement {
                        Statement::ExportDefaultDeclaration(_) => Some("default".into()),
                        Statement::ExportNamedDeclaration(_) => Some(name.clone()),
                        _ => None,
                    };
                    if let Some(export_name) = export_name {
                        value_exports.insert(
                            export_name,
                            Reference {
                                file: path.clone(),
                                name: name.clone(),
                            },
                        );
                    }
                    class_values.insert(
                        name.clone(),
                        super::classes::class_value_members(
                            &source,
                            &program.program.comments,
                            class,
                            &name,
                        ),
                    );
                }
            }
            if let Some(Declaration::TSModuleDeclaration(namespace)) = declaration {
                if let TSModuleDeclarationName::Identifier(name) = &namespace.id {
                    namespace_roots.insert(name.name.to_string());
                    if is_script {
                        globals.insert(name.name.to_string());
                    }
                }
            }
            if let Some((name, mut signature)) = value_queries::function_signature(declaration) {
                if matches!(statement, Statement::ExportNamedDeclaration(_)) {
                    value_exports.insert(
                        name.clone(),
                        Reference {
                            file: path.clone(),
                            name: name.clone(),
                        },
                    );
                }
                if let Some(signature) = &mut signature {
                    signature.doc = declaration_doc();
                }
                function_signatures.entry(name).or_default().push(signature);
            }
            if let Some(Declaration::VariableDeclaration(variable)) = declaration {
                if variable.declare && variable.kind == VariableDeclarationKind::Const {
                    let doc = declaration_doc();
                    for declarator in &variable.declarations {
                        let BindingPattern::BindingIdentifier(binding) = &declarator.id else {
                            continue;
                        };
                        if !is_script
                            && !matches!(statement, Statement::ExportNamedDeclaration(_))
                            && declarator.init.is_none()
                            && declarator
                                .type_annotation
                                .as_ref()
                                .is_some_and(|annotation| {
                                    super::types::unique_symbol(&annotation.type_annotation)
                                })
                        {
                            private_symbols.insert(binding.name.to_string());
                        }
                        let ty = match &declarator.type_annotation {
                            Some(annotation) => {
                                super::types::parse_type(&annotation.type_annotation).ok()
                            }
                            None => match &declarator.init {
                                Some(Expression::StringLiteral(value))
                                    if !value.lone_surrogates =>
                                {
                                    Some(TsTypeRef::StringLiteral(value.value.to_string()))
                                }
                                _ => None,
                            },
                        };
                        let name = binding.name.to_string();
                        if let Some(ty) = &ty {
                            declared_values.insert(name.clone(), ty.clone());
                            if let Some(doc) = join_jsdoc(
                                doc.clone(),
                                leading_jsdoc(&source, &program.program.comments, declarator.span),
                            ) {
                                declared_value_docs.insert(name.clone(), doc);
                            }
                        }
                        let keys = declarator.type_annotation.as_ref().and_then(|annotation| {
                            value_queries::constant_object_keys(&annotation.type_annotation)
                        });
                        if let (Some(annotation), Some(record @ TsTypeRef::Record(_))) =
                            (&declarator.type_annotation, &ty)
                        {
                            if value_queries::is_readonly_object(&annotation.type_annotation) {
                                readonly_object_constants.insert(name.clone(), record.clone());
                            }
                        }
                        if matches!(statement, Statement::ExportNamedDeclaration(_))
                            && (keys.is_some() || ty.is_some())
                        {
                            value_exports.insert(
                                name.clone(),
                                Reference {
                                    file: path.clone(),
                                    name: name.clone(),
                                },
                            );
                        }
                        if let Some(keys) = keys {
                            constant_object_keys.insert(name.clone(), keys);
                        }
                        match ty {
                            Some(TsTypeRef::StringLiteral(value)) => {
                                string_constants.insert(name, value);
                            }
                            Some(ty @ (TsTypeRef::Named(_) | TsTypeRef::Generic { .. }))
                                if !ty.requires_declaration_graph() =>
                            {
                                ambient_receivers.insert(name, ty);
                            }
                            _ => {}
                        }
                    }
                }
            }
            match statement {
                Statement::ExportDefaultDeclaration(export) => {
                    let name = match &export.declaration {
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                            class.id.as_ref().map(|id| id.name.to_string())
                        }
                        ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                            Some(interface.id.name.to_string())
                        }
                        ExportDefaultDeclarationKind::Identifier(id) => Some(id.name.to_string()),
                        _ => None,
                    };
                    if let Some(name) = name {
                        if let Some(doc) = statement_doc() {
                            export_docs.insert("default".into(), doc);
                        }
                        exports.insert(
                            "default".into(),
                            Reference {
                                file: path.clone(),
                                name,
                            },
                        );
                    }
                }
                Statement::TSGlobalDeclaration(global) => {
                    for item in &global.body.body {
                        let declaration = match item {
                            Statement::ExportNamedDeclaration(export) => {
                                export.declaration.as_ref()
                            }
                            _ => item.as_declaration(),
                        };
                        if let Some(declaration) = declaration {
                            match declaration {
                                Declaration::TSInterfaceDeclaration(value) => {
                                    globals.insert(value.id.name.to_string());
                                }
                                Declaration::TSTypeAliasDeclaration(value) => {
                                    globals.insert(value.id.name.to_string());
                                }
                                Declaration::TSModuleDeclaration(value) => {
                                    if let TSModuleDeclarationName::Identifier(name) = &value.id {
                                        globals.insert(name.name.to_string());
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Statement::ImportDeclaration(import) => {
                    let target = self.resolve_file(&path, import.source.value.as_str());
                    if let Some(target) = &target {
                        dependencies.insert(target.clone());
                        resolved_imports.insert(format!("import:{}", import.source.value));
                    }
                    for specifier in import.specifiers.iter().flatten() {
                        let (local, name) = match specifier {
                            ImportDeclarationSpecifier::ImportSpecifier(value) => (
                                value.local.name.to_string(),
                                value.imported.name().to_string(),
                            ),
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(value) => {
                                (value.local.name.to_string(), "default".into())
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(value) => {
                                (value.local.name.to_string(), "*".into())
                            }
                        };
                        imports.insert(
                            local,
                            target.as_ref().map(|target| Reference {
                                file: target.clone(),
                                name,
                            }),
                        );
                    }
                }
                Statement::ExportNamedDeclaration(export) => {
                    let target = export
                        .source
                        .as_ref()
                        .and_then(|source| self.resolve_file(&path, source.value.as_str()));
                    if let Some(target) = &target {
                        dependencies.insert(target.clone());
                    }
                    if let Some(declaration) = &export.declaration {
                        let name = match declaration {
                            Declaration::TSInterfaceDeclaration(value) => {
                                Some(value.id.name.as_str())
                            }
                            Declaration::TSTypeAliasDeclaration(value) => {
                                Some(value.id.name.as_str())
                            }
                            Declaration::ClassDeclaration(value) => {
                                value.id.as_ref().map(|id| id.name.as_str())
                            }
                            _ => None,
                        };
                        if let Some(name) = name {
                            exports.insert(
                                name.to_string(),
                                Reference {
                                    file: path.clone(),
                                    name: name.into(),
                                },
                            );
                        }
                    }
                    let doc = (!export.specifiers.is_empty())
                        .then(statement_doc)
                        .flatten();
                    for specifier in &export.specifiers {
                        let alias = specifier.exported.name().to_string();
                        if let Some(doc) = join_jsdoc(
                            doc.clone(),
                            leading_jsdoc(&source, &program.program.comments, specifier.span),
                        ) {
                            export_docs.insert(alias.clone(), doc);
                        }
                        let reference = Reference {
                            file: target.clone().unwrap_or_else(|| path.clone()),
                            name: specifier.local.name().to_string(),
                        };
                        if export.export_kind == ImportOrExportKind::Value
                            && specifier.export_kind == ImportOrExportKind::Value
                            && (export.source.is_none() || target.is_some())
                        {
                            value_exports.insert(alias.clone(), reference.clone());
                        }
                        exports.insert(alias, reference);
                    }
                }
                Statement::ExportAllDeclaration(export) => {
                    if let Some(target) = self.resolve_file(&path, export.source.value.as_str()) {
                        dependencies.insert(target.clone());
                        if let Some(name) = &export.exported {
                            let reference = Reference {
                                file: target,
                                name: "*".into(),
                            };
                            if export.export_kind == ImportOrExportKind::Value {
                                value_exports.insert(name.name().to_string(), reference.clone());
                            }
                            exports.insert(name.name().to_string(), reference);
                        } else {
                            if export.export_kind == ImportOrExportKind::Value {
                                value_stars.push(target.clone());
                            }
                            stars.push(target);
                        }
                    } else {
                        unresolved_exports
                            .push(TsDeclaration::Unsupported(TsUnsupportedDeclaration {
                            source: format!("export:{}", export.source.value),
                            reason: "ts_bindgen.unresolved_export",
                            detail:
                                "cannot load the re-exported declaration file inside the input root"
                                    .into(),
                        }));
                    }
                }
                _ => {}
            }
        }
        let mut declarations:Vec<_> = parsed.declarations.into_iter().filter(|declaration| !matches!(declaration,
            TsDeclaration::Unsupported(value) if (value.reason == "ts_bindgen.unsupported_top_level_import" && resolved_imports.contains(&value.source)) ||
            (value.reason == "ts_bindgen.unsupported_top_level_export" && value.source == "export" && !unhandled_export)
        )).collect();
        private_symbols.retain(|name| {
            !exports
                .values()
                .any(|export| export.file == path && &export.name == name)
        });
        for declaration in &mut declarations {
            let TsDeclaration::Interface(interface) = declaration else {
                continue;
            };
            let Some(TsInterfaceAlias::PrivateSymbolRecord { keys, fallback }) = &interface.alias
            else {
                continue;
            };
            if keys.iter().any(|key| !private_symbols.contains(key)) {
                *declaration = TsDeclaration::Unsupported(TsUnsupportedDeclaration {
                    source: interface.name.clone(),
                    reason: fallback.reason,
                    detail: fallback.message.clone(),
                });
            }
        }
        declarations.extend(unresolved_exports);
        self.inputs.push(TsInputFile {
            path: relative.to_string_lossy().replace('\\', "/"),
            namespace: namespace.clone(),
            kind: "typescript-declaration".into(),
            sha256: source_hash,
        });
        self.files.insert(
            path,
            File {
                namespace,
                declarations,
                ambient_receivers,
                string_constants,
                constant_object_keys,
                readonly_object_constants,
                private_symbols,
                value_exports,
                function_signatures,
                class_values,
                declared_values,
                declared_value_docs,
                export_docs,
                imports,
                inline_imports,
                exports,
                stars,
                value_stars,
                globals,
                namespace_roots,
                lexical_bindings: binding_names.lexical,
                ambient_bindings: binding_names.ambient,
            },
        );
        for dependency in dependencies {
            self.load(&dependency)?;
        }
        Ok(())
    }

    fn resolve_file(&self, importer: &Path, specifier: &str) -> Option<PathBuf> {
        if !specifier.starts_with('.') {
            return None;
        }
        let path = importer.parent()?.join(specifier);
        let mut candidates = vec![path.clone()];
        if specifier.ends_with(".ts") && !specifier.ends_with(".d.ts") || specifier.ends_with(".js")
        {
            candidates.insert(0, path.with_extension("d.ts"));
        }
        candidates.extend([
            PathBuf::from(format!("{}.d.ts", path.display())),
            path.join("index.d.ts"),
        ]);
        candidates.into_iter().find_map(|candidate| {
            let candidate = candidate.canonicalize().ok()?;
            (candidate.starts_with(&self.root)
                && candidate.is_file()
                && candidate.to_string_lossy().ends_with(".d.ts"))
            .then_some(candidate)
        })
    }

    fn local(&self, path: &Path, name: &str) -> Option<String> {
        let file = self.files.get(path)?;
        file.declarations.iter().find_map(|declaration| {
            let (namespace, local) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                _ => return None,
            };
            let full = if namespace.is_empty() {
                local.clone()
            } else {
                format!("{namespace}.{local}")
            };
            (full == name).then(|| {
                let local = super::super::ts_dom_module_mapping::terlan_type_name(local);
                if namespace.is_empty() {
                    format!("{}.{local}", file.namespace)
                } else {
                    format!("{}.{namespace}.{local}", file.namespace)
                }
            })
        })
    }

    fn export(
        &self,
        path: &Path,
        name: &str,
        visited: &mut BTreeSet<(PathBuf, String)>,
    ) -> Option<String> {
        if !visited.insert((path.to_path_buf(), name.into())) {
            return None;
        }
        let file = self.files.get(path)?;
        if let Some(reference) = file.exports.get(name) {
            if reference.file == path {
                return self
                    .local(path, &reference.name)
                    .or_else(|| self.lookup(path, "", &reference.name, visited));
            }
            return self.export(&reference.file, &reference.name, visited);
        }
        let mut candidates = BTreeSet::new();
        if let Some((head, tail)) = name.split_once('.') {
            if let Some(reference) = file.exports.get(head).filter(|item| item.name == "*") {
                return self.export(&reference.file, tail, visited);
            }
        }
        if name == "default" {
            return None;
        }
        for star in &file.stars {
            if let Some(target) = self.export(star, name, &mut visited.clone()) {
                candidates.insert(target);
            }
        }
        (candidates.len() == 1).then(|| candidates.into_iter().next().unwrap())
    }

    fn lookup(
        &self,
        path: &Path,
        namespace: &str,
        name: &str,
        visited: &mut BTreeSet<(PathBuf, String)>,
    ) -> Option<String> {
        if !namespace.is_empty() {
            if let Some(found) = self.local(path, &format!("{namespace}.{name}")) {
                return Some(found);
            }
        }
        if let Some(found) = self.local(path, name) {
            return Some(found);
        }
        let (head, tail) = name.split_once('.').unwrap_or((name, ""));
        if let Some(reference) = self.files.get(path)?.imports.get(head) {
            let reference = reference.as_ref()?;
            let exported = if reference.name == "*" {
                tail
            } else {
                &reference.name
            };
            return self.export(&reference.file, exported, visited);
        }
        let global = self
            .files
            .iter()
            .filter(|(_, file)| file.globals.contains(head))
            .filter_map(|(path, _)| self.local(path, name))
            .collect::<BTreeSet<_>>();
        if global.len() == 1 {
            return global.into_iter().next();
        }
        None
    }

    fn browser_type(&self, path: &Path, scope: &str, name: &str) -> Option<String> {
        let file = &self.files[path];
        let root = name.split('.').next().unwrap_or(name);
        if file.imports.contains_key(root)
            || self.files.values().any(|file| file.globals.contains(root))
            || (root != name && !self.has_unshadowed_standard_name(path, root))
        {
            return None;
        }
        let scoped_root = graph_types::join(scope, root);
        let scoped_name = graph_types::join(scope, name);
        if file
            .declarations
            .iter()
            .any(|declaration| match declaration {
                TsDeclaration::Unsupported(value) => {
                    [root, name, scoped_root.as_str(), scoped_name.as_str()]
                        .contains(&value.source.as_str())
                }
                _ => false,
            })
        {
            return None;
        }
        match name {
            name if ambient_core::is_primitive_constructor(name) => self
                .has_unshadowed_standard_name(path, name)
                .then(|| format!("std.js.Callable.{name}")),
            _ => crate::support::js_binding_registry::browser_type(name).or_else(|| {
                if self.has_unshadowed_standard_name(path, root) {
                    browser_heritage::literal_type(name)
                } else {
                    None
                }
            }),
        }
    }

    fn has_unshadowed_standard_namespace(&self, path: &Path, scope: &str, root: &str) -> bool {
        let file = &self.files[path];
        !file.imports.contains_key(root)
            && !file.namespace_roots.contains(root)
            && !self.files.values().any(|file| file.globals.contains(root))
            && !self.has_local_namespace(path, scope, root)
    }

    fn has_local_namespace(&self, path: &Path, scope: &str, root: &str) -> bool {
        std::iter::successors(Some(scope), |scope| {
            (!scope.is_empty()).then(|| scope.rsplit_once('.').map_or("", |(parent, _)| parent))
        })
        .any(|scope| {
            let name = graph_types::join(scope, root);
            let inside = |candidate: &str| {
                candidate == name
                    || candidate
                        .strip_prefix(&name)
                        .is_some_and(|suffix| suffix.starts_with('.'))
            };
            self.local(path, &name).is_some()
                || self.files[path]
                    .declarations
                    .iter()
                    .any(|value| match value {
                        TsDeclaration::Interface(value) => inside(&value.namespace),
                        TsDeclaration::TypeAlias(value) => inside(&value.namespace),
                        TsDeclaration::Unsupported(value) => inside(&value.source),
                    })
        })
    }

    fn has_unshadowed_standard_name(&self, path: &Path, name: &str) -> bool {
        !self.files[path].lexical_bindings.contains(name)
            && !self
                .files
                .values()
                .any(|file| file.ambient_bindings.contains(name))
    }
}
