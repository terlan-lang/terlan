use super::members::parse_interface_member;
use oxc_ast::{
    ast::{
        BindingPattern, Declaration, Statement, TSModuleDeclarationBody, TSType,
        TSTypeParameterDeclaration,
    },
    Comment,
};
use oxc_span::{GetSpan, Span};

use super::super::ts_type_mapping::TsTypeRef;
use super::types::{normalize_jsdoc, parse_type, unsupported};

/// Neutral TypeScript declaration file model owned by the binding generator.
///
/// Inputs:
/// - Produced from Oxc's TypeScript parser for committed `.d.ts` files.
///
/// Output:
/// - A stable list of declarations supported by the current generator slice.
///
/// Transformation:
/// - Removes Oxc lifetimes and AST node details so later binding generation
///   stages consume a crate-local contract instead of parser internals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsDeclarationFile {
    pub(in crate::commands::bind) declarations: Vec<TsDeclaration>,
    pub(in crate::commands::bind) module_specifiers: std::collections::BTreeMap<String, String>,
    pub(in crate::commands::bind) method_applications: Vec<TsMethodApplication>,
    pub(in crate::commands::bind) method_programs:
        std::collections::BTreeMap<String, super::graph::MethodProgram>,
    pub(in crate::commands::bind) primitive_literals: Vec<TsPrimitiveLiteral>,
    pub(in crate::commands::bind) indexed_receiver_lookups:
        Vec<crate::support::js_binding_registry::IndexedReceiverLookup>,
    pub(in crate::commands::bind) type_programs:
        std::collections::BTreeMap<String, super::graph::TypeProgram>,
    pub(in crate::commands::bind) computed_aliases: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsPrimitiveLiteral {
    pub(in crate::commands::bind) namespace: String,
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) value: TsPrimitiveLiteralValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) enum TsPrimitiveLiteralValue {
    Number(serde_json::Number),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsMethodApplication {
    pub(in crate::commands::bind) argument:
        crate::support::js_binding_registry::MethodApplicationArgument,
    pub(in crate::commands::bind) input: String,
    pub(in crate::commands::bind) receiver_namespace: String,
    pub(in crate::commands::bind) result_namespace: String,
    pub(in crate::commands::bind) query: TsCheckedMethodQuery,
}

impl TsDeclarationFile {
    /// The checked-in DOM profile retains its existing declaration surface.
    pub(in crate::commands::bind) fn restrict_to_dom_types(&mut self) {
        const REASON: &str = "ts_bindgen.unsupported_type";
        const DETAIL: &str = "TypeScript type shape is outside the first DOM binding slice";
        for declaration in &mut self.declarations {
            match declaration {
                TsDeclaration::TypeAlias(alias) if alias.ty.requires_declaration_graph() => {
                    *declaration = TsDeclaration::Unsupported(TsUnsupportedDeclaration {
                        source: qualified_source(&alias.namespace, &alias.name),
                        reason: REASON,
                        detail: DETAIL.into(),
                    });
                }
                TsDeclaration::Interface(interface) => {
                    for member in &mut interface.members {
                        if let Some(skip) = legacy_receiver_callback_skip(member) {
                            *member = TsInterfaceMember::Unsupported(skip);
                            continue;
                        }
                        if let TsInterfaceMember::Property(property) = member {
                            if property.computed_key.is_some() {
                                *member = TsInterfaceMember::Unsupported(computed_property_skip(
                                    property.optional,
                                ));
                                continue;
                            }
                        }
                        let source = match member {
                            TsInterfaceMember::Method(method)
                                if method
                                    .type_constraints
                                    .iter()
                                    .zip(&method.type_defaults)
                                    .any(|(constraint, default)| {
                                        constraint.as_ref().is_some_and(|constraint| {
                                            constraint.is_key_constraint()
                                                || super::members::named_constraint_requires_graph(
                                                    constraint,
                                                    default.is_some(),
                                                )
                                        })
                                    }) =>
                            {
                                continue;
                            }
                            TsInterfaceMember::Property(property)
                                if property.ty.requires_declaration_graph() =>
                            {
                                &property.name
                            }
                            TsInterfaceMember::Method(method)
                                if method.return_type.requires_declaration_graph()
                                    || method.params.iter().any(|parameter| {
                                        parameter.ty.requires_declaration_graph()
                                    }) =>
                            {
                                &method.name
                            }
                            _ => continue,
                        };
                        *member = TsInterfaceMember::Unsupported(TsUnsupportedMember {
                            source: source.clone(),
                            optional_property: false,
                            reason: REASON,
                            detail: DETAIL.into(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

fn legacy_receiver_callback_skip(member: &TsInterfaceMember) -> Option<TsUnsupportedMember> {
    let (source, optional_property) = match member {
        TsInterfaceMember::Property(property) if property.ty.contains_receiver_callback() => {
            (&property.name, property.optional)
        }
        TsInterfaceMember::Method(method)
            if method.return_type.contains_receiver_callback()
                || method
                    .params
                    .iter()
                    .any(|param| param.ty.contains_receiver_callback()) =>
        {
            (&method.name, false)
        }
        _ => return None,
    };
    Some(TsUnsupportedMember {
        source: source.clone(),
        optional_property,
        reason: "ts_bindgen.unsupported_callback_parameters",
        detail: "generic, variadic, and receiver callbacks require an explicit adapter".into(),
    })
}

/// Neutral TypeScript declaration accepted by the generator.
///
/// Inputs:
/// - Extracted from top-level TypeScript declarations.
///
/// Output:
/// - Currently supports interface declarations required by the DOM fixture.
///
/// Transformation:
/// - Gives unsupported declaration kinds a clear adapter boundary until later
///   roadmap slices add them deliberately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) enum TsDeclaration {
    Interface(Box<TsInterfaceDeclaration>),
    TypeAlias(Box<TsTypeAliasDeclaration>),
    Unsupported(TsUnsupportedDeclaration),
}

/// Neutral TypeScript declaration skipped during parsing.
///
/// Inputs:
/// - Produced when a top-level TypeScript declaration is outside the current
///   generated binding surface.
///
/// Output:
/// - Source label, stable reason code, and detail text consumed by generated
///   skip manifests.
///
/// Transformation:
/// - Makes broad standard-library generation auditable: top-level declarations
///   that are not emitted must be justified rather than silently ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsUnsupportedDeclaration {
    pub(in crate::commands::bind) source: String,
    pub(in crate::commands::bind) reason: &'static str,
    pub(in crate::commands::bind) detail: String,
}

/// Neutral TypeScript interface declaration.
///
/// Inputs:
/// - Extracted from an Oxc `TSInterfaceDeclaration`.
///
/// Output:
/// - Interface name and supported members.
///
/// Transformation:
/// - Preserves source-level member order while dropping parser-only span and
///   scope metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsInterfaceDeclaration {
    pub(in crate::commands::bind) parents: Vec<TsTypeRef>,
    pub(in crate::commands::bind) plain_record: bool,
    // A projected TypeScript object type or mapped type can supply implicit index signatures.
    pub(in crate::commands::bind) implicit_index_signatures: bool,
    pub(in crate::commands::bind) structural_record: bool,
    pub(in crate::commands::bind) partial_projection: Option<bool>,
    pub(in crate::commands::bind) constructor_object_bounds: Vec<String>,
    pub(in crate::commands::bind) raw_record_constructor: bool,
    pub(in crate::commands::bind) type_constraints: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) alias: Option<TsInterfaceAlias>,
    pub(in crate::commands::bind) namespace: String,
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) doc: Option<String>,
    pub(in crate::commands::bind) type_params: Vec<String>,
    pub(in crate::commands::bind) type_defaults: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) members: Vec<TsInterfaceMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) enum TsInterfaceAlias {
    Callable {
        fallback: TsParseError,
        optional_callback: Option<TsTypeRef>,
    },
    Object {
        fallback: TsParseError,
    },
    PrivateSymbolRecord {
        keys: Vec<String>,
        fallback: TsParseError,
    },
    ReceiverFunction {
        arity: usize,
        returns_void: bool,
        variadic: bool,
        fallback: TsParseError,
    },
}

impl TsInterfaceAlias {
    pub(in crate::commands::bind) fn fallback(&self) -> &TsParseError {
        match self {
            Self::Callable {
                fallback: error, ..
            }
            | Self::Object {
                fallback: error, ..
            }
            | Self::PrivateSymbolRecord {
                fallback: error, ..
            }
            | Self::ReceiverFunction {
                fallback: error, ..
            } => error,
        }
    }
}

/// Neutral TypeScript type-alias declaration.
///
/// Inputs:
/// - Extracted from a top-level or namespace-local Oxc type alias.
///
/// Output:
/// - Alias namespace, source name, type parameters, and target type reference.
///
/// Transformation:
/// - Keeps namespace aliases in the same generator-owned model as interfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsTypeAliasDeclaration {
    pub(in crate::commands::bind) dependent_record: bool,
    /// An open record intersection with projected fields and exclusive cases.
    pub(in crate::commands::bind) open_exclusive_record: bool,
    /// A constructor for the supported input domain of a checked type query.
    pub(in crate::commands::bind) query_record_constructor: bool,
    /// All fields of a closed interface application with checked source bounds.
    pub(in crate::commands::bind) specialized_record_fields:
        Option<Vec<crate::commands::bind::ts_type_mapping::TsRecordField>>,
    /// A checked constructor shape for a dependent record alias that keeps its declared type.
    pub(in crate::commands::bind) closed_record_union: Option<TsTypeRef>,
    pub(in crate::commands::bind) record_selection: bool,
    pub(in crate::commands::bind) record_fields:
        Vec<crate::commands::bind::ts_type_mapping::TsRecordField>,
    pub(in crate::commands::bind) record_getters:
        Vec<crate::commands::bind::ts_type_mapping::TsRecordField>,
    pub(in crate::commands::bind) imported: bool,
    pub(in crate::commands::bind) host_record: bool,
    pub(in crate::commands::bind) method_query: Option<TsCheckedMethodQuery>,
    pub(in crate::commands::bind) indexed_methods: Vec<TsMethodDeclaration>,
    pub(in crate::commands::bind) projected_properties: Vec<TsPropertyDeclaration>,
    pub(in crate::commands::bind) type_constraints: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) namespace: String,
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) doc: Option<String>,
    pub(in crate::commands::bind) record_field_docs: Vec<(String, String)>,
    pub(in crate::commands::bind) type_params: Vec<String>,
    pub(in crate::commands::bind) type_defaults: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) ty: TsTypeRef,
}

impl TsTypeAliasDeclaration {
    pub(in crate::commands::bind) fn checked_record_bounds(&self) -> Option<Vec<String>> {
        let mut parameters = Vec::new();
        for (name, bound) in self.type_params.iter().zip(&self.type_constraints) {
            if let Some(bound) = bound {
                if !bound.is_string_record_bound() {
                    return None;
                }
                parameters.push(name.clone());
            }
        }
        Some(parameters)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsCheckedMethodQuery {
    pub(in crate::commands::bind) receiver: TsTypeRef,
    pub(in crate::commands::bind) method: TsMethodDeclaration,
    pub(super) declared_parameters: Vec<TsParameterDeclaration>,
}

impl TsCheckedMethodQuery {
    pub(in crate::commands::bind) fn callback_type(&self) -> TsTypeRef {
        TsTypeRef::Callback {
            params: self
                .method
                .params
                .iter()
                .map(|parameter| {
                    if !parameter.optional {
                        return parameter.ty.clone();
                    }
                    let mut alternatives = match &parameter.ty {
                        TsTypeRef::Union(alternatives) => alternatives.clone(),
                        ty => vec![ty.clone()],
                    };
                    if !alternatives.contains(&TsTypeRef::Undefined) {
                        alternatives.push(TsTypeRef::Undefined);
                    }
                    TsTypeRef::Union(alternatives)
                })
                .collect(),
            return_type: Box::new(self.method.return_type.clone()),
        }
    }
}

impl TsMethodDeclaration {
    pub(in crate::commands::bind) fn index(
        name: String,
        key: TsTypeRef,
        value: TsTypeRef,
        readonly: bool,
        doc: Option<String>,
    ) -> Self {
        Self {
            name,
            call_kind: TsCallKind::Index { readonly },
            doc,
            fixed_key: None,
            fixed_key_prefix: Vec::new(),
            partial: false,
            optional: false,
            explicit_this: false,
            const_type_params: Vec::new(),
            type_params: Vec::new(),
            type_constraints: Vec::new(),
            type_defaults: Vec::new(),
            params: vec![TsParameterDeclaration {
                name: "key".into(),
                optional: false,
                rest: false,
                ty: key,
            }],
            return_type: value,
        }
    }

    pub(in crate::commands::bind) fn application_input(
        &self,
    ) -> Option<(
        &String,
        crate::support::js_binding_registry::MethodApplicationArgument,
    )> {
        use crate::support::js_binding_registry::MethodApplicationArgument::{Type, Value};
        let ([input], [Some(_)]) = (
            self.type_params.as_slice(),
            self.type_constraints.as_slice(),
        ) else {
            return None;
        };
        if self.call_kind != TsCallKind::Method
            || self.explicit_this
            || self.optional
            || self.fixed_key.is_some()
            || self.params.iter().any(|parameter| parameter.rest)
        {
            return None;
        }
        let is_input = |ty: &TsTypeRef| matches!(ty, TsTypeRef::Named(name) if name == input);
        if let [parameter] = self.params.as_slice() {
            let takes_input = is_input(&parameter.ty)
                || matches!(&parameter.ty, TsTypeRef::Intersection(parts) if parts.iter().any(is_input));
            if takes_input && !parameter.optional {
                return Some((input, Value));
            }
        }
        (matches!(&self.return_type, TsTypeRef::Generic { args, .. } if matches!(args.as_slice(), [argument] if is_input(argument)))
            && self.params.iter().all(|param| !mentions_type_parameter(&param.ty, input)))
        .then_some((input, Type))
    }
}

pub(in crate::commands::bind) fn mentions_type_parameter(ty: &TsTypeRef, parameter: &str) -> bool {
    fn visit(ty: &mut TsTypeRef, parameter: &str, found: &mut bool) {
        if matches!(ty, TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } if name == parameter)
        {
            *found = true;
        } else if !*found {
            ty.for_each_child_mut(|child| visit(child, parameter, found));
        }
    }
    let mut found = false;
    visit(&mut ty.clone(), parameter, &mut found);
    found
}

/// Neutral TypeScript interface member.
///
/// Inputs:
/// - Extracted from Oxc property and method signatures.
///
/// Output:
/// - Either a property or method contract for later Terlan wrapper generation.
///
/// Transformation:
/// - Separates field-like DOM properties from callable DOM methods before type
///   mapping or name conversion occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) enum TsInterfaceMember {
    Property(TsPropertyDeclaration),
    Method(TsMethodDeclaration),
    Unsupported(TsUnsupportedMember),
}

/// Neutral TypeScript interface member skipped during parsing.
///
/// Inputs:
/// - Produced when Oxc parses a member shape that the current generator cannot
///   preserve safely.
///
/// Output:
/// - Source label, stable reason code, and detail text consumed by the DOM
///   mapping stage.
///
/// Transformation:
/// - Keeps broad TypeScript library generation non-fatal while still recording
///   every unsupported member in generated skip manifests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsUnsupportedMember {
    pub(in crate::commands::bind) source: String,
    pub(in crate::commands::bind) optional_property: bool,
    pub(in crate::commands::bind) reason: &'static str,
    pub(in crate::commands::bind) detail: String,
}

/// Neutral TypeScript interface property.
///
/// Inputs:
/// - Extracted from a named Oxc `TSPropertySignature`.
///
/// Output:
/// - Name, readonly flag, optional flag, and neutral type reference.
///
/// Transformation:
/// - Converts optional syntax into metadata while preserving nullability inside
///   the type reference itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsPropertyDeclaration {
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) computed_key: Option<String>,
    pub(in crate::commands::bind) doc: Option<String>,
    pub(in crate::commands::bind) readonly: bool,
    pub(in crate::commands::bind) optional: bool,
    pub(in crate::commands::bind) ty: TsTypeRef,
}

pub(super) fn computed_property_skip(optional: bool) -> TsUnsupportedMember {
    TsUnsupportedMember {
        source: "property".into(),
        optional_property: optional,
        reason: "ts_bindgen.unsupported_property_key",
        detail: "only static identifier and string-literal property keys are supported".into(),
    }
}

/// Neutral TypeScript interface method.
///
/// Inputs:
/// - Extracted from a named Oxc `TSMethodSignature`.
///
/// Output:
/// - Name, optional flag, parameters, and return type.
///
/// Transformation:
/// - Keeps method signatures independent from future receiver-function wrapper
///   generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsMethodDeclaration {
    pub(in crate::commands::bind) call_kind: TsCallKind,
    pub(in crate::commands::bind) explicit_this: bool,
    pub(in crate::commands::bind) const_type_params: Vec<String>,
    pub(in crate::commands::bind) fixed_key: Option<String>,
    pub(in crate::commands::bind) fixed_key_prefix: Vec<String>,
    pub(in crate::commands::bind) partial: bool,
    pub(in crate::commands::bind) type_params: Vec<String>,
    pub(in crate::commands::bind) type_constraints: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) type_defaults: Vec<Option<TsTypeRef>>,
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) doc: Option<String>,
    pub(in crate::commands::bind) optional: bool,
    pub(in crate::commands::bind) params: Vec<TsParameterDeclaration>,
    pub(in crate::commands::bind) return_type: TsTypeRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands::bind) enum TsCallKind {
    Method,
    ModuleFunction,
    ModuleValue,
    Predicate { subject: usize },
    Call,
    GuardedCall,
    NonconstructibleCall,
    UnionCall,
    Construct,
    ClassConstruct,
    Index { readonly: bool },
    IndexSet,
    TuplePack,
    RecordEntries,
    ReceiverFactory { returns_void: bool, variadic: bool },
    ReceiverCall { variadic: bool },
    RecordNarrow,
    RecordKeyNarrow,
    StringNarrow,
    PrimitiveNarrow,
    ArrayNarrow,
    Identity,
}

impl TsCallKind {
    pub(in crate::commands::bind) fn is_module_export(self) -> bool {
        matches!(self, Self::ModuleFunction | Self::ModuleValue)
    }
}

/// Neutral TypeScript method parameter.
///
/// Inputs:
/// - Extracted from Oxc formal parameters in TypeScript signatures.
///
/// Output:
/// - Name, optional flag, and neutral type reference.
///
/// Transformation:
/// - Rejects destructured/rest parameter shapes until the generator can map
///   them without losing source semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsParameterDeclaration {
    pub(in crate::commands::bind) name: String,
    pub(in crate::commands::bind) optional: bool,
    pub(in crate::commands::bind) rest: bool,
    pub(in crate::commands::bind) ty: TsTypeRef,
}

/// Stable parser adapter error.
///
/// Inputs:
/// - Produced by Oxc parse failures or unsupported generator model shapes.
///
/// Output:
/// - Reason code and human-readable message for focused tests and future
///   binding manifests.
///
/// Transformation:
/// - Converts parser diagnostics and unsupported AST branches into deterministic
///   generator-contract failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::bind) struct TsParseError {
    pub(in crate::commands::bind) reason: &'static str,
    pub(in crate::commands::bind) message: String,
}

/// Parses TypeScript declarations into the generator-owned neutral model.
///
/// Inputs:
/// - `source`: `.d.ts` source text.
///
/// Output:
/// - `Ok(TsDeclarationFile)` when Oxc accepts the source and all encountered
///   declarations are supported by the current adapter.
/// - `Err(TsParseError)` when Oxc rejects the source or the adapter reaches an
///   unsupported declaration/member/type shape.
///
/// Transformation:
/// - Parses with Oxc using TypeScript-definition source mode, then walks only
///   the stable subset needed by the first `std.js.Dom` generator slice.
pub(in crate::commands::bind) fn parse_ts_declaration_file(
    source: &str,
) -> Result<TsDeclarationFile, TsParseError> {
    let allocator = oxc_allocator::Allocator::default();
    let source_type = oxc_span::SourceType::d_ts();
    let parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
    if !parsed.errors.is_empty() {
        return Err(TsParseError {
            reason: "ts_bindgen.parse_failed",
            message: format!("{:?}", parsed.errors),
        });
    }

    let mut declarations = Vec::new();
    let mut imports = std::collections::BTreeSet::new();
    for statement in &parsed.program.body {
        if let Statement::ImportDeclaration(import) = statement {
            for specifier in import.specifiers.iter().flatten() {
                use oxc_ast::ast::ImportDeclarationSpecifier;
                let local = match specifier {
                    ImportDeclarationSpecifier::ImportSpecifier(specifier) => &specifier.local,
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                        &specifier.local
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                        &specifier.local
                    }
                };
                imports.insert(local.name.as_str());
            }
        }
        declarations.extend(parse_top_level_statement(
            source,
            &parsed.program.comments,
            statement,
        )?);
    }

    // Mark imported aliases so the declaration graph must resolve them before
    // mapping. A standalone parse cannot invent their public type contracts.
    for declaration in &mut declarations {
        if let TsDeclaration::TypeAlias(alias) = declaration {
            let imported = match &alias.ty {
                TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => {
                    imports.contains(name.as_str()) && !alias.type_params.contains(name)
                }
                _ => false,
            };
            if imported {
                alias.imported = true;
            }
        }
    }

    Ok(TsDeclarationFile {
        declarations,
        module_specifiers: Default::default(),
        method_applications: Vec::new(),
        method_programs: Default::default(),
        primitive_literals: Vec::new(),
        indexed_receiver_lookups: Vec::new(),
        type_programs: Default::default(),
        computed_aliases: Default::default(),
    })
}

/// Converts one top-level Oxc statement into a neutral declaration.
///
/// Inputs:
/// - `statement`: Oxc program statement from a `.d.ts` input.
///
/// Output:
/// - Supported interface declarations or explicit unsupported declaration rows.
///
/// Transformation:
/// - Admits TypeScript interfaces for generation and records all other
///   top-level declarations as skip-manifest entries.
fn parse_top_level_statement(
    source: &str,
    comments: &[Comment],
    statement: &Statement<'_>,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    match statement {
        Statement::TSInterfaceDeclaration(interface) => {
            parse_interface(source, comments, "", interface)
                .map(|declaration| vec![TsDeclaration::Interface(Box::new(declaration))])
        }
        Statement::VariableDeclaration(variable) => Ok(vec![unsupported_declaration(
            top_level_variable_source(variable),
            "ts_bindgen.unsupported_top_level_variable",
            "top-level variables and constructors are not emitted yet",
        )]),
        Statement::TSTypeAliasDeclaration(alias) => Ok(vec![parse_type_alias_declaration(
            source, comments, "", alias,
        )]),
        Statement::TSEnumDeclaration(enumeration) => Ok(vec![unsupported_declaration(
            enumeration.id.name.as_str(),
            "ts_bindgen.unsupported_top_level_enum",
            "TypeScript enums are not emitted yet",
        )]),
        Statement::TSModuleDeclaration(module) => {
            parse_module_declaration(source, comments, "", module)
        }
        Statement::TSGlobalDeclaration(global) => {
            parse_module_block(source, comments, "", &global.body)
        }
        Statement::TSImportEqualsDeclaration(_) => Ok(vec![unsupported_declaration(
            "import_equals",
            "ts_bindgen.unsupported_top_level_import_equals",
            "TypeScript import-equals declarations are not emitted yet",
        )]),
        Statement::ImportDeclaration(import) => Ok(vec![unsupported_declaration(
            &top_level_import_source(import),
            "ts_bindgen.unsupported_top_level_import",
            "TypeScript imports are not emitted yet",
        )]),
        Statement::ExportNamedDeclaration(export) if export.declaration.is_some() => {
            parse_exported_declaration(
                source,
                comments,
                "",
                export.declaration.as_ref().expect("checked declaration"),
                export.span,
            )
        }
        Statement::ExportDefaultDeclaration(export) => {
            let mut declarations = match &export.declaration {
                oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    super::classes::parse_class(source, comments, "", class)?
                }
                oxc_ast::ast::ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                    vec![TsDeclaration::Interface(Box::new(parse_interface(
                        source, comments, "", interface,
                    )?))]
                }
                _ => vec![unsupported_declaration(
                    "export_default",
                    "ts_bindgen.unsupported_top_level_export",
                    "only named class/interface default exports are supported",
                )],
            };
            prepend_declaration_jsdoc(
                &mut declarations,
                leading_jsdoc(source, comments, export.span),
            );
            Ok(declarations)
        }
        Statement::ExportAllDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::TSExportAssignment(_)
        | Statement::TSNamespaceExportDeclaration(_) => Ok(unsupported_declaration(
            "export",
            "ts_bindgen.unsupported_top_level_export",
            "TypeScript exports are not emitted yet",
        ))
        .map(|declaration| vec![declaration]),
        Statement::FunctionDeclaration(function) => Ok(vec![unsupported_declaration(
            function
                .id
                .as_ref()
                .map(|id| id.name.as_str())
                .unwrap_or("function"),
            "ts_bindgen.unsupported_top_level_function",
            "top-level functions are not emitted yet",
        )]),
        Statement::ClassDeclaration(class) => {
            super::classes::parse_class(source, comments, "", class)
        }
        other => Ok(vec![unsupported_declaration(
            top_level_statement_label(other),
            "ts_bindgen.unsupported_top_level_statement",
            "statement is outside the TypeScript declaration binding surface",
        )]),
    }
}

fn parse_exported_declaration(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    declaration: &Declaration<'_>,
    export_span: Span,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    let mut declarations = parse_nested_declaration(source, comments, namespace, declaration)?;
    if declaration.span().start != export_span.start
        && matches!(
            declaration,
            Declaration::TSInterfaceDeclaration(_)
                | Declaration::TSTypeAliasDeclaration(_)
                | Declaration::ClassDeclaration(_)
        )
    {
        prepend_declaration_jsdoc(
            &mut declarations,
            leading_jsdoc(source, comments, export_span),
        );
    }
    Ok(declarations)
}

fn prepend_declaration_jsdoc(declarations: &mut [TsDeclaration], doc: Option<String>) {
    if let Some(doc) = doc {
        for declaration in declarations {
            let target = match declaration {
                TsDeclaration::Interface(interface) => &mut interface.doc,
                TsDeclaration::TypeAlias(alias) => &mut alias.doc,
                TsDeclaration::Unsupported(_) => continue,
            };
            *target = join_jsdoc(Some(doc.clone()), target.take());
        }
    }
}

/// Converts one Oxc declaration inside an exported namespace into neutral declarations.
///
/// Inputs:
/// - `declaration`: Oxc declaration nested under a TypeScript module block.
/// - `namespace`: dot-separated namespace accumulated from parent modules.
///
/// Output:
/// - Supported interfaces and aliases, nested module declarations, or skip rows.
///
/// Transformation:
/// - Preserves real declaration namespaces so `declare global { export
///   namespace ng { type X = Y } }` can generate `*.ng.X` bindings.
fn parse_nested_declaration(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    declaration: &Declaration<'_>,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    match declaration {
        Declaration::TSInterfaceDeclaration(interface) => {
            parse_interface(source, comments, namespace, interface)
                .map(|declaration| vec![TsDeclaration::Interface(Box::new(declaration))])
        }
        Declaration::TSTypeAliasDeclaration(alias) => Ok(vec![parse_type_alias_declaration(
            source, comments, namespace, alias,
        )]),
        Declaration::TSModuleDeclaration(module) => {
            parse_module_declaration(source, comments, namespace, module)
        }
        Declaration::VariableDeclaration(variable) => Ok(vec![unsupported_declaration(
            &qualified_source(namespace, top_level_variable_source(variable)),
            "ts_bindgen.unsupported_top_level_variable",
            "top-level variables and constructors are not emitted yet",
        )]),
        Declaration::FunctionDeclaration(function) => Ok(vec![unsupported_declaration(
            &qualified_source(
                namespace,
                function
                    .id
                    .as_ref()
                    .map(|id| id.name.as_str())
                    .unwrap_or("function"),
            ),
            "ts_bindgen.unsupported_top_level_function",
            "top-level functions are not emitted yet",
        )]),
        Declaration::ClassDeclaration(class) => {
            super::classes::parse_class(source, comments, namespace, class)
        }
        Declaration::TSEnumDeclaration(enumeration) => Ok(vec![unsupported_declaration(
            &qualified_source(namespace, enumeration.id.name.as_str()),
            "ts_bindgen.unsupported_top_level_enum",
            "TypeScript enums are not emitted yet",
        )]),
        Declaration::TSGlobalDeclaration(global) => {
            parse_module_block(source, comments, namespace, &global.body)
        }
        Declaration::TSImportEqualsDeclaration(_) => Ok(vec![unsupported_declaration(
            &qualified_source(namespace, "import_equals"),
            "ts_bindgen.unsupported_top_level_import_equals",
            "TypeScript import-equals declarations are not emitted yet",
        )]),
    }
}

/// Converts one TypeScript module or namespace declaration.
///
/// Inputs:
/// - `module`: Oxc TypeScript module declaration.
/// - `namespace`: parent namespace accumulated from outer modules.
///
/// Output:
/// - Nested declarations under the combined namespace, or a skip row for empty
///   unsupported ambient modules.
///
/// Transformation:
/// - Recurses through Oxc module blocks and dotted namespace declarations.
fn parse_module_declaration(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    module: &oxc_ast::ast::TSModuleDeclaration<'_>,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    let module_name = top_level_module_source(module);
    let namespace = qualified_source(namespace, module_name);
    let Some(body) = &module.body else {
        return Ok(vec![unsupported_declaration(
            &namespace,
            "ts_bindgen.unsupported_top_level_module",
            "ambient TypeScript modules without bodies are not emitted yet",
        )]);
    };
    match body {
        TSModuleDeclarationBody::TSModuleDeclaration(module) => {
            parse_module_declaration(source, comments, &namespace, module)
        }
        TSModuleDeclarationBody::TSModuleBlock(block) if block.body.is_empty() => {
            Ok(vec![unsupported_declaration(
                &namespace,
                "ts_bindgen.unsupported_top_level_module",
                "empty TypeScript namespaces are not emitted yet",
            )])
        }
        TSModuleDeclarationBody::TSModuleBlock(block) => {
            parse_module_block(source, comments, &namespace, block)
        }
    }
}

/// Converts statements inside one TypeScript namespace block.
///
/// Inputs:
/// - `block`: Oxc TypeScript module block.
/// - `namespace`: dot-separated namespace for declarations inside the block.
///
/// Output:
/// - Flattened neutral declarations under `namespace`.
///
/// Transformation:
/// - Handles exported namespace members by unwrapping their nested declaration
///   while keeping unsupported re-export lists explicit.
fn parse_module_block(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    block: &oxc_ast::ast::TSModuleBlock<'_>,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    let mut declarations = Vec::new();
    for statement in &block.body {
        match statement {
            Statement::ExportNamedDeclaration(export) => {
                if let Some(declaration) = &export.declaration {
                    declarations.extend(parse_exported_declaration(
                        source,
                        comments,
                        namespace,
                        declaration,
                        export.span,
                    )?);
                } else {
                    declarations.push(unsupported_declaration(
                        &qualified_source(namespace, "export"),
                        "ts_bindgen.unsupported_top_level_export",
                        "TypeScript export lists are not emitted yet",
                    ));
                }
            }
            Statement::TSInterfaceDeclaration(interface) => {
                declarations.push(TsDeclaration::Interface(Box::new(parse_interface(
                    source, comments, namespace, interface,
                )?)));
            }
            Statement::TSTypeAliasDeclaration(alias) => {
                declarations.push(parse_type_alias_declaration(
                    source, comments, namespace, alias,
                ));
            }
            Statement::TSModuleDeclaration(module) => {
                declarations.extend(parse_module_declaration(
                    source, comments, namespace, module,
                )?);
            }
            other => declarations.extend(parse_top_level_statement(source, comments, other)?),
        }
    }
    Ok(declarations)
}

/// Returns `name` under `namespace` when a namespace is present.
fn qualified_source(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_string()
    } else {
        format!("{namespace}.{name}")
    }
}

/// Returns a stable source label for an unsupported top-level variable.
///
/// Inputs:
/// - `variable`: parsed Oxc variable declaration.
///
/// Output:
/// - Borrowed simple binding name when the declaration has exactly one named
///   binding, otherwise the coarse `variable` label.
///
/// Transformation:
/// - Makes generated skip manifests reviewable for normal declaration files
///   while keeping destructuring and multi-bind declarations conservative.
fn top_level_variable_source<'a>(variable: &'a oxc_ast::ast::VariableDeclaration<'a>) -> &'a str {
    if variable.declarations.len() != 1 {
        return "variable";
    }
    match &variable.declarations[0].id {
        BindingPattern::BindingIdentifier(id) => id.name.as_str(),
        BindingPattern::ObjectPattern(_)
        | BindingPattern::ArrayPattern(_)
        | BindingPattern::AssignmentPattern(_) => "variable",
    }
}

/// Returns a stable source label for an unsupported ambient module.
///
/// Inputs:
/// - `module`: parsed Oxc TypeScript module declaration.
///
/// Output:
/// - Module identifier, quoted module string, or coarse `module` label.
///
/// Transformation:
/// - Preserves the declared module name in skip manifests without exposing Oxc
///   debug formatting.
fn top_level_module_source<'a>(module: &'a oxc_ast::ast::TSModuleDeclaration<'a>) -> &'a str {
    match &module.id {
        oxc_ast::ast::TSModuleDeclarationName::Identifier(id) => id.name.as_str(),
        oxc_ast::ast::TSModuleDeclarationName::StringLiteral(literal) => literal.value.as_str(),
    }
}

/// Builds a neutral unsupported declaration.
///
/// Inputs:
/// - `source`: source declaration label.
/// - `reason`: stable skip reason code.
/// - `detail`: human-readable skip detail.
///
/// Output:
/// - Unsupported declaration row.
///
/// Transformation:
/// - Wraps top-level parser skips in the same neutral declaration stream as
///   supported interfaces.
fn unsupported_declaration(source: &str, reason: &'static str, detail: &str) -> TsDeclaration {
    TsDeclaration::Unsupported(TsUnsupportedDeclaration {
        source: source.to_string(),
        reason,
        detail: detail.to_string(),
    })
}

/// Returns a stable label for an unsupported top-level statement.
///
/// Inputs:
/// - `statement`: Oxc statement.
///
/// Output:
/// - Stable coarse statement label.
///
/// Transformation:
/// - Avoids debug-formatting parser internals in generated skip manifests.
fn top_level_statement_label(statement: &Statement<'_>) -> &'static str {
    match statement {
        Statement::BlockStatement(_) => "block",
        Statement::BreakStatement(_) => "break",
        Statement::ContinueStatement(_) => "continue",
        Statement::DebuggerStatement(_) => "debugger",
        Statement::DoWhileStatement(_) => "do_while",
        Statement::EmptyStatement(_) => "empty",
        Statement::ExpressionStatement(_) => "expression",
        Statement::ForInStatement(_) => "for_in",
        Statement::ForOfStatement(_) => "for_of",
        Statement::ForStatement(_) => "for",
        Statement::IfStatement(_) => "if",
        Statement::LabeledStatement(_) => "labeled",
        Statement::ReturnStatement(_) => "return",
        Statement::SwitchStatement(_) => "switch",
        Statement::ThrowStatement(_) => "throw",
        Statement::TryStatement(_) => "try",
        Statement::WhileStatement(_) => "while",
        Statement::WithStatement(_) => "with",
        Statement::VariableDeclaration(_) => "variable",
        Statement::FunctionDeclaration(_) => "function",
        Statement::ClassDeclaration(_) => "class",
        Statement::TSTypeAliasDeclaration(_) => "type_alias",
        Statement::TSInterfaceDeclaration(_) => "interface",
        Statement::TSEnumDeclaration(_) => "enum",
        Statement::TSModuleDeclaration(_) | Statement::TSGlobalDeclaration(_) => "module",
        Statement::TSImportEqualsDeclaration(_) => "import_equals",
        Statement::ImportDeclaration(_) => "import",
        Statement::ExportAllDeclaration(_) => "export_all",
        Statement::ExportDefaultDeclaration(_) => "export_default",
        Statement::ExportNamedDeclaration(_) => "export_named",
        Statement::TSExportAssignment(_) => "export_assignment",
        Statement::TSNamespaceExportDeclaration(_) => "namespace_export",
    }
}

/// Returns a stable source label for an unsupported TypeScript import.
fn top_level_import_source(import: &oxc_ast::ast::ImportDeclaration<'_>) -> String {
    format!("import:{}", import.source.value.as_str())
}

/// Converts one Oxc interface declaration into the neutral model.
///
/// Inputs:
/// - `interface`: parsed Oxc TypeScript interface declaration.
///
/// Output:
/// - `Ok(TsInterfaceDeclaration)` for supported named members.
/// - `Err(TsParseError)` when a member uses an unsupported signature shape.
///
/// Transformation:
/// - Copies the interface name and delegates member conversion while preserving
///   source member order.
fn parse_interface(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    interface: &oxc_ast::ast::TSInterfaceDeclaration<'_>,
) -> Result<TsInterfaceDeclaration, TsParseError> {
    let mut members = interface
        .body
        .body
        .iter()
        .map(|member| parse_interface_member(source, comments, member))
        .collect::<Vec<_>>();
    let mut parents = Vec::new();
    for parent in &interface.extends {
        super::classes::add_parent(
            &parent.expression,
            parent.type_arguments.as_deref(),
            &mut parents,
            &mut members,
        );
    }

    Ok(TsInterfaceDeclaration {
        parents,
        alias: None,
        partial_projection: None,
        constructor_object_bounds: object_constructor_bounds(interface.type_parameters.as_deref()),
        type_constraints: type_parameter_constraints(interface.type_parameters.as_deref()),
        raw_record_constructor: false,
        implicit_index_signatures: false,
        structural_record: interface
            .body
            .body
            .iter()
            .all(|member| matches!(member, oxc_ast::ast::TSSignature::TSPropertySignature(_))),
        plain_record: interface.extends.is_empty()
            && interface.type_parameters.as_ref().is_none_or(|parameters| {
                parameters
                    .params
                    .iter()
                    .all(|parameter| parameter.constraint.is_none() && parameter.default.is_none())
            }),
        namespace: namespace.to_string(),
        name: interface.id.name.to_string(),
        doc: leading_jsdoc(source, comments, interface.span),
        type_params: parse_type_parameter_names(interface.type_parameters.as_deref()),
        type_defaults: parse_type_parameter_defaults(interface.type_parameters.as_deref()),
        members,
    })
}

/// Converts one Oxc type alias declaration into the neutral model.
///
/// Inputs:
/// - `alias`: parsed Oxc TypeScript type alias.
/// - `namespace`: namespace accumulated from surrounding module declarations.
///
/// Output:
/// - Neutral alias declaration.
///
/// Transformation:
/// - Preserves alias docs, generic parameter names, and target type shape for
///   generated Terlan type aliases.
fn parse_type_alias(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    alias: &oxc_ast::ast::TSTypeAliasDeclaration<'_>,
) -> Result<TsTypeAliasDeclaration, TsParseError> {
    Ok(TsTypeAliasDeclaration {
        dependent_record: false,
        open_exclusive_record: false,
        query_record_constructor: false,
        specialized_record_fields: None,
        closed_record_union: None,
        record_selection: false,
        record_fields: Vec::new(),
        record_getters: Vec::new(),
        host_record: false,
        method_query: None,
        indexed_methods: Vec::new(),
        projected_properties: Vec::new(),
        imported: false,
        type_constraints: type_parameter_constraints(alias.type_parameters.as_deref()),
        namespace: namespace.to_string(),
        name: alias.id.name.to_string(),
        doc: leading_jsdoc(source, comments, alias.span),
        record_field_docs: record_field_docs(source, comments, &alias.type_annotation),
        type_params: parse_type_parameter_names(alias.type_parameters.as_deref()),
        type_defaults: parse_type_parameter_defaults(alias.type_parameters.as_deref()),
        ty: match &alias.type_annotation {
            oxc_ast::ast::TSType::TSConstructorType(constructor) if constructor.r#abstract => {
                super::types::parse_constructor_type(constructor)
            }
            TSType::TSFunctionType(callback)
                if callback
                    .params
                    .items
                    .iter()
                    .any(|parameter| parameter.optional) =>
            {
                return Err(unsupported(
                    "ts_bindgen.unsupported_callback_parameters",
                    "standalone optional callbacks use a checked call operation",
                ));
            }
            ty => {
                let brand = alias
                    .type_parameters
                    .is_none()
                    .then(|| super::types::parse_branded_primitive(ty, alias.id.name.as_str()))
                    .flatten();
                match brand {
                    Some(brand) => brand,
                    None => parse_type(ty)?,
                }
            }
        },
    })
}

fn record_field_docs(source: &str, comments: &[Comment], ty: &TSType<'_>) -> Vec<(String, String)> {
    match ty {
        TSType::TSParenthesizedType(ty) => record_field_docs(source, comments, &ty.type_annotation),
        TSType::TSTypeLiteral(record) => record
            .members
            .iter()
            .filter_map(|member| {
                let oxc_ast::ast::TSSignature::TSPropertySignature(field) = member else {
                    return None;
                };
                let name = super::types::property_key_name(&field.key).ok()?;
                let doc = leading_jsdoc(source, comments, field.span)?;
                Some((name, doc))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Converts one type alias into a supported declaration or a skip row.
///
/// Inputs:
/// - `alias`: parsed TypeScript type alias.
/// - `namespace`: namespace accumulated from surrounding declarations.
///
/// Output:
/// - Supported alias declaration when its target type parses.
/// - Unsupported declaration row when the target type is outside the current
///   generator slice.
///
/// Transformation:
/// - Keeps broad `.d.ts` files generating around complex aliases instead of
///   failing the whole binding run.
fn parse_type_alias_declaration(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    alias: &oxc_ast::ast::TSTypeAliasDeclaration<'_>,
) -> TsDeclaration {
    match parse_type_alias(source, comments, namespace, alias) {
        Ok(alias) => TsDeclaration::TypeAlias(Box::new(alias)),
        Err(err) => {
            if namespace.is_empty() && alias.type_parameters.is_none() {
                if let Some(keys) = super::types::symbol_record_keys(&alias.type_annotation) {
                    return TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
                        parents: Vec::new(),
                        plain_record: false,
                        implicit_index_signatures: true,
                        structural_record: false,
                        partial_projection: None,
                        constructor_object_bounds: Vec::new(),
                        type_constraints: Vec::new(),
                        raw_record_constructor: false,
                        alias: Some(TsInterfaceAlias::PrivateSymbolRecord {
                            keys,
                            fallback: err,
                        }),
                        namespace: String::new(),
                        name: alias.id.name.to_string(),
                        doc: leading_jsdoc(source, comments, alias.span),
                        type_params: Vec::new(),
                        type_defaults: Vec::new(),
                        members: Vec::new(),
                    }));
                }
            }
            let operation = match &alias.type_annotation {
                TSType::TSFunctionType(call) if call.this_param.is_none() => Some((
                    TsCallKind::Call,
                    call.type_parameters.as_deref(),
                    &*call.params,
                    &*call.return_type,
                )),
                TSType::TSConstructorType(call) if !call.r#abstract => Some((
                    TsCallKind::Construct,
                    call.type_parameters.as_deref(),
                    &*call.params,
                    &*call.return_type,
                )),
                _ => None,
            };
            if let Some((kind, generics, params, result)) = operation {
                if let Ok(method) =
                    super::members::call_signature(kind, generics, params, Some(result), None)
                {
                    return TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
                        parents: Vec::new(),
                        plain_record: false,
                        implicit_index_signatures: false,
                        structural_record: false,
                        partial_projection: None,
                        constructor_object_bounds: Vec::new(),
                        type_constraints: type_parameter_constraints(
                            alias.type_parameters.as_deref(),
                        ),
                        raw_record_constructor: false,
                        alias: Some(TsInterfaceAlias::Callable {
                            fallback: err,
                            optional_callback: None,
                        }),
                        namespace: namespace.into(),
                        name: alias.id.name.to_string(),
                        doc: leading_jsdoc(source, comments, alias.span),
                        type_params: parse_type_parameter_names(alias.type_parameters.as_deref()),
                        type_defaults: parse_type_parameter_defaults(
                            alias.type_parameters.as_deref(),
                        ),
                        members: vec![method],
                    }));
                }
            }
            if let Some((parents, members)) =
                object_alias_members(source, comments, &alias.type_annotation)
            {
                return TsDeclaration::Interface(Box::new(TsInterfaceDeclaration {
                    parents,
                    plain_record: false,
                    implicit_index_signatures: matches!(&alias.type_annotation, TSType::TSTypeLiteral(_))
                        && members.iter().all(|member| {
                            matches!(member, TsInterfaceMember::Property(_))
                                || matches!(member, TsInterfaceMember::Method(method)
                                    if !matches!(method.call_kind, TsCallKind::Call | TsCallKind::Construct))
                        }),
                    structural_record: false,
                    partial_projection: None,
                    constructor_object_bounds: Vec::new(),
                    type_constraints: type_parameter_constraints(alias.type_parameters.as_deref()),
                    raw_record_constructor: false,
                    alias: Some(TsInterfaceAlias::Object { fallback: err }),
                    namespace: namespace.into(),
                    name: alias.id.name.to_string(),
                    doc: leading_jsdoc(source, comments, alias.span),
                    type_params: parse_type_parameter_names(alias.type_parameters.as_deref()),
                    type_defaults: parse_type_parameter_defaults(alias.type_parameters.as_deref()),
                    members,
                }));
            }
            TsDeclaration::Unsupported(TsUnsupportedDeclaration {
                source: qualified_source(namespace, alias.id.name.as_str()),
                reason: err.reason,
                detail: err.message,
            })
        }
    }
}

pub(super) fn type_parameter_constraints(
    parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> Vec<Option<TsTypeRef>> {
    parameters
        .into_iter()
        .flat_map(|parameters| &parameters.params)
        .map(|parameter| {
            parameter
                .constraint
                .as_ref()
                .map(super::types::parse_type_operand)
        })
        .collect()
}

/// Extracts the declaration members of an object alias without treating it as a record value.
fn object_alias_members(
    source: &str,
    comments: &[Comment],
    ty: &TSType<'_>,
) -> Option<(Vec<TsTypeRef>, Vec<TsInterfaceMember>)> {
    let parts = match ty {
        TSType::TSIntersectionType(intersection) => intersection.types.as_slice(),
        _ => std::slice::from_ref(ty),
    };
    let mut parents = Vec::new();
    let mut body = None;
    for mut part in parts {
        while let TSType::TSParenthesizedType(parenthesized) = part {
            part = &parenthesized.type_annotation;
        }
        match part {
            TSType::TSTypeLiteral(literal) if body.is_none() => body = Some(&literal.members),
            TSType::TSTypeReference(_) => parents.push(parse_type(part).ok()?),
            _ => return None,
        }
    }
    let members = body?
        .iter()
        .map(|member| parse_interface_member(source, comments, member))
        .collect();
    Some((parents, members))
}

/// Extracts TypeScript interface type parameter names.
///
/// Inputs:
/// - `type_parameters`: optional Oxc type-parameter declaration.
///
/// Output:
/// - Type parameter names in source order.
///
/// Transformation:
/// - Preserves names for Terlan generic declarations.
pub(super) fn parse_type_parameter_names(
    type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> Vec<String> {
    type_parameters
        .map(|type_parameters| {
            type_parameters
                .params
                .iter()
                .map(|parameter| parameter.name.name.to_string())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn parse_const_type_parameter_names(
    parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> Vec<String> {
    parameters
        .into_iter()
        .flat_map(|parameters| &parameters.params)
        .filter(|parameter| parameter.r#const)
        .map(|parameter| parameter.name.name.to_string())
        .collect()
}

pub(super) fn parse_type_parameter_defaults(
    parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> Vec<Option<TsTypeRef>> {
    parameters
        .map(|parameters| {
            parameters
                .params
                .iter()
                .map(|parameter| {
                    parameter
                        .default
                        .as_ref()
                        .and_then(|ty| parse_type(ty).ok())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn object_constructor_bounds(parameters: Option<&TSTypeParameterDeclaration<'_>>) -> Vec<String> {
    let mut bounds = Vec::new();
    for parameter in parameters
        .into_iter()
        .flat_map(|parameters| &parameters.params)
    {
        match parameter.constraint.as_ref() {
            None => {}
            Some(TSType::TSObjectKeyword(_)) => bounds.push(parameter.name.name.to_string()),
            Some(_) => return Vec::new(),
        }
    }
    bounds
}

/// Extracts the leading JSDoc block attached to one TypeScript AST node.
///
/// Inputs:
/// - `source`: original `.d.ts` source text.
/// - `comments`: Oxc comments collected while parsing the source.
/// - `span`: AST span for the declaration or member whose docs should be read.
///
/// Output:
/// - Normalized doc body when a leading JSDoc comment is attached to `span`.
/// - `None` when the node has no leading JSDoc.
///
/// Transformation:
/// - Uses Oxc's comment attachment metadata instead of scanning arbitrary
///   source text, then normalizes the comment body for Terlan block docs.
pub(super) fn leading_jsdoc(source: &str, comments: &[Comment], span: Span) -> Option<String> {
    let before = comments.partition_point(|comment| comment.span.start < span.start);
    let docs = comments[..before]
        .iter()
        .rev()
        .take_while(|comment| comment.attached_to == span.start)
        .filter(|comment| comment.is_jsdoc())
        .filter_map(|comment| normalize_jsdoc(source, *comment))
        .collect::<Vec<_>>();
    docs.into_iter()
        .rev()
        .reduce(|left, right| format!("{left}\n\n{right}"))
}

pub(super) fn join_jsdoc(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) if first != second => Some(format!("{first}\n\n{second}")),
        (first, second) => first.or(second),
    }
}
