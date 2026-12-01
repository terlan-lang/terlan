use super::ts_parser_adapter::{
    TsCallKind, TsDeclaration, TsDeclarationFile, TsInterfaceAlias, TsInterfaceDeclaration,
    TsInterfaceMember, TsMethodDeclaration, TsParameterDeclaration, TsPrimitiveLiteral,
    TsPrimitiveLiteralValue, TsPropertyDeclaration, TsTypeAliasDeclaration,
    TsUnsupportedDeclaration, TsUnsupportedMember,
};
use super::ts_type_mapping::{
    map_ts_result_to_terlan, map_ts_type_to_terlan, TsPrimitiveType, TsRecordField, TsTupleElement,
    TsTypeMapping, TsTypeRef, TsTypeSkip,
};
use crate::support::js_binding_registry::{
    template_index_name, BindingFieldCheck, MethodApplicationArgument, RecordFieldBound,
};
use crate::terlan_hir::source_name_to_terlan_identifier;
use std::collections::{BTreeMap, BTreeSet};

#[path = "ts_conditional_tuple_calls.rs"]
mod conditional_tuple_calls;
#[path = "ts_constructor_aliases.rs"]
mod constructor_aliases;
#[path = "ts_indexed_callbacks.rs"]
mod indexed_callbacks;
#[path = "ts_indexed_records.rs"]
mod indexed_records;
#[path = "ts_key_path_methods.rs"]
mod key_path_methods;
#[path = "ts_keyed_payload_methods.rs"]
mod keyed_payload_methods;
#[path = "ts_keyed_record_views.rs"]
mod keyed_record_views;
#[path = "ts_method_applications.rs"]
mod method_applications;
#[path = "ts_named_record_unions.rs"]
mod named_record_unions;
#[path = "ts_partial_record_methods.rs"]
mod partial_record_methods;
#[path = "ts_record_index_aliases.rs"]
mod record_index_aliases;
#[path = "ts_record_narrowing.rs"]
mod record_narrowing;
#[path = "ts_record_shapes.rs"]
pub(super) mod record_shapes;
#[path = "ts_record_variants.rs"]
mod record_variants;
#[path = "ts_variadic_calls.rs"]
mod variadic_calls;

pub(super) use record_variants::recursive_unions::{
    is_raw_value as is_raw_host_value, raw_value as raw_host_value,
};
use record_variants::{RecordParameterModules, RecordVariant};

/// DOM binding module mapping result.
///
/// Inputs:
/// - Produced from the neutral TypeScript declaration file model.
///
/// Output:
/// - Planned DOM modules plus stable skipped-declaration diagnostics.
///
/// Transformation:
/// - Converts TypeScript interfaces into deterministic `std.js.Dom.*` module
///   plans without writing generated files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomModuleMapping {
    pub(super) modules: Vec<DomModulePlan>,
    pub(super) skipped: Vec<DomSkippedDeclaration>,
    pub(super) method_applications: Vec<crate::support::js_binding_registry::MethodApplication>,
    pub(super) method_programs: BTreeMap<String, super::ts_parser_adapter::MethodProgram>,
    pub(super) indexed_receiver_lookups:
        Vec<crate::support::js_binding_registry::IndexedReceiverLookup>,
    pub(super) receiver_method_aliases: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) receiver_method_overloads: BTreeMap<String, BTreeMap<String, String>>,
    pub(super) module_specifiers: BTreeMap<String, String>,
    pub(super) alias_record_bounds: BTreeMap<String, Option<Vec<String>>>,
    pub(super) record_keys: BTreeMap<String, Vec<String>>,
    pub(super) record_shapes:
        BTreeMap<String, crate::support::js_binding_registry::TypeScriptRecordShape>,
    pub(super) dictionary_shapes:
        BTreeMap<String, crate::support::js_binding_registry::TypeScriptValueShape>,
    pub(super) property_key_records: BTreeSet<String>,
    pub(super) constructor_signatures:
        BTreeMap<String, crate::support::js_binding_registry::TypeScriptConstructorSignature>,
    pub(super) type_programs: BTreeMap<String, super::ts_parser_adapter::TypeProgram>,
}

/// Planned generated DOM module.
///
/// Inputs:
/// - One supported TypeScript interface declaration.
///
/// Output:
/// - Module path, generated output paths, generated test path, default type
///   name, and mapped members.
///
/// Transformation:
/// - Applies Terlan module-layout conventions before concrete file emission
///   exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomModulePlan {
    pub(super) object_type: bool,
    pub(super) constructible: bool,
    pub(super) callback_mixin: bool,
    pub(super) record_parameter: bool,
    pub(super) record_variants: Vec<RecordVariant>,
    pub(super) module_path: String,
    pub(super) source_interface: String,
    pub(super) doc: Option<String>,
    pub(super) type_name: String,
    pub(super) type_params: Vec<String>,
    pub(super) type_constraints: Vec<Option<String>>,
    pub(super) host_parents: Vec<String>,
    pub(super) alias_target: Option<String>,
    pub(super) source_path: String,
    pub(super) interface_path: String,
    pub(super) summary_path: String,
    pub(super) test_path: String,
    pub(super) members: Vec<DomMemberPlan>,
}

impl DomModulePlan {
    pub(super) fn is_esm_module(&self) -> bool {
        self.members.iter().any(|member| {
            matches!(member, DomMemberPlan::Method(method) if method.call_kind.is_module_export())
        })
    }

    /// Required method-only interfaces can supply callbacks on an application object.
    pub(super) fn callback_members(&self) -> Option<Vec<&DomMethodPlan>> {
        if !self.callback_mixin
            || self.alias_target.is_some()
            || !self.type_params.is_empty()
            || self.members.is_empty()
        {
            return None;
        }
        let mut names = BTreeSet::new();
        self.members
            .iter()
            .map(|member| match member {
                DomMemberPlan::Method(method)
                    if !method.optional
                        && !method.partial
                        && method.call_kind == TsCallKind::Method
                        && method.type_params.is_empty()
                        && method.terlan_name != "with_members"
                        && names.insert(method.js_name.as_str())
                        && method
                            .params
                            .iter()
                            .all(|parameter| !parameter.optional && !parameter.rest) =>
                {
                    Some(method.as_ref())
                }
                _ => None,
            })
            .collect()
    }
}

/// Planned generated DOM module member.
///
/// Inputs:
/// - Supported TypeScript interface properties and methods.
///
/// Output:
/// - Property or method plan with Terlan and JavaScript names.
///
/// Transformation:
/// - Preserves JavaScript source names while deriving deterministic Terlan
///   `snake_case` names for the generated API surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DomMemberPlan {
    Property(DomPropertyPlan),
    Method(Box<DomMethodPlan>),
}

/// Planned generated DOM property.
///
/// Inputs:
/// - One TypeScript interface property.
///
/// Output:
/// - Source JS name, Terlan field/method name, readonly/optional metadata, and
///   mapped Terlan type.
///
/// Transformation:
/// - Converts the TypeScript type through the T0.3 mapper before generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomPropertyPlan {
    pub(super) field_projection: Option<PropertyProjection>,
    pub(super) write_supported: bool,
    pub(super) js_name: String,
    pub(super) terlan_name: String,
    pub(super) doc: Option<String>,
    pub(super) readonly: bool,
    pub(super) optional: bool,
    pub(super) undefined_only: bool,
    pub(super) terlan_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PropertyProjection {
    pub(super) fields: Vec<FieldProjection>,
    pub(super) type_bounds: Vec<(String, String)>,
}

impl PropertyProjection {
    pub(super) fn owners(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.fields
            .iter()
            .map(|field| (field.shape.as_str(), field.shape_bound.as_deref()))
            .chain(
                self.type_bounds
                    .iter()
                    .map(|(name, bound)| (name.as_str(), Some(bound.as_str()))),
            )
    }

    fn parameters(&self, bounded: bool) -> Vec<String> {
        let mut parameters = self
            .fields
            .iter()
            .map(|field| field.value.clone())
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        for (name, bound) in self.owners() {
            if seen.insert(name) {
                parameters.push(match bound {
                    Some(bound) if bounded => format!("{name} => {bound}"),
                    _ => name.to_owned(),
                });
            }
        }
        parameters
    }

    pub(super) fn generic_declarations(&self) -> Vec<String> {
        self.parameters(true)
    }

    pub(super) fn type_parameters(&self) -> Vec<String> {
        self.parameters(false)
    }

    pub(super) fn constraint_list(&self) -> String {
        if self.fields.is_empty() {
            return String::new();
        }
        let bounds = self
            .fields
            .iter()
            .map(FieldProjection::constraint)
            .collect::<Vec<_>>();
        format!(" [{}]", bounds.join(", "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FieldProjection {
    pub(super) kind: RecordFieldBound,
    pub(super) shape: String,
    pub(super) shape_bound: Option<String>,
    pub(super) key: FieldKey,
    pub(super) value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FieldKey {
    Literal(String),
    Parameter(String),
    Conditional {
        selected: String,
        required: Vec<String>,
    },
}

impl FieldProjection {
    fn constraint(&self) -> String {
        let literal = |key: &str| {
            format!(
                "Atom[{}]",
                serde_json::to_string(key).expect("serializable record field")
            )
        };
        let key = match &self.key {
            FieldKey::Literal(key) => literal(key),
            FieldKey::Parameter(key) => key.clone(),
            FieldKey::Conditional { selected, required } => {
                let keys = std::iter::once(selected)
                    .chain(required)
                    .map(|key| literal(key))
                    .collect::<Vec<_>>();
                format!("{{{}}}", keys.join(", "))
            }
        };
        format!(
            "{}[{}, {key}, {}]",
            self.kind.canonical_name(),
            self.shape,
            self.value
        )
    }
}

/// Planned generated DOM method.
///
/// Inputs:
/// - One TypeScript interface method.
///
/// Output:
/// - Source JS name, Terlan method name, mapped parameters, and mapped return
///   type.
///
/// Transformation:
/// - Converts all TypeScript types through the T0.3 mapper before generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomMethodPlan {
    pub(super) partial: bool,
    pub(super) explicit_receiver: Option<String>,
    pub(super) fixed_key: Option<String>,
    pub(super) fixed_key_prefix: Vec<String>,
    pub(super) index_template: Option<[String; 2]>,
    pub(super) call_kind: TsCallKind,
    pub(super) type_params: Vec<String>,
    pub(super) type_constraints: Vec<Option<String>>,
    pub(super) callable_bounds: Vec<String>,
    pub(super) record_bounds: Vec<String>,
    pub(super) property_key_bounds: Vec<String>,
    pub(super) object_bounds: Vec<String>,
    pub(super) field_projections: Vec<FieldProjection>,
    pub(super) string_key_bounds: Vec<[String; 2]>,
    pub(super) raw_value_bounds: Vec<String>,
    pub(super) omittable_record: Option<String>,
    pub(super) payload_bound: Option<PayloadBound>,
    pub(super) application: Option<MethodApplicationPlan>,
    pub(super) record_guard: Option<Vec<BindingFieldCheck>>,
    pub(super) string_templates: Option<Vec<Vec<String>>>,
    pub(super) js_name: String,
    pub(super) terlan_name: String,
    pub(super) doc: Option<String>,
    pub(super) optional: bool,
    pub(super) params: Vec<DomParamPlan>,
    pub(super) return_type: String,
    pub(super) undefined_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PayloadBound {
    pub(super) value: String,
    pub(super) omitted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MethodApplicationPlan {
    Open {
        operation: String,
        argument: MethodApplicationArgument,
    },
    Specialization {
        operation: String,
    },
}

impl DomMethodPlan {
    pub(super) fn takes_optional_record(&self) -> bool {
        self.omittable_record.is_some()
            && self
                .params
                .get(1)
                .is_some_and(|parameter| parameter.optional)
    }

    pub(super) fn has_receiver(&self) -> bool {
        !matches!(
            self.call_kind,
            TsCallKind::ModuleFunction
                | TsCallKind::ModuleValue
                | TsCallKind::TuplePack
                | TsCallKind::RecordEntries
                | TsCallKind::StringNarrow
                | TsCallKind::ReceiverFactory { .. }
        )
    }
    pub(super) fn constraint_list(&self, receiver: &str) -> String {
        let mut constraints = self
            .callable_bounds
            .iter()
            .map(|ty| format!("std.js.Callable.Callable[{ty}]"))
            .collect::<Vec<_>>();
        constraints.extend(
            self.record_bounds
                .iter()
                .map(|ty| format!("std.js.Record.StringKeyed[{ty}]")),
        );
        constraints.extend(
            self.property_key_bounds
                .iter()
                .map(|ty| format!("std.js.Record.PropertyKeyed[{ty}]")),
        );
        constraints.extend(
            self.object_bounds
                .iter()
                .map(|ty| format!("std.js.Record.ObjectLike[{ty}]")),
        );
        constraints.extend(
            self.field_projections
                .iter()
                .map(FieldProjection::constraint),
        );
        let key_bound = if matches!(self.call_kind, TsCallKind::IndexSet)
            && self.params.last().is_some_and(|value| {
                value
                    .terlan_type
                    .starts_with(crate::support::js_binding_registry::RECORD_WRITE_INDEX)
            }) {
            crate::support::js_binding_registry::RECORD_WRITABLE_KEY_BOUND
        } else {
            crate::support::js_binding_registry::RECORD_STRING_KEY_BOUND
        };
        constraints.extend(
            self.string_key_bounds
                .iter()
                .map(|[shape, key]| format!("{key_bound}[{shape}, {key}]")),
        );
        constraints.extend(
            self.raw_value_bounds
                .iter()
                .map(|ty| format!("std.js.Record.RawValue[{ty}]")),
        );
        if self.params.len() == 1 || self.takes_optional_record() {
            if let Some(ty) = &self.omittable_record {
                constraints.push(format!("std.js.Record.NoRequiredFields[{ty}]"));
            }
        }
        if let Some(payload) = &self.payload_bound {
            let name = if payload.omitted {
                "Omittable"
            } else {
                "RawValue"
            };
            constraints.push(format!("std.js.Record.{name}[{}]", payload.value));
        }
        if let Some(MethodApplicationPlan::Open { operation, .. }) = &self.application {
            let key = serde_json::to_string(operation).expect("serializable method identity");
            constraints.push(format!(
                "std.js.Callable.TypeScriptMethod[Atom[{key}], {receiver}, {}, {}]",
                self.type_params[0], self.return_type
            ));
        }
        if constraints.is_empty() {
            String::new()
        } else {
            format!(" [{}]", constraints.join(", "))
        }
    }
    pub(super) fn generic_declarations(&self) -> impl Iterator<Item = String> + '_ {
        self.type_params
            .iter()
            .zip(&self.type_constraints)
            .map(|(name, constraint)| {
                constraint
                    .as_ref()
                    .map_or_else(|| name.clone(), |shape| format!("{name} => {shape}"))
            })
    }
}

/// Planned generated DOM method parameter.
///
/// Inputs:
/// - One TypeScript method parameter.
///
/// Output:
/// - Source JS parameter name, Terlan parameter name, optional metadata, and
///   mapped Terlan type.
///
/// Transformation:
/// - Normalizes names with the same rule as generated properties/methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomParamPlan {
    pub(super) js_name: String,
    pub(super) terlan_name: String,
    pub(super) optional: bool,
    pub(super) rest: bool,
    pub(super) skip_inference: bool,
    pub(super) terlan_type: String,
    pub(super) optional_alternatives: Vec<String>,
}

/// Stable skipped DOM declaration diagnostic.
///
/// Inputs:
/// - Produced when TypeScript-to-Terlan mapping cannot safely emit a member.
///
/// Output:
/// - Source declaration path, stable reason code, and source type label.
///
/// Transformation:
/// - Gives future generation manifests deterministic skip entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DomSkippedDeclaration {
    pub(super) source: String,
    pub(super) reason: &'static str,
    pub(super) detail: String,
}

/// Converts a TypeScript type declaration name into canonical Terlan casing.
pub(super) fn terlan_type_name(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => name.to_string(),
    }
}

/// Maps parsed TypeScript declarations into DOM module plans.
///
/// Inputs:
/// - `declarations`: neutral TypeScript declaration file from the Oxc adapter.
///
/// Output:
/// - `DomModuleMapping` containing generated module plans and skipped members.
///
/// Transformation:
/// - Creates one `std.js.Dom.<Interface>` module per TypeScript interface and
///   maps supported members through the T0.3 type mapper.
pub(super) fn map_ts_declarations_to_dom_modules(
    declarations: &TsDeclarationFile,
) -> DomModuleMapping {
    map_declarations(declarations, false)
}

pub(super) fn map_declarations(
    declarations: &TsDeclarationFile,
    direct_calls: bool,
) -> DomModuleMapping {
    let mut modules = Vec::new();
    let mut skipped = Vec::new();
    let type_declarations = declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::Interface(interface) => Some((
                format!(
                    "{}.{}",
                    binding_namespace(&interface.namespace),
                    terlan_type_name(&interface.name)
                ),
                entry,
            )),
            TsDeclaration::TypeAlias(alias) => Some((qualified_alias_source(alias), entry)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut record_parameters = RecordParameterModules::new(&type_declarations);
    let opaque_types = declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::Interface(interface) => Some(format!(
                "{}.{}",
                binding_namespace(&interface.namespace),
                terlan_type_name(&interface.name)
            )),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let (method_queries, mut witnesses) = if direct_calls {
        map_method_queries(
            declarations,
            &opaque_types,
            &mut record_parameters,
            &mut skipped,
        )
    } else {
        (BTreeMap::new(), BTreeSet::new())
    };
    let closed_receivers = if direct_calls {
        name_closed_receivers(declarations, &mut witnesses)
    } else {
        BTreeMap::new()
    };
    let (method_applications, computed_types) =
        method_applications::map_applications(declarations, &opaque_types, &mut witnesses);

    let mut receiver_method_aliases = BTreeMap::new();
    for declaration in &declarations.declarations {
        match declaration {
            TsDeclaration::Interface(interface) => {
                if let Some(module) = map_interface_to_module(
                    interface,
                    direct_calls,
                    &mut skipped,
                    &mut record_parameters,
                    &opaque_types,
                    &declarations.type_programs,
                    &mut receiver_method_aliases,
                ) {
                    if !declarations
                        .module_specifiers
                        .contains_key(&module.module_path)
                        || module.is_esm_module()
                    {
                        modules.push(module);
                    }
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                let path = qualified_alias_source(alias);
                if let (Some(module), Some(program)) = (
                    declarations.computed_aliases.get(&path),
                    declarations.type_programs.get(&path),
                ) {
                    modules.extend(type_program_modules(
                        alias,
                        module,
                        program.returns_record(),
                        program.returns_writable_record(),
                    ));
                    continue;
                }
                let alias = closed_receivers.get(&path).unwrap_or(alias);
                if let Some(mut module) = map_type_alias_to_module(
                    alias,
                    direct_calls,
                    method_queries.get(&path),
                    witnesses.contains(&path),
                    &mut record_parameters,
                    &mut skipped,
                ) {
                    document_record_fields(&mut module, &alias.record_field_docs);
                    modules.push(module);
                }
            }
            TsDeclaration::Unsupported(unsupported) => {
                skipped.push(map_unsupported_declaration(unsupported));
            }
        }
    }

    modules.extend(record_parameters.modules);
    modules.extend(computed_types);
    modules.extend(
        declarations
            .primitive_literals
            .iter()
            .map(map_primitive_literal),
    );
    let modules = merge_duplicate_modules(modules, &mut skipped);
    let indexed_receiver_lookups = declarations
        .indexed_receiver_lookups
        .iter()
        .filter(|rule| {
            modules
                .iter()
                .any(|module| module.module_path == rule.receiver)
        })
        .cloned()
        .map(|mut rule| {
            if let Some(program) = &mut rule.result_program {
                if let Some(name) = declarations.computed_aliases.get(program) {
                    program.clone_from(name);
                }
            }
            rule
        })
        .collect();

    DomModuleMapping {
        modules,
        skipped,
        type_programs: declarations
            .type_programs
            .iter()
            .map(|(path, program)| {
                (
                    declarations
                        .computed_aliases
                        .get(path)
                        .unwrap_or(path)
                        .clone(),
                    program.clone(),
                )
            })
            .collect(),
        method_applications,
        method_programs: declarations.method_programs.clone(),
        indexed_receiver_lookups,
        receiver_method_aliases,
        receiver_method_overloads: BTreeMap::new(),
        module_specifiers: declarations.module_specifiers.clone(),
        record_keys: if direct_calls {
            type_declarations
                .iter()
                .filter_map(|(path, declaration)| {
                    let TsDeclaration::TypeAlias(alias) = declaration else {
                        return None;
                    };
                    if !alias.type_params.is_empty() {
                        return None;
                    }
                    let keys = alias
                        .ty
                        .record_fields()?
                        .iter()
                        .filter_map(|field| field.string_name().map(str::to_owned))
                        .collect();
                    Some((path.clone(), keys))
                })
                .collect()
        } else {
            BTreeMap::new()
        },
        record_shapes: if direct_calls {
            record_shapes::closed_records(&type_declarations)
        } else {
            BTreeMap::new()
        },
        dictionary_shapes: if direct_calls {
            record_shapes::dictionaries(&type_declarations)
        } else {
            BTreeMap::new()
        },
        property_key_records: if direct_calls {
            record_shapes::property_key_records(&type_declarations)
        } else {
            BTreeSet::new()
        },
        constructor_signatures: if direct_calls {
            constructor_aliases::constructor_signatures(&type_declarations)
        } else {
            BTreeMap::new()
        },
        alias_record_bounds: type_declarations
            .iter()
            .filter_map(|(path, declaration)| match declaration {
                TsDeclaration::TypeAlias(alias) => {
                    Some((path.clone(), alias.checked_record_bounds()))
                }
                _ => None,
            })
            .collect(),
    }
}

fn type_program_modules(
    alias: &TsTypeAliasDeclaration,
    path: &str,
    indexes: bool,
    writable: bool,
) -> Vec<DomModulePlan> {
    let Some((namespace, type_name)) = path.rsplit_once('.') else {
        return Vec::new();
    };
    let source_dir = namespace_to_source_dir(namespace);
    let program = format!(
        "Atom[{}]",
        serde_json::to_string(path).expect("serialize binding path")
    );
    let first_default = alias
        .type_defaults
        .iter()
        .position(Option::is_some)
        .unwrap_or(alias.type_params.len());
    (first_default..=alias.type_params.len())
        .filter_map(|count| {
            if alias.type_defaults.iter().skip(count).any(Option::is_none) {
                return None;
            }
            let name = match alias.type_params.len() - count {
                0 => type_name.to_owned(),
                1 => format!("{type_name}Default"),
                omitted => format!("{type_name}Default{omitted}"),
            };
            let module_path = format!("{namespace}.{name}");
            let parameters = alias.type_params[..count].to_vec();
            let arguments = format!("{{{}}}", parameters.join(", "));
            let type_constraints: Vec<_> =
                parameters
                    .iter()
                    .zip(&alias.type_constraints)
                    .map(|(parameter, constraint)| {
                        constraint.as_ref().map(|_| {
                let parameter = serde_json::to_string(parameter).expect("serialize type parameter");
                format!("std.js.TypeScript.Argument[{program}, Atom[{parameter}], {arguments}]")
            })
                    })
                    .collect();
            let members = if indexes {
                projected_index_members(&module_path, &parameters, &type_constraints, writable)
            } else {
                Vec::new()
            };
            Some(DomModulePlan {
                object_type: false,
                constructible: false,
                callback_mixin: false,
                record_parameter: false,
                record_variants: Vec::new(),
                module_path: module_path.clone(),
                source_interface: alias.name.clone(),
                doc: alias.doc.clone(),
                type_name: name.clone(),
                type_params: parameters,
                type_constraints,
                host_parents: Vec::new(),
                alias_target: Some(format!(
                    "std.js.TypeScript.Evaluate[{program}, {arguments}]"
                )),
                source_path: format!("{source_dir}/{name}.terl"),
                interface_path: format!("{source_dir}/{name}.terli"),
                summary_path: format!("std/summaries/{module_path}.typi"),
                test_path: format!("{source_dir}/{name}Test.terl"),
                members,
            })
        })
        .collect()
}

fn map_primitive_literal(literal: &TsPrimitiveLiteral) -> DomModulePlan {
    use crate::support::js_binding_registry::{BindingLiteral, BindingShape};
    let (primitive, value, source_interface, doc) = match &literal.value {
        TsPrimitiveLiteralValue::Number(value) => (
            TsPrimitiveType::Number,
            BindingLiteral::Number(value.clone()),
            "number.literal",
            format!("JavaScript number literal {value}."),
        ),
        TsPrimitiveLiteralValue::Boolean(value) => (
            TsPrimitiveType::Boolean,
            BindingLiteral::Bool(*value),
            "boolean.literal",
            format!("JavaScript boolean literal {value}."),
        ),
    };
    let type_name = &literal.name;
    let module_path = format!("{}.{type_name}", literal.namespace);
    let source_dir = namespace_to_source_dir(&literal.namespace);
    DomModulePlan {
        object_type: false,
        constructible: false,
        callback_mixin: false,
        record_parameter: false,
        record_variants: vec![RecordVariant {
            name: "value".into(),
            object_bounds: Vec::new(),
            record_bounds: Vec::new(),
            fields: Vec::new(),
            partial: false,
            shape: Some(BindingShape::Literal(value)),
        }],
        source_interface: source_interface.into(),
        doc: Some(doc),
        type_name: type_name.clone(),
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        host_parents: Vec::new(),
        alias_target: None,
        source_path: format!("{source_dir}/{type_name}.terl"),
        interface_path: format!("{source_dir}/{type_name}.terli"),
        summary_path: format!("std/summaries/{module_path}.typi"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        module_path,
        members: primitive_identity(primitive).into_iter().collect(),
    }
}

/// Give the receiver of a checked fixed-key method the same computed type
/// identity used by explicit method queries.
fn name_closed_receivers(
    declarations: &TsDeclarationFile,
    witnesses: &mut BTreeSet<String>,
) -> BTreeMap<String, TsTypeAliasDeclaration> {
    let aliases = closed_aliases(declarations);
    aliases
        .iter()
        .filter_map(|alias| {
            if !matches!(alias.ty, TsTypeRef::Generic { .. })
                || !alias
                    .indexed_methods
                    .iter()
                    .any(|method| method.fixed_key.is_some())
            {
                return None;
            }
            let mut receiver = alias.ty.clone();
            let mut receiver_witnesses = BTreeSet::new();
            name_computed_records(
                &mut receiver,
                &alias.namespace,
                &aliases,
                &mut receiver_witnesses,
            );
            if receiver_witnesses.is_empty()
                || map_ts_type_to_terlan(&receiver).terlan_type.is_none()
            {
                return None;
            }
            witnesses.extend(receiver_witnesses);
            let mut alias = (*alias).clone();
            alias.ty = receiver;
            Some((qualified_alias_source(&alias), alias))
        })
        .collect()
}

fn closed_aliases(declarations: &TsDeclarationFile) -> Vec<&TsTypeAliasDeclaration> {
    declarations
        .declarations
        .iter()
        .filter_map(|entry| match entry {
            TsDeclaration::TypeAlias(alias) if !alias.imported && alias.type_params.is_empty() => {
                Some(alias.as_ref())
            }
            _ => None,
        })
        .collect()
}

fn map_method_queries(
    declarations: &TsDeclarationFile,
    opaque_types: &BTreeSet<String>,
    record_parameters: &mut RecordParameterModules<'_>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> (BTreeMap<String, (String, DomMethodPlan)>, BTreeSet<String>) {
    let aliases = closed_aliases(declarations);
    let mut methods = BTreeMap::new();
    let mut witnesses = BTreeSet::new();
    for alias in &aliases {
        let Some(query) = &alias.method_query else {
            continue;
        };
        if query.method.params.iter().any(|parameter| {
            !parameter.optional && !parameter.rest && parameter.ty == TsTypeRef::Never
        }) {
            skipped.push(DomSkippedDeclaration {
                source: qualified_alias_source(alias),
                reason: "ts_bindgen.uninhabited_method_parameter",
                detail: "the specialized signature requires an argument of type never".into(),
            });
            continue;
        }
        let mut query = query.clone();
        let mut method_witnesses = BTreeSet::new();
        name_computed_records(
            &mut query.receiver,
            &alias.namespace,
            &aliases,
            &mut method_witnesses,
        );
        name_computed_records(
            &mut query.method.return_type,
            &alias.namespace,
            &aliases,
            &mut method_witnesses,
        );
        let Some(receiver) = map_ts_type_to_terlan(&query.receiver).terlan_type else {
            continue;
        };
        let mut method = if let Some(method) = map_method(
            &alias.name,
            &query.receiver,
            &query.method,
            false,
            &mut Vec::new(),
        ) {
            method
        } else if let Some((method, projected)) = record_parameters.project(
            &alias.namespace,
            &alias.name,
            &query.receiver,
            &query.method,
        ) {
            query.method = projected;
            method
        } else {
            continue;
        };
        let Some(callback) = map_ts_type_to_terlan(&query.callback_type()).terlan_type else {
            continue;
        };
        method.terlan_name = "invoke".into();
        method.explicit_receiver = Some(receiver);
        if let [parameter] = query.method.params.as_slice() {
            if query.method.call_kind == TsCallKind::Method
                && matches!(parameter.ty, TsTypeRef::Named(_))
                && !parameter.optional
                && has_opaque_generic_result(&query.method, opaque_types)
            {
                if let TsTypeRef::Named(owner) | TsTypeRef::Generic { name: owner, .. } =
                    &query.receiver
                {
                    method.application = Some(MethodApplicationPlan::Specialization {
                        operation: format!("{owner}.{}", query.method.name),
                    });
                }
            }
        }
        methods.insert(qualified_alias_source(alias), (callback, method));
        witnesses.extend(method_witnesses);
    }
    (methods, witnesses)
}

fn name_computed_records(
    ty: &mut TsTypeRef,
    namespace: &str,
    aliases: &[&TsTypeAliasDeclaration],
    witnesses: &mut BTreeSet<String>,
) {
    if matches!(ty, TsTypeRef::ProjectedRecord(_)) {
        let mut candidates = aliases
            .iter()
            .filter(|alias| alias.namespace == namespace && alias.ty == *ty);
        if let Some(alias) = candidates.next() {
            if candidates.next().is_none() {
                witnesses.insert(qualified_alias_source(alias));
                *ty = TsTypeRef::Named(format!(
                    "{}.{}",
                    binding_namespace(&alias.namespace),
                    terlan_type_name(&alias.name)
                ));
            }
        }
        return;
    }
    ty.for_each_child_mut(|child| name_computed_records(child, namespace, aliases, witnesses));
}

/// Merges TypeScript declaration-merged modules into one Terlan module plan.
///
/// Inputs:
/// - `modules`: module plans produced in declaration order.
/// - `skipped`: shared skipped declaration accumulator.
///
/// Output:
/// - One module plan per generated Terlan module path.
///
/// Transformation:
/// - Models TypeScript interface declaration merging at the binding boundary
///   while refusing duplicate Terlan member shapes that would render ambiguous
///   functions.
fn merge_duplicate_modules(
    modules: Vec<DomModulePlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Vec<DomModulePlan> {
    let mut merged = Vec::new();
    let mut indexes = BTreeMap::new();
    for module in modules {
        let Some(index) = indexes.get(&module.module_path).copied() else {
            indexes.insert(module.module_path.clone(), merged.len());
            merged.push(module);
            continue;
        };
        let existing: &mut DomModulePlan = &mut merged[index];
        if !compatible_module_merge(existing, &module) {
            skipped.push(DomSkippedDeclaration {
                source: module.module_path.clone(),
                reason: "ts_bindgen.duplicate_module_conflict",
                detail:
                    "duplicate TypeScript declarations mapped to incompatible Terlan module outputs"
                        .to_string(),
            });
            continue;
        }
        if existing.doc.is_none() {
            existing.doc = module.doc.clone();
        }
        existing.constructible &= module.constructible;
        existing.object_type &= module.object_type;
        existing.callback_mixin &= module.callback_mixin;
        let skipped_before = skipped.len();
        merge_module_members(existing, module.members, skipped);
        existing.constructible &= skipped_before == skipped.len();
    }
    merged
}

/// Returns whether two generated module plans can be declaration-merged.
fn compatible_module_merge(left: &DomModulePlan, right: &DomModulePlan) -> bool {
    left.source_path == right.source_path
        && left.summary_path == right.summary_path
        && left.test_path == right.test_path
        && left.type_name == right.type_name
        && left.type_params == right.type_params
        && left.alias_target == right.alias_target
}

/// Appends non-conflicting members from a duplicate module declaration.
fn merge_module_members(
    target: &mut DomModulePlan,
    members: Vec<DomMemberPlan>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) {
    let mut keys = target
        .members
        .iter()
        .map(member_key)
        .collect::<BTreeSet<_>>();
    for member in members {
        let key = member_key(&member);
        if keys.insert(key.clone()) {
            target.members.push(member);
            continue;
        }
        skipped.push(DomSkippedDeclaration {
            source: format!(
                "{}.{}",
                target.source_interface,
                member_source_name(&member)
            ),
            reason: "ts_bindgen.duplicate_member_shape",
            detail: format!("duplicate TypeScript member maps to existing Terlan member `{key}`"),
        });
    }
}

/// Returns a Terlan member identity that must be unique inside one module.
fn member_key(member: &DomMemberPlan) -> String {
    match member {
        DomMemberPlan::Property(property) => format!("property:{}", property.terlan_name),
        DomMemberPlan::Method(method) => {
            let name = format!("method:{}/{}", method.terlan_name, method.params.len());
            match &method.fixed_key {
                Some(key) if !method.fixed_key_prefix.is_empty() => {
                    format!("{name}/{:?}/{key:?}", method.fixed_key_prefix)
                }
                Some(key) => format!("{name}/{key:?}"),
                None => name,
            }
        }
    }
}

/// Returns the JavaScript source member name for diagnostics.
fn member_source_name(member: &DomMemberPlan) -> &str {
    match member {
        DomMemberPlan::Property(property) => &property.js_name,
        DomMemberPlan::Method(method) => &method.js_name,
    }
}

/// Converts a parser-level unsupported top-level declaration into a DOM skip row.
///
/// Inputs:
/// - `unsupported`: parser adapter skip metadata.
///
/// Output:
/// - DOM-level skipped declaration row.
///
/// Transformation:
/// - Preserves manifest namespace and stable reason text for declarations that
///   are intentionally absent from generated std.js output.
fn map_unsupported_declaration(unsupported: &TsUnsupportedDeclaration) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source: unsupported.source.clone(),
        reason: unsupported.reason,
        detail: unsupported.detail.clone(),
    }
}

/// Maps one TypeScript interface into a DOM module plan.
///
/// Inputs:
/// - `interface`: neutral TypeScript interface declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `DomModulePlan` for the interface.
///
/// Transformation:
/// - Derives module/output paths from the interface name and maps each
///   supported member independently so one skipped member does not discard the
///   entire module.
fn map_interface_to_module(
    interface: &TsInterfaceDeclaration,
    direct_calls: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
    record_parameters: &mut RecordParameterModules<'_>,
    opaque_types: &BTreeSet<String>,
    type_programs: &BTreeMap<String, super::ts_parser_adapter::TypeProgram>,
    receiver_aliases: &mut BTreeMap<String, BTreeMap<String, String>>,
) -> Option<DomModulePlan> {
    if let Some(TsInterfaceAlias::ReceiverFunction {
        arity,
        returns_void,
        variadic,
        ..
    }) = &interface.alias
    {
        return Some(map_receiver_function(
            interface,
            *arity,
            *returns_void,
            *variadic,
        ));
    }
    if !direct_calls {
        if let Some(alias) = &interface.alias {
            let error = alias.fallback();
            skipped.push(DomSkippedDeclaration {
                source: format!("{}.{}", interface.namespace, interface.name),
                reason: error.reason,
                detail: error.message.clone(),
            });
            return None;
        }
    }
    if !direct_calls && reserved_bridge_interface_reason(&interface.name).is_some() {
        skipped.push(DomSkippedDeclaration {
            source: interface.name.clone(),
            reason: "ts_bindgen.reserved_bridge_interface",
            detail: "interface is owned by a hand-authored Terlan JavaScript bridge wrapper"
                .to_string(),
        });
        return None;
    }

    let namespace = binding_namespace(&interface.namespace);
    let type_name = terlan_type_name(&interface.name);
    let this_type = if interface.type_params.is_empty() {
        TsTypeRef::Named(type_name.clone())
    } else {
        TsTypeRef::Generic {
            name: type_name.clone(),
            args: interface
                .type_params
                .iter()
                .cloned()
                .map(TsTypeRef::Named)
                .collect(),
        }
    };
    let skipped_before = skipped.len();
    if matches!(&interface.alias, Some(TsInterfaceAlias::Object { .. }))
        && interface.type_constraints.iter().any(Option::is_some)
    {
        skipped.push(DomSkippedDeclaration {
            source: format!("{}.{}", interface.namespace, interface.name),
            reason: "ts_bindgen.unsupported_generic_constraint",
            detail: "opaque object binding preserves the type arguments; their declaration bound requires a checked producer".into(),
        });
    }
    let mut members = Vec::new();
    let mut optional_record_methods = Vec::new();
    let mut opaque_setters = BTreeSet::new();
    let mut mapped_indexes = BTreeSet::new();
    let mut closed_lookups = BTreeSet::new();
    let mut unsupported_member_sources = BTreeMap::new();
    for member in &interface.members {
        if !direct_calls {
            if let Some(unsupported) = legacy_method_skip(member) {
                let source = unique_unsupported_member_source(
                    &interface.name,
                    &unsupported,
                    &mut unsupported_member_sources,
                );
                skipped.push(map_unsupported_member(source, &unsupported));
                continue;
            }
        }
        match member {
            TsInterfaceMember::Property(_) if interface.partial_projection.is_some() => continue,
            TsInterfaceMember::Property(property) => {
                if direct_calls {
                    if let Some(plan) = map_indexed_property(
                        &interface.type_params,
                        &interface.type_constraints,
                        property,
                        record_parameters.declarations,
                    ) {
                        members.push(DomMemberPlan::Property(plan));
                        continue;
                    }
                }
                if let Some(mut plan) = map_property(
                    &interface.name,
                    &interface.type_params,
                    &this_type,
                    property,
                    record_parameters.declarations,
                    skipped,
                ) {
                    plan.write_supported &= interface.plain_record
                        || plan.terlan_type.starts_with("std.js.StringKeys[");
                    if direct_calls
                        && interface.plain_record
                        && !property.readonly
                        && (typed_opaque_field(&property.ty, opaque_types)
                            || raw_readonly_array(&property.ty, record_parameters.declarations)
                            || raw_union_field(&property.ty, record_parameters.declarations))
                    {
                        opaque_setters.insert(property.name.as_str());
                    }
                    members.push(DomMemberPlan::Property(plan));
                }
            }
            TsInterfaceMember::Method(method)
                if matches!(method.call_kind, TsCallKind::Index { .. }) =>
            {
                if !mapped_indexes.insert(method.name.as_str()) {
                    continue;
                }
                let conflicting = interface.members.iter().any(|candidate| {
                    matches!(candidate, TsInterfaceMember::Method(other)
                        if matches!(other.call_kind, TsCallKind::Index { .. })
                            && other.name == method.name
                            && (other.call_kind != method.call_kind || other.return_type != method.return_type))
                });
                if conflicting {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.unsupported_intersected_index",
                        detail: "index signatures with different value or readonly types require a combined contract".into(),
                    });
                    continue;
                }
                members.extend(map_index_members(
                    &interface.name,
                    &this_type,
                    method,
                    skipped,
                ));
            }
            TsInterfaceMember::Method(method) => {
                let module_value;
                let method = if method.call_kind == TsCallKind::ModuleValue {
                    let Some(ty) = record_variants::recursive_unions::raw_value_preserving_aliases(
                        &method.return_type,
                        record_parameters.declarations,
                    ) else {
                        skipped.push(DomSkippedDeclaration {
                            source: format!("{}.{}", interface.name, method.name),
                            reason: "ts_bindgen.unsupported_module_value",
                            detail: "the declared value needs a raw JavaScript representation"
                                .into(),
                        });
                        continue;
                    };
                    module_value = TsMethodDeclaration {
                        return_type: ty,
                        ..method.clone()
                    };
                    &module_value
                } else {
                    method
                };
                if matches!(method.call_kind, TsCallKind::Predicate { .. })
                    && !is_raw_host_value(&method.return_type, record_parameters.declarations)
                {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.unsupported_type_predicate",
                        detail: "narrowed value needs a raw JavaScript representation".into(),
                    });
                    continue;
                }
                if direct_calls {
                    if let Some(projected) =
                        map_literal_method_result(interface, &this_type, method, type_programs)
                    {
                        if let Some((omitted, base)) = projected.omitted {
                            receiver_aliases
                                .entry(format!("{namespace}.{type_name}"))
                                .or_default()
                                .insert(omitted.terlan_name.clone(), base);
                            members.push(DomMemberPlan::Method(Box::new(omitted)));
                        }
                        members.push(DomMemberPlan::Method(Box::new(projected.literal)));
                        continue;
                    }
                }
                let mut diagnostics = Vec::new();
                let plan = direct_calls
                    .then(|| {
                        key_path_methods::map(interface, &this_type, method)
                            .or_else(|| {
                                partial_record_methods::map(
                                    interface,
                                    &this_type,
                                    method,
                                    record_parameters.declarations,
                                )
                            })
                            .or_else(|| {
                                let plan = map_closed_indexed_method(
                                    interface,
                                    &this_type,
                                    method,
                                    record_parameters.declarations,
                                )?;
                                closed_lookups.insert(method.name.clone());
                                Some(plan)
                            })
                    })
                    .flatten()
                    .or_else(|| {
                        map_method_with_bounds(
                            &interface.name,
                            &this_type,
                            method,
                            direct_calls,
                            direct_calls.then_some(record_parameters.declarations),
                            &mut diagnostics,
                        )
                    });
                let indexed = direct_calls
                    .then(|| {
                        if plan.as_ref().is_some_and(|plan| !plan.partial) {
                            return None;
                        }
                        map_indexed_method(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten();
                if let Some(indexed) = indexed {
                    if let Some(mut without_key) = plan {
                        if without_key.terlan_name != indexed.terlan_name {
                            without_key.partial = false;
                            members.push(DomMemberPlan::Method(Box::new(without_key)));
                        }
                    }
                    members.push(DomMemberPlan::Method(Box::new(indexed)));
                } else if let Some(mut plan) = plan {
                    if method.fixed_key.is_some() && closed_lookups.contains(&method.name) {
                        plan.partial = method.partial;
                    }
                    if let Some(name) = literal_call_name(interface, method) {
                        plan.terlan_name = name;
                    }
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.extend(diagnostics);
                } else if let Some(plan) = direct_calls
                    .then(|| {
                        keyed_payload_methods::map(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_indexed_payload",
                        detail:
                            "indexed payloads with a raw JavaScript representation are supported"
                                .into(),
                    });
                } else if let Some(plan) = direct_calls
                    .then(|| {
                        conditional_tuple_calls::map(
                            interface,
                            &this_type,
                            method,
                            record_parameters.declarations,
                        )
                    })
                    .flatten()
                {
                    if plan.omittable_record.is_some() {
                        let mut optional_record = plan.clone();
                        optional_record.params[1].optional = true;
                        optional_record_methods
                            .push(DomMemberPlan::Method(Box::new(optional_record)));
                    }
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_conditional_tuple",
                        detail: "supports raw record arguments and checks when they may be omitted"
                            .into(),
                    });
                } else if let Some((plan, _)) = direct_calls
                    .then(|| {
                        record_parameters.project(
                            &interface.namespace,
                            &interface.name,
                            &this_type,
                            method,
                        )
                    })
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.partial_record_union",
                        detail: "operation accepts generated record constructors; the general TypeScript signature remains incomplete".into(),
                    });
                } else if let Some(plan) = direct_calls
                    .then(|| application_method(interface, &this_type, method, opaque_types))
                    .flatten()
                {
                    members.push(DomMemberPlan::Method(Box::new(plan)));
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", interface.name, method.name),
                        reason: "ts_bindgen.requires_method_application",
                        detail: "operation requires a generated application proving its argument and result types".into(),
                    });
                } else {
                    skipped.extend(diagnostics);
                }
            }
            TsInterfaceMember::Unsupported(unsupported) => {
                let source = unique_unsupported_member_source(
                    &interface.name,
                    unsupported,
                    &mut unsupported_member_sources,
                );
                skipped.push(map_unsupported_member(source, unsupported));
            }
        }
    }

    members.extend(optional_record_methods);
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    if direct_calls {
        if let Some(promise) =
            inherited_promise_identity(interface, &members, record_parameters.declarations)
        {
            members.push(promise);
        }
        if let Some(from_entries) = record_variants::readonly_record_entries(
            interface,
            &type_name,
            record_parameters.declarations,
        ) {
            members.push(DomMemberPlan::Method(Box::new(from_entries)));
        }
    }
    let constructible = interface.plain_record
        && skipped_before == skipped.len()
        && members.iter().all(|member| matches!(member, DomMemberPlan::Property(property) if property.write_supported));
    let record_variants = if direct_calls && !constructible {
        record_variants::interface_constructors(interface, record_parameters.declarations)
    } else {
        Vec::new()
    };
    // A setter for a nested object does not change existing constructor arities.
    for member in &mut members {
        if let DomMemberPlan::Property(property) = member {
            property.write_supported |= opaque_setters.contains(property.js_name.as_str());
        }
    }
    let alias_target = match &interface.alias {
        Some(TsInterfaceAlias::Callable {
            optional_callback: Some(callback),
            ..
        }) => record_variants::recursive_unions::raw_callback(
            callback,
            record_parameters.declarations,
        )
        .and_then(|raw| map_ts_type_to_terlan(&raw).terlan_type),
        _ => None,
    };
    let type_constraints = if interface.raw_record_constructor {
        let Some(constraints) = mapped_scalar_constraints(&interface.type_constraints) else {
            skipped.push(DomSkippedDeclaration {
                source: module_path.clone(),
                reason: "ts_bindgen.unsupported_generic_constraint",
                detail: "the record constructor bound has no checked Terlan representation".into(),
            });
            return None;
        };
        constraints
    } else {
        let bounds = keyed_record_views::object_constraints(&interface.type_constraints)
            .filter(|_| {
                direct_calls
                    && interface.members.iter().any(|member| {
                        let references = |ty| {
                            keyed_record_views::references_view(ty, record_parameters.declarations)
                        };
                        match member {
                            TsInterfaceMember::Property(property) => references(&property.ty),
                            TsInterfaceMember::Method(method) => {
                                references(&method.return_type)
                                    || method
                                        .params
                                        .iter()
                                        .any(|parameter| references(&parameter.ty))
                            }
                            TsInterfaceMember::Unsupported(_) => false,
                        }
                    })
            })
            .unwrap_or_default();
        keyed_record_views::bind_receiver_bounds(&mut members, &interface.type_params, &bounds);
        bounds
    };
    Some(DomModulePlan {
        object_type: direct_calls && interface.structural_record && alias_target.is_none(),
        record_parameter: false,
        constructible,
        callback_mixin: !matches!(interface.alias, Some(TsInterfaceAlias::Object { .. })),
        record_variants,
        module_path: module_path.clone(),
        source_interface: interface.name.clone(),
        doc: interface.doc.clone(),
        type_name: type_name.clone(),
        type_params: interface.type_params.clone(),
        type_constraints,
        host_parents: if direct_calls && alias_target.is_none() {
            interface
                .parents
                .iter()
                .filter_map(|parent| match parent {
                    TsTypeRef::Named(_) | TsTypeRef::Generic { .. } => {
                        map_ts_type_to_terlan(parent).terlan_type
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        },
        alias_target,
        source_path: format!("{source_dir}/{type_name}.terl"),
        interface_path: format!("{source_dir}/{type_name}.terli"),
        summary_path: format!("std/summaries/{module_path}.typi"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        members,
    })
}

struct LiteralMethodResult {
    literal: DomMethodPlan,
    omitted: Option<(DomMethodPlan, String)>,
}

fn map_literal_method_result(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    programs: &BTreeMap<String, super::ts_parser_adapter::TypeProgram>,
) -> Option<LiteralMethodResult> {
    let namespace = binding_namespace(&interface.namespace);
    let owner = format!("{namespace}.{}", terlan_type_name(&interface.name));
    let program = super::ts_parser_adapter::literal_method_program_name(&owner, method)?;
    if !programs.contains_key(&program) {
        return None;
    }
    let [parameter] = method.params.as_slice() else {
        return None;
    };
    let TsTypeRef::StringLiteral(key) = &parameter.ty else {
        return None;
    };
    let arguments = interface.type_params.join(", ");
    let name = serde_json::to_string(&program).ok()?;
    let result = format!("std.js.TypeScript.Evaluate[Atom[{name}], {{{arguments}}}]");
    let mut shape = method.clone();
    shape.params.clear();
    shape.fixed_key = Some(key.clone());
    let mut literal = map_method_contract(
        &interface.name,
        receiver,
        &shape,
        false,
        None,
        Some(result),
        &mut Vec::new(),
    )?;
    literal.partial = method.partial;
    let can_omit = parameter.optional
        && !interface.members.iter().any(|other| {
            matches!(other, TsInterfaceMember::Method(other)
            if !std::ptr::eq(other, method)
                && other.name == method.name
                && other.params.iter().all(|arg| arg.optional || arg.rest))
        });
    let omitted = can_omit
        .then(|| {
            let base = source_name_to_terlan_identifier(&method.name);
            let suffix = source_name_to_terlan_identifier(&parameter.name);
            let mut omitted = literal.clone();
            omitted.fixed_key = None;
            omitted.terlan_name = format!("{base}_without_{suffix}");
            (omitted, base)
        })
        .filter(|(omitted, _)| {
            !interface.members.iter().any(|other| {
                matches!(other, TsInterfaceMember::Method(other)
                if source_name_to_terlan_identifier(&other.name) == omitted.terlan_name)
            })
        });
    Some(LiteralMethodResult { literal, omitted })
}

/// Keep the broad callable's name when a Boolean literal selects another result.
fn literal_call_name(
    interface: &TsInterfaceDeclaration,
    method: &TsMethodDeclaration,
) -> Option<String> {
    if method.call_kind != TsCallKind::Call {
        return None;
    }
    let (index, param) = method.params.iter().enumerate().find(|(_, param)| {
        matches!(
            param.ty,
            TsTypeRef::BrandedPrimitive {
                primitive: TsPrimitiveType::Boolean,
                ..
            }
        )
    })?;
    let broad = interface.members.iter().any(|member| {
        let TsInterfaceMember::Method(other) = member else {
            return false;
        };
        other.call_kind == TsCallKind::Call
            && other.params.len() == method.params.len()
            && other.params.get(index).is_some_and(|candidate| {
                candidate.name == param.name
                    && candidate.ty == TsTypeRef::Primitive(TsPrimitiveType::Boolean)
            })
    });
    broad.then(|| {
        format!(
            "call_with_{}",
            source_name_to_terlan_identifier(&param.name)
        )
    })
}

fn map_receiver_function(
    interface: &TsInterfaceDeclaration,
    arity: usize,
    returns_void: bool,
    variadic: bool,
) -> DomModulePlan {
    let namespace = &interface.namespace;
    let type_name = &interface.name;
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    let result = if returns_void {
        "std.core.Unit"
    } else {
        "Result"
    };
    let mut arguments = interface.type_params[..=arity].to_vec();
    if variadic {
        let rest = &mut arguments[arity];
        *rest = format!("std.js.Array[{rest}]");
    }
    let parameter = |name: String, ty: String| DomParamPlan {
        js_name: name.clone(),
        terlan_name: name,
        optional: false,
        rest: false,
        skip_inference: false,
        terlan_type: ty,
        optional_alternatives: Vec::new(),
    };
    let operation = |name: &str, kind, params, return_type| {
        DomMemberPlan::Method(Box::new(DomMethodPlan {
            partial: false,
            explicit_receiver: None,
            fixed_key: None,
            fixed_key_prefix: Vec::new(),
            index_template: None,
            call_kind: kind,
            type_params: Vec::new(),
            type_constraints: Vec::new(),
            callable_bounds: Vec::new(),
            record_bounds: Vec::new(),
            property_key_bounds: Vec::new(),
            object_bounds: Vec::new(),
            field_projections: Vec::new(),
            string_key_bounds: Vec::new(),
            raw_value_bounds: Vec::new(),
            omittable_record: None,
            payload_bound: None,
            application: None,
            record_guard: None,
            string_templates: None,
            js_name: String::new(),
            terlan_name: name.into(),
            doc: None,
            optional: false,
            params,
            return_type,
            undefined_only: false,
        }))
    };
    let constructor = operation(
        "from_function",
        TsCallKind::ReceiverFactory {
            returns_void,
            variadic,
        },
        vec![parameter(
            "callback".into(),
            format!("({}) -> {result}", arguments.join(", ")),
        )],
        format!("{type_name}[{}]", interface.type_params.join(", ")),
    );
    let call = operation(
        "call_with_receiver",
        TsCallKind::ReceiverCall { variadic },
        arguments
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let parameter_name = if index == 0 {
                    "this_value".into()
                } else if variadic && index == arity {
                    "arguments".into()
                } else {
                    format!("argument_{index}")
                };
                parameter(parameter_name, name.clone())
            })
            .collect(),
        result.into(),
    );
    DomModulePlan {
        object_type: false,
        constructible: false,
        callback_mixin: false,
        record_parameter: false,
        record_variants: Vec::new(),
        source_interface: "callback.receiver".into(),
        doc: Some("JavaScript function with a declared receiver.".into()),
        type_name: type_name.clone(),
        type_params: interface.type_params.clone(),
        type_constraints: Vec::new(),
        host_parents: Vec::new(),
        alias_target: None,
        source_path: format!("{source_dir}/{type_name}.terl"),
        interface_path: format!("{source_dir}/{type_name}.terli"),
        summary_path: format!("std/summaries/{module_path}.typi"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        module_path,
        members: vec![constructor, call],
    }
}

fn legacy_method_skip(member: &TsInterfaceMember) -> Option<TsUnsupportedMember> {
    if let TsInterfaceMember::Method(method) = member {
        if matches!(method.call_kind, TsCallKind::Predicate { .. }) {
            return Some(TsUnsupportedMember {
                source: method.name.clone(),
                optional_property: false,
                reason: "ts_bindgen.unsupported_type",
                detail: "TypeScript type shape is outside the first DOM binding slice".into(),
            });
        }
    }
    if matches!(member, TsInterfaceMember::Method(method) if matches!(method.call_kind, TsCallKind::Index { .. }))
    {
        return Some(TsUnsupportedMember {
            source: "index_signature".into(),
            optional_property: false,
            reason: "ts_bindgen.unsupported_interface_signature",
            detail: "only named properties and methods are supported".into(),
        });
    }
    let reason = "ts_bindgen.unsupported_generic_constraint";
    let source = match member {
        TsInterfaceMember::Method(method) if method.call_kind != TsCallKind::Method => &method.name,
        TsInterfaceMember::Unsupported(member)
            if matches!(
                member.source.as_str(),
                "call_signature" | "construct_signature"
            ) =>
        {
            &member.source
        }
        TsInterfaceMember::Method(method)
            if method.type_constraints.iter().any(Option::is_some) =>
        {
            &method.name
        }
        TsInterfaceMember::Unsupported(member) if member.reason == reason => &member.source,
        _ => return None,
    };
    let (reason, detail) = if matches!(source.as_str(), "call_signature" | "construct_signature") {
        (
            "ts_bindgen.unsupported_interface_signature",
            "only named properties and methods are supported",
        )
    } else {
        (reason, "generic method constraints must not be erased")
    };
    Some(TsUnsupportedMember {
        source: source.into(),
        optional_property: false,
        reason,
        detail: detail.into(),
    })
}

/// Maps one TypeScript type alias into a generated Terlan module plan.
///
/// Inputs:
/// - `alias`: neutral TypeScript type alias declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `DomModulePlan` for aliases whose target type maps conservatively.
/// - `None` with a skip diagnostic when the target type is unsupported.
///
/// Transformation:
/// - Emits one module per namespace alias, using `pub type Name = Target.` as
///   the generated Terlan surface.
fn map_type_alias_to_module(
    alias: &TsTypeAliasDeclaration,
    declaration_graph: bool,
    method_query: Option<&(String, DomMethodPlan)>,
    witness: bool,
    record_modules: &mut RecordParameterModules<'_>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomModulePlan> {
    let type_declarations = record_modules.declarations;
    if alias.imported {
        skipped.push(DomSkippedDeclaration {
            source: qualified_alias_source(alias),
            reason: "ts_bindgen.unresolved_type_reference",
            detail: "imported alias must be resolved through the declaration graph".into(),
        });
        return None;
    }
    if declaration_graph {
        if let Some(module) = keyed_record_views::map(alias, record_modules) {
            return Some(module);
        }
    }
    let record_property_projection = declaration_graph
        .then(|| conditional_tuple_calls::record_property_alias(alias, type_declarations))
        .flatten();
    let indexes = record_property_projection.is_some();
    let record_projection = record_property_projection.or_else(|| {
        declaration_graph
            .then(|| {
                record_index_aliases::map(alias, type_declarations)
                    .or_else(|| constructor_aliases::map(alias, type_declarations))
            })
            .flatten()
    });
    let has_bounded_record_arm = matches!(&alias.ty, TsTypeRef::Union(arms)
        if arms.iter().any(|arm| matches!(arm, TsTypeRef::Generic { name, .. }
            if matches!(type_declarations.get(name), Some(TsDeclaration::Interface(record))
                if record.raw_record_constructor && record.type_constraints.iter().any(Option::is_some)))));
    let type_constraints = if let Some((_, constraints)) = &record_projection {
        constraints.clone()
    } else if has_bounded_record_arm {
        mapped_scalar_constraints(&alias.type_constraints)?
    } else if refers_to_bounded_method_callback(alias, type_declarations) {
        let mut constraints = Vec::new();
        for bound in &alias.type_constraints {
            let mapped = match bound {
                None => None,
                Some(ty @ (TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. }))
                    if declaration_graph && name.contains('.') =>
                {
                    Some(mapped_type_or_skip(
                        qualified_alias_source(alias),
                        map_ts_type_to_terlan(ty),
                        skipped,
                    )?)
                }
                Some(_) => {
                    skipped.push(DomSkippedDeclaration {
                        source: qualified_alias_source(alias),
                        reason: "ts_bindgen.unsupported_generic_constraint",
                        detail: "the method callback bound has no checked Terlan representation"
                            .into(),
                    });
                    return None;
                }
            };
            constraints.push(mapped);
        }
        constraints
    } else {
        keyed_record_views::object_constraints(&alias.type_constraints)
            .filter(|_| {
                declaration_graph
                    && keyed_record_views::references_view(&alias.ty, type_declarations)
            })
            .unwrap_or_default()
    };
    let namespace = binding_namespace(&alias.namespace);
    let type_name = terlan_type_name(&alias.name);
    let module_path = format!("{namespace}.{type_name}");
    let source_dir = namespace_to_source_dir(namespace);
    let source = qualified_alias_source(alias);
    let mut record_variants =
        record_variants::mapped_field_constructors(&alias.record_fields, type_declarations);
    if let Some(fields) = alias.specialized_record_fields.as_deref().or_else(|| {
        alias
            .record_selection
            .then_some(alias.record_fields.as_slice())
    }) {
        if let Some(constructor) = record_variants::mapped_record_constructor(
            fields,
            type_declarations,
            alias.query_record_constructor,
        ) {
            record_variants.push(constructor);
        } else {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "selected field has no checked JavaScript input representation".into(),
            });
        }
    }
    if alias.query_record_constructor && record_variants.is_empty() {
        return None;
    }
    let exact_constructor = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::literal_tree(&alias.ty))
        .flatten();
    let recursive_constructors = (declaration_graph && alias.type_params.is_empty())
        .then(|| {
            record_variants::recursive_unions::constructors(
                &alias.ty,
                &module_path,
                type_declarations,
                skipped,
            )
        })
        .flatten();
    let recursive_host_union = recursive_constructors
        .as_ref()
        .is_some_and(|variants| variants.iter().all(|variant| !variant.partial));
    let string_literals = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::string_literals(&alias.ty))
        .flatten();
    let string_templates = (declaration_graph && alias.type_params.is_empty())
        .then(|| alias.ty.string_templates())
        .flatten();
    let discriminated = declaration_graph
        .then(|| record_variants::discriminated_constructors(alias, type_declarations))
        .flatten();
    let exclusive_target = alias.closed_record_union.as_ref().unwrap_or(&alias.ty);
    let exclusive_constructors = (declaration_graph && alias.type_params.is_empty())
        .then(|| record_variants::exclusive_constructors(exclusive_target, type_declarations))
        .flatten();
    let has_exclusive_cases = exclusive_constructors.is_some();
    let open_exclusive_cases = declaration_graph
        && alias.open_exclusive_record
        && exclusive_target.exclusive_record_cases().is_some();
    let bounded_discriminated = declaration_graph
        && alias.dependent_record
        && alias.ty.record_discriminant().is_some()
        && !alias.type_params.is_empty();
    let has_discriminated = discriminated.is_some() || bounded_discriminated;
    let indexed_record = declaration_graph
        .then(|| indexed_records::project(alias, &module_path, type_declarations, skipped))
        .flatten();
    let indexed_object = indexed_record.is_some();
    let branded_callable = declaration_graph
        .then(|| branded_callable_view(alias, type_declarations))
        .flatten();
    let (alias_target, mut members) = match (method_query, witness, exact_constructor, &alias.ty) {
        (Some((callback, method)), _, _, _) => (
            Some(callback.clone()),
            vec![DomMemberPlan::Method(Box::new(method.clone()))],
        ),
        (None, _, _, _) if branded_callable.is_some() => (
            None,
            vec![identity_member(
                "as_callback",
                branded_callable.unwrap(),
                "Uses the same branded JavaScript function through its callback signature.",
            )],
        ),
        (None, true, _, _) => (None, Vec::new()),
        (None, false, _, _) if record_projection.is_some() => {
            (record_projection.map(|(target, _)| target), Vec::new())
        }
        (None, false, _, TsTypeRef::Record(_) | TsTypeRef::ProjectedRecord(_))
            if alias.query_record_constructor =>
        {
            (None, Vec::new())
        }
        (None, false, Some(constructor), _) => {
            record_variants.push(constructor);
            (None, Vec::new())
        }
        (None, false, None, _) if discriminated.is_some() => {
            record_variants.extend(discriminated.unwrap());
            let target = if alias.closed_record_union.is_some() {
                Some(mapped_type_or_skip(
                    source.clone(),
                    map_ts_type_to_terlan(&alias.ty),
                    skipped,
                )?)
            } else {
                None
            };
            (target, Vec::new())
        }
        (None, false, None, _) if bounded_discriminated => {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "record constructors require a checked application of the declared bounds"
                    .into(),
            });
            (None, Vec::new())
        }
        (None, false, None, _) if has_exclusive_cases => {
            record_variants.extend(exclusive_constructors.unwrap());
            let target = if alias.closed_record_union.is_some() {
                Some(mapped_type_or_skip(
                    source.clone(),
                    map_ts_type_to_terlan(&alias.ty),
                    skipped,
                )?)
            } else {
                None
            };
            (target, Vec::new())
        }
        (None, false, None, _) if open_exclusive_cases => {
            skipped.push(DomSkippedDeclaration {
                source: source.clone(),
                reason: "ts_bindgen.unsupported_record_input",
                detail: "exclusive record constructors require a checked concrete application"
                    .into(),
            });
            (None, Vec::new())
        }
        (None, false, None, _) if indexed_object => {
            let (indexed_members, empty) = indexed_record.expect("indexed object plan");
            record_variants.extend(empty);
            (None, indexed_members)
        }
        (None, false, None, _) if recursive_constructors.is_some() => {
            record_variants.extend(recursive_constructors.unwrap());
            (None, Vec::new())
        }
        (None, false, None, _) if string_literals.is_some() => {
            record_variants.extend(string_literals.unwrap());
            (None, vec![primitive_identity(TsPrimitiveType::String)?])
        }
        (None, false, None, _) if string_templates.is_some() => (
            None,
            vec![
                string_template_parser(&module_path, string_templates.unwrap()),
                primitive_identity(TsPrimitiveType::String)?,
            ],
        ),
        (None, false, None, TsTypeRef::BrandedPrimitive { name, primitive })
            if declaration_graph && name == &module_path =>
        {
            (None, vec![primitive_identity(*primitive)?])
        }
        (None, false, None, TsTypeRef::Record(fields))
            if declaration_graph && alias.host_record =>
        {
            let Some((constructor, members)) = record_variants::host_record(fields) else {
                skipped.push(DomSkippedDeclaration {
                    source,
                    reason: "ts_bindgen.unsupported_record_input",
                    detail:
                        "record has a required field without a checked JavaScript representation"
                            .into(),
                });
                return None;
            };
            for field in fields {
                if !members.iter().any(|member| matches!(member, DomMemberPlan::Property(property) if property.js_name == field.name)) {
                    skipped.push(DomSkippedDeclaration {
                        source: format!("{}.{}", alias.name, field.name),
                        reason: "ts_bindgen.partial_record_field",
                        detail: "record field requires an unsupported JavaScript representation".into(),
                    });
                }
            }
            record_variants.push(constructor);
            (None, members)
        }
        (None, false, None, TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements))
            if declaration_graph
                && (elements.is_empty() || elements.iter().any(|element| element.rest)) =>
        {
            (
                None,
                vec![DomMemberPlan::Method(Box::new(map_tuple_pack(
                    alias,
                    elements,
                    &module_path,
                    skipped,
                )?))],
            )
        }
        _ => {
            let mapped = map_ts_type_to_terlan(&alias.ty);
            if let Some(skip) = mapped.skipped.first() {
                if let Some(call) = declaration_graph
                    .then(|| indexed_callbacks::map(alias, &module_path, type_declarations))
                    .flatten()
                {
                    (None, vec![DomMemberPlan::Method(Box::new(call))])
                } else if !declaration_graph
                    || !alias.dependent_record
                    || alias.type_params.is_empty()
                {
                    skipped.push(DomSkippedDeclaration {
                        source,
                        reason: skip.reason,
                        detail: format!("unsupported type alias target {}", skip.source),
                    });
                    return None;
                } else {
                    skipped.push(DomSkippedDeclaration {
                        source: source.clone(),
                        reason: "ts_bindgen.unavailable_computed_record_fields",
                        detail: "dependent record fields need a checked concrete application"
                            .into(),
                    });
                    (None, Vec::new())
                }
            } else {
                (Some(mapped.terlan_type?), Vec::new())
            }
        }
    };
    let has_presence = declaration_graph
        && alias
            .closed_record_union
            .as_ref()
            .unwrap_or(&alias.ty)
            .record_presence_discriminant()
            .is_some();
    let receiver = TsTypeRef::Named(module_path.clone());
    let has_alias_operations = alias_target.is_some() || has_discriminated || has_presence;
    if has_alias_operations {
        if declaration_graph && alias_target.is_some() {
            variadic_calls::project_alias_calls(
                alias,
                &module_path,
                type_declarations,
                &mut members,
                skipped,
            );
        }
        if !alias.record_fields.is_empty()
            && alias.indexed_methods.iter().any(|method| {
                method
                    .params
                    .first()
                    .is_some_and(|parameter| parameter.ty.index_template().is_some())
            })
        {
            record_variants.push(RecordVariant {
                name: "empty".into(),
                object_bounds: Vec::new(),
                record_bounds: Vec::new(),
                fields: Vec::new(),
                partial: false,
                shape: Some(crate::support::js_binding_registry::BindingShape::Object(
                    Vec::new(),
                )),
            });
        }
        for field in &alias.record_getters {
            let ty = if has_discriminated || has_presence {
                record_variants::discriminated_getter_type(
                    &field.ty,
                    type_declarations,
                    &alias.type_params,
                )
            } else {
                record_variants::mapped_field_input(field, type_declarations)
            };
            let Some(ty) = ty else {
                skipped.push(DomSkippedDeclaration {
                    source: format!("{source}.{}", field.name),
                    reason: "ts_bindgen.unsupported_record_input",
                    detail: "mapped property has no checked JavaScript value representation".into(),
                });
                continue;
            };
            let property = TsPropertyDeclaration {
                name: field.name.clone(),
                computed_key: None,
                doc: None,
                readonly: true,
                optional: field.optional,
                ty,
            };
            if let Some(mut plan) = map_property(
                &alias.name,
                &alias.type_params,
                &receiver,
                &property,
                type_declarations,
                skipped,
            ) {
                plan.write_supported = false;
                members.push(DomMemberPlan::Property(plan));
            }
        }
    }
    if has_alias_operations || declaration_graph && alias.dependent_record {
        for property in &alias.projected_properties {
            let plan = map_indexed_property(
                &alias.type_params,
                &alias.type_constraints,
                property,
                type_declarations,
            )
            .or_else(|| {
                map_property(
                    &alias.name,
                    &alias.type_params,
                    &receiver,
                    property,
                    type_declarations,
                    skipped,
                )
            });
            if let Some(mut plan) = plan {
                plan.write_supported = false;
                members.push(DomMemberPlan::Property(plan));
            }
        }
    }
    for method in &alias.indexed_methods {
        match method.call_kind {
            TsCallKind::GuardedCall if recursive_host_union => {}
            _ if !has_alias_operations => continue,
            TsCallKind::GuardedCall | TsCallKind::UnionCall
                if !record_variants::recursive_unions::is_raw_generic_value(
                    &alias.ty,
                    type_declarations,
                    &alias.type_params,
                ) =>
            {
                continue;
            }
            _ => {}
        }
        if matches!(method.call_kind, TsCallKind::Index { .. }) {
            members.extend(map_index_members(&alias.name, &receiver, method, skipped));
        } else if let Some(method) = map_method(&alias.name, &receiver, method, false, skipped) {
            members.push(DomMemberPlan::Method(Box::new(method)));
        }
    }
    if members.iter().any(|member| {
        matches!(member, DomMemberPlan::Method(method) if method.call_kind == TsCallKind::GuardedCall)
    }) {
        if let TsTypeRef::Union(arms) = &alias.ty {
            for arm in arms {
                if let TsTypeRef::Primitive(kind) = arm {
                    if *kind != TsPrimitiveType::Void {
                        members.push(primitive_narrowing(*kind)?);
                    }
                }
            }
        }
    }
    if has_discriminated {
        record_narrowing::project(alias, &module_path, record_modules, &mut members);
    } else if has_exclusive_cases || open_exclusive_cases {
        named_record_unions::project_exclusive(
            alias,
            &module_path,
            type_declarations,
            &mut members,
            skipped,
        );
    } else if declaration_graph && alias_target.is_some() {
        named_record_unions::project(alias, &module_path, type_declarations, &mut members);
    }
    if indexes {
        members.extend(projected_index_members(
            &module_path,
            &alias.type_params,
            &type_constraints,
            true,
        ));
    }
    Some(DomModulePlan {
        object_type: indexed_object,
        record_parameter: indexed_object && alias.type_params.is_empty(),
        constructible: false,
        callback_mixin: false,
        record_variants,
        module_path: module_path.clone(),
        source_interface: alias.name.clone(),
        doc: alias.doc.clone(),
        type_name: type_name.clone(),
        type_params: alias.type_params.clone(),
        type_constraints,
        host_parents: Vec::new(),
        alias_target,
        source_path: format!("{source_dir}/{type_name}.terl"),
        interface_path: format!("{source_dir}/{type_name}.terli"),
        summary_path: format!("std/summaries/{module_path}.typi"),
        test_path: format!("{source_dir}/{type_name}Test.terl"),
        members,
    })
}

// Named tuples have no independent documentation slot for fields.
fn document_record_fields(module: &mut DomModulePlan, fields: &[(String, String)]) {
    for (name, doc) in fields {
        if let Some(property) = module.members.iter_mut().find_map(|member| match member {
            DomMemberPlan::Property(property) if property.js_name == *name => Some(property),
            _ => None,
        }) {
            property.doc = Some(doc.clone());
        } else {
            let name = crate::terlan_hir::source_name_to_terlan_identifier(name);
            let type_doc = module.doc.get_or_insert_with(String::new);
            if !type_doc.is_empty() {
                type_doc.push_str("\n\n");
            }
            type_doc.push_str(&format!("@property {name} {doc}"));
        }
    }
}

fn mapped_scalar_constraints(constraints: &[Option<TsTypeRef>]) -> Option<Vec<Option<String>>> {
    constraints
        .iter()
        .map(|constraint| match constraint {
            None => Some(None),
            Some(ty @ TsTypeRef::Primitive(kind)) if *kind != TsPrimitiveType::Void => {
                Some(Some(map_ts_type_to_terlan(ty).terlan_type?))
            }
            Some(_) => None,
        })
        .collect()
}

fn refers_to_bounded_method_callback<'a>(
    mut alias: &'a TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &'a TsDeclaration>,
) -> bool {
    let mut visited = BTreeSet::new();
    loop {
        match &alias.ty {
            TsTypeRef::MethodCallback { .. } => {
                return alias.type_constraints.iter().any(Option::is_some);
            }
            TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } if visited.insert(name) => {
                let Some(TsDeclaration::TypeAlias(target)) = declarations.get(name) else {
                    return false;
                };
                alias = target;
            }
            _ => return false,
        }
    }
}

fn primitive_identity(primitive: TsPrimitiveType) -> Option<DomMemberPlan> {
    let name = match primitive {
        TsPrimitiveType::String => "as_string",
        TsPrimitiveType::Number => "as_number",
        TsPrimitiveType::Boolean => "as_bool",
        TsPrimitiveType::BigInt => "as_big_int",
        TsPrimitiveType::Void => unreachable!("void cannot carry a primitive brand"),
    };
    let return_type = map_ts_type_to_terlan(&TsTypeRef::Primitive(primitive)).terlan_type?;
    Some(identity_member(
        name,
        return_type,
        "Returns the underlying JavaScript primitive.",
    ))
}

fn primitive_narrowing(primitive: TsPrimitiveType) -> Option<DomMemberPlan> {
    let DomMemberPlan::Method(mut method) = primitive_identity(primitive)? else {
        unreachable!("primitive identity is a method");
    };
    method.return_type = format!("std.core.Option[{}]", method.return_type);
    method.call_kind = TsCallKind::PrimitiveNarrow;
    method.js_name = match primitive {
        TsPrimitiveType::String => "string",
        TsPrimitiveType::Number => "number",
        TsPrimitiveType::Boolean => "boolean",
        TsPrimitiveType::BigInt => "bigint",
        TsPrimitiveType::Void => unreachable!("void is not a primitive value"),
    }
    .into();
    method.undefined_only = true;
    method.doc = Some("Returns the JavaScript primitive when the value has this type.".into());
    Some(DomMemberPlan::Method(method))
}

fn inherited_promise_identity(
    interface: &TsInterfaceDeclaration,
    members: &[DomMemberPlan],
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMemberPlan> {
    let mut promises = interface.parents.iter().filter_map(|parent| match parent {
        TsTypeRef::Generic { name, args } if name == "Promise" => match args.as_slice() {
            [value] => Some((parent, value)),
            _ => None,
        },
        _ => None,
    });
    let (parent, value) = promises.next()?;
    if promises.next().is_some()
        || members.iter().any(|member| match member {
            DomMemberPlan::Property(property) => property.terlan_name == "as_promise",
            DomMemberPlan::Method(method) => method.terlan_name == "as_promise",
        })
        || !record_variants::recursive_unions::is_raw_generic_value(
            value,
            declarations,
            &interface.type_params,
        )
    {
        return None;
    }
    let result = map_ts_type_to_terlan(parent).terlan_type?;
    Some(identity_member(
        "as_promise",
        result,
        "Uses the same JavaScript value through its Promise type.",
    ))
}

fn branded_callable_view(
    alias: &TsTypeAliasDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<String> {
    if !alias.type_params.is_empty() {
        return None;
    }
    let TsTypeRef::Intersection(parts) = &alias.ty else {
        return None;
    };
    let [left, right] = parts.as_slice() else {
        return None;
    };
    let private_brand = |value: &TsTypeRef| {
        value.record_fields().is_some_and(|fields| {
            fields.iter().all(|field| field.private_symbol)
                && fields.iter().any(|field| !field.optional)
        })
    };
    let mut callback = match (private_brand(left), private_brand(right)) {
        (true, false) => right.clone(),
        (false, true) => left.clone(),
        _ => return None,
    };
    let mut visited = BTreeSet::new();
    loop {
        let (name, args) = match &callback {
            TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } => break,
            TsTypeRef::Named(name) => (name, &[][..]),
            TsTypeRef::Generic { name, args } => (name, args.as_slice()),
            _ => return None,
        };
        let TsDeclaration::TypeAlias(target) = declarations.get(name)? else {
            return None;
        };
        if !visited.insert(name.clone())
            || target.type_params.len() != args.len()
            || target.type_constraints.iter().any(Option::is_some)
        {
            return None;
        }
        let mut body = target.ty.clone();
        super::ts_parser_adapter::specialize_type_arguments(&mut body, &target.type_params, args);
        callback = body;
    }
    if !is_raw_host_value(&callback, declarations) {
        return None;
    }
    map_ts_type_to_terlan(&callback).terlan_type
}

fn identity_member(name: &str, return_type: String, doc: &str) -> DomMemberPlan {
    DomMemberPlan::Method(Box::new(DomMethodPlan {
        partial: false,
        explicit_receiver: None,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::Identity,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        callable_bounds: Vec::new(),
        record_bounds: Vec::new(),
        property_key_bounds: Vec::new(),
        object_bounds: Vec::new(),
        field_projections: Vec::new(),
        string_key_bounds: Vec::new(),
        raw_value_bounds: Vec::new(),
        omittable_record: None,
        payload_bound: None,
        application: None,
        record_guard: None,
        string_templates: None,
        js_name: String::new(),
        terlan_name: name.into(),
        doc: Some(doc.into()),
        optional: false,
        params: Vec::new(),
        return_type,
        undefined_only: false,
    }))
}

fn projected_index_members(
    module: &str,
    parameters: &[String],
    constraints: &[Option<String>],
    writable: bool,
) -> Vec<DomMemberPlan> {
    let key =
        record_narrowing::fresh_name("Key", |name| !parameters.iter().any(|param| param == name));
    let receiver = if parameters.is_empty() {
        module.into()
    } else {
        format!("{module}[{}]", parameters.join(", "))
    };
    let DomMemberPlan::Method(mut method) = identity_member(
        "get_string_index",
        format!("std.js.Record.ReadIndex[{receiver}, {key}]"),
        "Reads the original JavaScript value for a key in the projected record.",
    ) else {
        unreachable!("an intrinsic is a binding method");
    };
    method.call_kind = TsCallKind::Index {
        readonly: !writable,
    };
    method.js_name = "[string]".into();
    // Computed aliases resolve to structural types. Qualify the operation
    // by its module so dispatch does not need to recover the alias from its result.
    method.explicit_receiver = Some(receiver.clone());
    method.type_params = parameters.to_vec();
    method.type_params.push(key.clone());
    method.type_constraints = constraints.to_vec();
    method.type_constraints.push(None);
    method.string_key_bounds = vec![[receiver.clone(), key.clone()]];
    method.params.push(DomParamPlan {
        js_name: "key".into(),
        terlan_name: "key".into(),
        optional: false,
        rest: false,
        skip_inference: false,
        optional_alternatives: Vec::new(),
        terlan_type: key.clone(),
    });
    if !writable {
        return vec![DomMemberPlan::Method(method)];
    }
    let mut setter = method.clone();
    setter.terlan_name = "set_string_index".into();
    setter.doc = Some("Writes a value compatible with every field selected by the key.".into());
    setter.call_kind = TsCallKind::IndexSet;
    setter.return_type = "std.core.Unit".into();
    setter.params.push(DomParamPlan {
        js_name: "value".into(),
        terlan_name: "value".into(),
        optional: false,
        rest: false,
        skip_inference: true,
        optional_alternatives: Vec::new(),
        terlan_type: format!("std.js.Record.WriteIndex[{receiver}, {key}]"),
    });
    vec![DomMemberPlan::Method(method), DomMemberPlan::Method(setter)]
}

fn string_template_parser(module: &str, templates: Vec<Vec<String>>) -> DomMemberPlan {
    let DomMemberPlan::Method(mut parser) = identity_member(
        "from_string",
        format!("std.core.Option[{module}]"),
        "Returns the input string when it matches the declared TypeScript template.",
    ) else {
        unreachable!("identity is a native method");
    };
    parser.call_kind = TsCallKind::StringNarrow;
    parser.undefined_only = true;
    parser.string_templates = Some(templates);
    parser.params.push(DomParamPlan {
        js_name: "value".into(),
        terlan_name: "value".into(),
        terlan_type: "std.js.String.JsString".into(),
        optional: false,
        rest: false,
        skip_inference: false,
        optional_alternatives: Vec::new(),
    });
    DomMemberPlan::Method(parser)
}

fn map_tuple_pack(
    alias: &TsTypeAliasDeclaration,
    elements: &[TsTupleElement],
    module_path: &str,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    let failure = |skipped: &mut Vec<DomSkippedDeclaration>, detail: &str| {
        skipped.push(DomSkippedDeclaration {
            source: qualified_alias_source(alias),
            reason: "ts_bindgen.unsupported_tuple_shape",
            detail: detail.into(),
        });
        None
    };
    if alias
        .type_constraints
        .iter()
        .flatten()
        .any(|constraint| *constraint != TsTypeRef::CallableBound)
    {
        return failure(
            skipped,
            "tuple pack requires enforcement of the alias type constraints",
        );
    }
    if elements.iter().any(|element| element.optional)
        || elements.iter().filter(|element| element.rest).count() > 1
    {
        return failure(
            skipped,
            "tuple pack requires fixed slots and at most one homogeneous rest slot",
        );
    }
    let mut names = BTreeSet::new();
    let mut params = Vec::new();
    for (index, element) in elements.iter().enumerate() {
        if element.rest
            && !matches!(&element.ty, TsTypeRef::Array(_))
            && !matches!(&element.ty, TsTypeRef::Generic { name, args } if matches!(name.as_str(), "Array" | "ReadonlyArray") && args.len() == 1)
        {
            return failure(
                skipped,
                "tuple rest slot requires a native array element type",
            );
        }
        let terlan_type = mapped_type_or_skip(
            format!("{} slot {index}", qualified_alias_source(alias)),
            map_ts_type_to_terlan(&element.ty),
            skipped,
        )?;
        if terlan_type.contains("Option[") {
            return failure(
                skipped,
                "tuple pack requires direct JavaScript values in its slots",
            );
        }
        let name = element
            .label
            .clone()
            .unwrap_or_else(|| format!("item_{index}"));
        let mut terlan_name = source_name_to_terlan_identifier(&name);
        while !names.insert(terlan_name.clone()) {
            terlan_name.push('_');
        }
        params.push(DomParamPlan {
            js_name: name,
            terlan_name,
            optional: false,
            rest: element.rest,
            skip_inference: false,
            terlan_type,
            optional_alternatives: Vec::new(),
        });
    }
    let return_type = if alias.type_params.is_empty() {
        module_path.into()
    } else {
        format!("{module_path}[{}]", alias.type_params.join(", "))
    };
    Some(DomMethodPlan {
        explicit_receiver: None,
        partial: false,
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        index_template: None,
        call_kind: TsCallKind::TuplePack,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        callable_bounds: alias
            .type_params
            .iter()
            .zip(&alias.type_constraints)
            .filter(|(_, constraint)| matches!(constraint, Some(TsTypeRef::CallableBound)))
            .map(|(name, _)| name.clone())
            .collect(),
        record_bounds: Vec::new(),
        property_key_bounds: Vec::new(),
        object_bounds: Vec::new(),
        field_projections: Vec::new(),
        string_key_bounds: Vec::new(),
        raw_value_bounds: Vec::new(),
        omittable_record: None,
        payload_bound: None,
        application: None,
        record_guard: None,
        string_templates: None,
        js_name: "pack".into(),
        terlan_name: "pack".into(),
        doc: None,
        optional: false,
        params,
        return_type,
        undefined_only: false,
    })
}

/// Returns a source label for a namespace-qualified alias.
fn qualified_alias_source(alias: &TsTypeAliasDeclaration) -> String {
    if alias.namespace.is_empty() {
        alias.name.clone()
    } else {
        format!("{}.{}", alias.namespace, alias.name)
    }
}

/// Returns why a TypeScript interface is reserved for a hand-authored bridge.
///
/// Inputs:
/// - `name`: TypeScript interface name.
///
/// Output:
/// - Skip reason detail when the interface must not be generated.
/// - `None` when normal generation may continue.
///
/// Transformation:
/// - Protects Terlan-owned bridge modules from full `lib.es5.d.ts` generation
///   while still recording a stable skip row for absent TypeScript interfaces.
fn reserved_bridge_interface_reason(name: &str) -> Option<&'static str> {
    match name {
        "Array" | "ArrayConstructor" | "String" | "StringConstructor" | "Number"
        | "NumberConstructor" | "Promise" | "PromiseConstructor" => {
            Some("hand-authored bridge wrapper")
        }
        _ => None,
    }
}

/// Returns the Terlan namespace used for one TypeScript binding.
///
/// Inputs:
/// - `namespace`: manifest-provided namespace, or an empty namespace for older
///   parser-only tests and fixtures.
///
/// Output:
/// - Namespace used to construct generated module paths and output paths.
///
/// Transformation:
/// - Preserves explicit manifest namespaces and falls back to the original DOM
///   namespace for direct parser fixtures that bypass the input manifest.
fn binding_namespace(namespace: &str) -> &str {
    if namespace.is_empty() {
        "std.js.Dom"
    } else {
        namespace
    }
}

/// Converts a Terlan namespace into a generated source directory.
///
/// Inputs:
/// - `namespace`: manifest-owned module namespace such as `std.js.Dom`.
///
/// Output:
/// - Repository-relative directory path.
///
/// Transformation:
/// - Maps dotted module namespace segments to the checked-in stdlib directory
///   layout used by generated TypeScript bindings.
pub(super) fn namespace_to_source_dir(namespace: &str) -> String {
    namespace
        .split('.')
        .map(source_name_to_terlan_identifier)
        .collect::<Vec<_>>()
        .join("/")
}

/// Converts a parser-level unsupported member into a DOM skip row.
///
/// Inputs:
/// - `interface_name`: source TypeScript interface name.
/// - `unsupported`: parser adapter skip metadata.
///
/// Output:
/// - DOM-level skipped declaration row.
///
/// Transformation:
/// - Prefixes the member source with the interface name so generated skip
///   manifests explain every absent TypeScript member by source path.
fn map_unsupported_member(
    source: String,
    unsupported: &TsUnsupportedMember,
) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source,
        reason: unsupported.reason,
        detail: unsupported.detail.clone(),
    }
}

/// Returns a unique skip-manifest source for an unsupported interface member.
fn unique_unsupported_member_source(
    interface_name: &str,
    unsupported: &TsUnsupportedMember,
    seen: &mut BTreeMap<String, usize>,
) -> String {
    let base = format!("{interface_name}.{}", unsupported.source);
    let count = seen.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base
    } else {
        format!("{base}#{}", *count)
    }
}

/// Maps one TypeScript property into a DOM property plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `property`: neutral property declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomPropertyPlan)` when the property type maps successfully.
/// - `None` when mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts the TypeScript type and derives a Terlan `snake_case` member
///   name while preserving the original JavaScript name.
fn map_property(
    interface_name: &str,
    type_params: &[String],
    this_type: &TsTypeRef,
    property: &TsPropertyDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomPropertyPlan> {
    let mut ty = super::ts_parser_adapter::specialize_this_type(&property.ty, this_type);
    let has_inference_markers = project_property_result(&mut ty);
    let key_shape = string_key_object(&ty, declarations)
        .filter(|shape| matches!(shape, TsTypeRef::Named(name) if type_params.contains(name)))
        .cloned();
    let open_key = key_shape.is_some();
    if let Some(shape) = key_shape {
        ty = TsTypeRef::Generic {
            name: "std.js.StringKeys".into(),
            args: vec![shape],
        };
    }
    if let Some(shape) = super::ts_parser_adapter::readonly_object(&ty).filter(|shape| {
        shape.record_fields().is_some()
            || matches!(shape, TsTypeRef::Named(name)
                if declarations.get(name).and_then(|record| record_shapes::closed_record(record)).is_some())
    }) {
        ty = TsTypeRef::Generic {
            name: "std.js.ReadonlyRecord".into(),
            args: vec![raw_readonly_shape(shape)],
        };
    }
    project_readonly_literal_arrays(&mut ty, declarations);
    let mapping = map_ts_result_to_terlan(&ty);
    let mut terlan_type = mapped_type_or_skip(
        format!("{interface_name}.{}", property.name),
        mapping,
        skipped,
    )?;
    if property.optional && !terlan_type.starts_with("Option[") {
        terlan_type = format!("Option[{terlan_type}]");
    }

    Some(DomPropertyPlan {
        field_projection: None,
        write_supported: !has_inference_markers
            && ((open_key && !property.optional) || writable_type(&ty, type_params)),
        js_name: property.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&property.name),
        doc: property.doc.clone(),
        readonly: property.readonly,
        optional: property.optional,
        undefined_only: undefined_only(&ty, property.optional),
        terlan_type,
    })
}

/// A readonly view reads the original JS properties, including undefined and
/// null, before applying any result adapter.
fn raw_readonly_shape(ty: &TsTypeRef) -> TsTypeRef {
    match ty {
        TsTypeRef::Record(fields)
        | TsTypeRef::ProjectedRecord(fields)
        | TsTypeRef::HostRecord(fields) => TsTypeRef::HostRecord(
            fields
                .iter()
                .cloned()
                .map(|mut field| {
                    field.ty = raw_readonly_shape(&field.ty);
                    if field.optional {
                        let mut alternatives = match field.ty {
                            TsTypeRef::Union(types) => types,
                            ty => vec![ty],
                        };
                        alternatives.push(TsTypeRef::Named("std.js.Undefined".into()));
                        field.ty = TsTypeRef::Union(alternatives);
                        field.optional = false;
                    }
                    field
                })
                .collect(),
        ),
        TsTypeRef::Union(arms) => TsTypeRef::Union(arms.iter().map(raw_readonly_shape).collect()),
        TsTypeRef::Undefined => TsTypeRef::Named("std.js.Undefined".into()),
        TsTypeRef::Null => TsTypeRef::Named("std.js.Null".into()),
        other => other.clone(),
    }
}

fn map_indexed_property(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    property: &TsPropertyDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomPropertyPlan> {
    let readonly_target = super::ts_parser_adapter::readonly_object(&property.ty);
    let mut type_bounds = Vec::new();
    let mut write_supported = false;
    let indexed = readonly_target.unwrap_or(&property.ty);
    let key_dependent =
        if let (None, TsTypeRef::Conditional(condition)) = (readonly_target, indexed) {
            let object = condition.empty_key_object()?;
            let TsTypeRef::Union(then_values) = &condition.then_type else {
                return None;
            };
            (&condition.else_type == object
                && then_values.len() == 2
                && then_values.contains(object)
                && then_values.contains(&TsTypeRef::Undefined))
            .then_some(object)
        } else {
            None
        };
    let mut fields = Vec::new();
    let mut terlan_type = if let Some(TsTypeRef::Named(shape)) = readonly_target {
        type_bounds = readonly_type_bounds(shape, type_params, type_constraints)?;
        format!("std.js.ReadonlyRecord[{shape}]")
    } else if readonly_target.is_some() || key_dependent.is_some() {
        let mut field = field_projection(
            type_params,
            type_constraints,
            key_dependent.unwrap_or(indexed),
            declarations,
        )?;
        if key_dependent.is_some() {
            field.kind = RecordFieldBound::KeyDependent;
        }
        let value = field.value.clone();
        fields.push(field);
        if readonly_target.is_some() {
            format!("std.js.ReadonlyRecord[{value}]")
        } else {
            value
        }
    } else {
        let projected = replace_indexed_property_fields(
            type_params,
            type_constraints,
            indexed,
            declarations,
            &mut fields,
        )?;
        if fields.is_empty() {
            return None;
        }
        for (name, bound) in type_params.iter().zip(type_constraints) {
            if let Some(bound) = bound {
                if !fields.iter().any(|field| field.shape == *name) {
                    type_bounds.push((name.clone(), mapped_record_bound(bound, declarations)?));
                }
            }
        }
        if !property.readonly {
            let parameters = type_params
                .iter()
                .cloned()
                .chain(fields.iter().map(|field| field.value.clone()))
                .collect::<Vec<_>>();
            write_supported = record_variants::recursive_unions::is_raw_generic_value(
                &projected,
                declarations,
                &parameters,
            );
        }
        map_ts_result_to_terlan(&projected).terlan_type?
    };
    if property.optional && !terlan_type.starts_with("Option[") {
        terlan_type = format!("Option[{terlan_type}]");
    }
    Some(DomPropertyPlan {
        terlan_type,
        field_projection: Some(PropertyProjection {
            fields,
            type_bounds,
        }),
        write_supported,
        js_name: property.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&property.name),
        doc: property.doc.clone(),
        readonly: property.readonly,
        optional: property.optional,
        undefined_only: undefined_only(&property.ty, property.optional),
    })
}

fn readonly_type_bounds(
    shape: &str,
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
) -> Option<Vec<(String, String)>> {
    fn object_bound(bound: &TsTypeRef) -> bool {
        matches!(bound, TsTypeRef::Object | TsTypeRef::ObjectBound)
            || matches!(bound, TsTypeRef::Named(name) if name == "std.js.Object")
    }
    let position = type_params.iter().position(|param| param == shape)?;
    if !object_bound(type_constraints.get(position)?.as_ref()?) {
        return None;
    }
    type_params
        .iter()
        .zip(type_constraints)
        .filter_map(|(name, bound)| Some((name, bound.as_ref()?)))
        .map(|(name, bound)| {
            let bound = if object_bound(bound) {
                "std.js.Object".into()
            } else {
                map_ts_type_to_terlan(bound).terlan_type?
            };
            Some((name.clone(), bound))
        })
        .collect()
}

fn replace_indexed_property_fields(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    fields: &mut Vec<FieldProjection>,
) -> Option<TsTypeRef> {
    rewrite_indexed_types(ty, &mut |indexed| {
        let field = resolve_indexed_field(type_params, type_constraints, indexed, declarations)?;
        Some(push_field_projection(field, fields))
    })
}

fn rewrite_indexed_types(
    ty: &TsTypeRef,
    resolve: &mut impl FnMut(&TsTypeRef) -> Option<String>,
) -> Option<TsTypeRef> {
    Some(match ty {
        TsTypeRef::Indexed { .. } => TsTypeRef::Named(resolve(ty)?),
        TsTypeRef::Generic { name, args } => TsTypeRef::Generic {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| rewrite_indexed_types(arg, resolve))
                .collect::<Option<_>>()?,
        },
        TsTypeRef::Union(arms) => TsTypeRef::Union(
            arms.iter()
                .map(|arm| rewrite_indexed_types(arm, resolve))
                .collect::<Option<_>>()?,
        ),
        TsTypeRef::Array(value) => {
            TsTypeRef::Array(Box::new(rewrite_indexed_types(value, resolve)?))
        }
        TsTypeRef::ReadonlyArray(value) => TsTypeRef::Generic {
            name: "std.js.ReadonlyArray".into(),
            args: vec![rewrite_indexed_types(value, resolve)?],
        },
        value => value.clone(),
    })
}

fn field_projection(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<FieldProjection> {
    let projection = resolve_indexed_field(type_params, type_constraints, ty, declarations)?;
    let other_bound = type_params
        .iter()
        .zip(type_constraints)
        .any(|(name, constraint)| name != &projection.shape && constraint.is_some());
    (!other_bound).then_some(projection)
}

fn resolve_indexed_field(
    type_params: &[String],
    type_constraints: &[Option<TsTypeRef>],
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<FieldProjection> {
    let TsTypeRef::Indexed { object, index } = ty else {
        return None;
    };
    let (TsTypeRef::Named(shape), TsTypeRef::StringLiteral(key)) =
        (object.as_ref(), index.as_ref())
    else {
        return None;
    };
    let position = type_params.iter().position(|param| param == shape)?;
    let constraint = type_constraints.get(position)?.as_ref()?;
    let fields = record_bound_fields(constraint, declarations)?;
    let bound_field = fields
        .iter()
        .find(|field| !field.optional && field.string_name() == Some(key))?;
    if !is_raw_host_value(&bound_field.ty, declarations) {
        return None;
    }
    let shape_bound = map_ts_type_to_terlan(&TsTypeRef::Record(fields)).terlan_type?;
    let mut value = "TFieldValue".to_owned();
    while type_params.contains(&value) {
        value.push('_');
    }
    Some(FieldProjection {
        kind: RecordFieldBound::Required,
        shape: shape.clone(),
        shape_bound: Some(shape_bound),
        key: FieldKey::Literal(key.clone()),
        value,
    })
}

fn record_bound_fields(
    constraint: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<Vec<TsRecordField>> {
    let mut fields = match constraint {
        TsTypeRef::Record(fields) => fields.clone(),
        TsTypeRef::Named(name) => {
            let TsDeclaration::Interface(bound) = declarations.get(name)? else {
                return None;
            };
            if !bound.structural_record
                || !bound.parents.is_empty()
                || !bound.type_params.is_empty()
            {
                return None;
            }
            bound
                .members
                .iter()
                .map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    property.computed_key.is_none().then(|| TsRecordField {
                        name: property.name.clone(),
                        private_symbol: false,
                        optional: property.optional,
                        readonly: property.readonly,
                        ty: property.ty.clone(),
                    })
                })
                .collect::<Option<Vec<_>>>()?
        }
        _ => return None,
    };
    for field in &mut fields {
        let host = match field.ty {
            TsTypeRef::Object => "std.js.Object",
            TsTypeRef::Unknown => "std.js.Unknown",
            _ => continue,
        };
        field.ty = TsTypeRef::Named(host.into());
    }
    Some(fields)
}

fn mapped_record_bound(
    bound: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<String> {
    let fields = record_bound_fields(bound, declarations)?;
    map_ts_type_to_terlan(&TsTypeRef::Record(fields)).terlan_type
}

fn map_indexed_method(
    interface: &TsInterfaceDeclaration,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method || !method.type_params.is_empty() {
        return None;
    }
    let mut method = method.clone();
    let single_parameter = method.params.len() == 1;
    let mut projections = Vec::new();
    let mut string_key_bounds = Vec::<[String; 2]>::new();
    let mut supplied_key_name = None;
    for parameter in &mut method.params {
        if let Some(object) = string_key_object(&parameter.ty, declarations) {
            if parameter.rest || (parameter.optional && !single_parameter) {
                return None;
            }
            let shape = project_indexed_type(interface, object, declarations, &mut projections)?;
            let mut key = "TRecordKey".to_owned();
            while interface.type_params.contains(&key)
                || string_key_bounds
                    .iter()
                    .any(|[_, existing]| existing == &key)
            {
                key.push('_');
            }
            string_key_bounds.push([shape, key.clone()]);
            parameter.ty = TsTypeRef::Named(key);
            if parameter.optional {
                supplied_key_name = Some(source_name_to_terlan_identifier(&parameter.name));
                parameter.optional = false;
            }
        } else if matches!(parameter.ty, TsTypeRef::Indexed { .. }) {
            let value =
                project_indexed_type(interface, &parameter.ty, declarations, &mut projections)?;
            parameter.ty = TsTypeRef::Named(value);
        }
    }
    if matches!(method.return_type, TsTypeRef::Indexed { .. }) {
        let value = project_indexed_type(
            interface,
            &method.return_type,
            declarations,
            &mut projections,
        )?;
        method.return_type = TsTypeRef::Named(value);
    }
    let first = projections.first()?;
    let mut plan = map_method(&interface.name, this_type, &method, false, &mut Vec::new())?;
    if let Some(key) = supplied_key_name {
        plan.terlan_name = format!("{}_{key}", plan.terlan_name);
    }
    plan.type_params.push(first.shape.clone());
    plan.type_constraints.push(first.shape_bound.clone());
    for projection in &projections {
        plan.type_params.push(projection.value.clone());
        plan.type_constraints.push(None);
    }
    plan.field_projections = projections;
    for [_, key] in &string_key_bounds {
        plan.type_params.push(key.clone());
        plan.type_constraints.push(None);
    }
    plan.string_key_bounds = string_key_bounds;
    Some(plan)
}

fn map_closed_indexed_method(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.optional || method.explicit_this || method.type_defaults.iter().any(Option::is_some) {
        return None;
    }
    let TsTypeRef::Named(shape) = super::ts_parser_adapter::indexed_lookup_object(method)? else {
        return None;
    };
    let mut overloads = interface.members.iter().filter(|member| {
        matches!(member, TsInterfaceMember::Method(other)
            if other.name == method.name && other.fixed_key.is_none())
    });
    if overloads.nth(1).is_some() {
        return None;
    }
    let declaration = declarations.get(shape)?;
    let fields = record_shapes::closed_record(declaration)?;
    if fields.is_empty() || fields.iter().any(|field| !field.required) {
        return None;
    }
    let raw = |value: &TsTypeRef| is_raw_host_value(value, declarations);
    let all_raw = match declaration {
        TsDeclaration::Interface(record) => record.members.iter().all(
            |member| matches!(member, TsInterfaceMember::Property(property) if raw(&property.ty)),
        ),
        TsDeclaration::TypeAlias(record) => record
            .ty
            .record_fields()?
            .iter()
            .all(|field| raw(&field.ty)),
        _ => false,
    };
    if !all_raw {
        return None;
    }
    let key = method.type_params.first()?.clone();
    let value = record_narrowing::fresh_name("TFieldValue", |name| {
        name != key
            && !interface
                .type_params
                .iter()
                .any(|parameter| parameter == name)
    });
    let mut signature = method.clone();
    signature.type_constraints[0] = None;
    signature.type_params.push(value.clone());
    signature.type_constraints.push(None);
    signature.type_defaults.push(None);
    signature.return_type = TsTypeRef::Named(value.clone());
    let mut plan = map_method(
        &interface.name,
        receiver,
        &signature,
        false,
        &mut Vec::new(),
    )?;
    plan.field_projections.push(FieldProjection {
        kind: RecordFieldBound::Required,
        shape: shape.clone(),
        shape_bound: None,
        key: FieldKey::Parameter(key.clone()),
        value,
    });
    plan.string_key_bounds.push([shape.clone(), key]);
    Some(plan)
}

fn project_indexed_type(
    interface: &TsInterfaceDeclaration,
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
    projections: &mut Vec<FieldProjection>,
) -> Option<String> {
    let projection = field_projection(
        &interface.type_params,
        &interface.type_constraints,
        ty,
        declarations,
    )?;
    Some(push_field_projection(projection, projections))
}

fn push_field_projection(
    mut projection: FieldProjection,
    projections: &mut Vec<FieldProjection>,
) -> String {
    if let Some(existing) = projections
        .iter()
        .find(|existing| existing.shape == projection.shape && existing.key == projection.key)
    {
        return existing.value.clone();
    }
    while projections
        .iter()
        .any(|existing| existing.value == projection.value)
    {
        projection.value.push('_');
    }
    let value = projection.value.clone();
    projections.push(projection);
    value
}

fn string_key_object<'a>(
    ty: &'a TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<&'a TsTypeRef> {
    if let Some(object) = direct_string_key_object(ty) {
        return Some(object);
    }
    let TsTypeRef::Generic { name, args } = ty else {
        return None;
    };
    let TsDeclaration::TypeAlias(alias) = declarations.get(name)? else {
        return None;
    };
    let [argument] = args.as_slice() else {
        return None;
    };
    let [parameter] = alias.type_params.as_slice() else {
        return None;
    };
    if !matches!(
        alias.type_constraints.as_slice(),
        [None | Some(TsTypeRef::Object | TsTypeRef::ObjectBound)]
    ) && !matches!(alias.type_constraints.as_slice(), [Some(TsTypeRef::Named(name))] if name == "std.js.Object")
    {
        return None;
    }
    matches!(direct_string_key_object(&alias.ty), Some(TsTypeRef::Named(name)) if name == parameter)
        .then_some(argument)
}

fn direct_string_key_object(ty: &TsTypeRef) -> Option<&TsTypeRef> {
    match ty {
        TsTypeRef::StringKeys(object) => Some(object),
        TsTypeRef::Generic { name, args } if name == "Extract" => match args.as_slice() {
            [TsTypeRef::KeyOf(object), TsTypeRef::Primitive(TsPrimitiveType::String)] => {
                Some(object)
            }
            _ => None,
        },
        _ => None,
    }
}
// A getter obtains the type arguments from its receiver. The input marker
// still belongs to the original declaration when planning a constructor.
fn project_property_result(ty: &mut TsTypeRef) -> bool {
    let mut changed = false;
    while let TsTypeRef::NoInfer(value) = ty {
        *ty = value.as_ref().clone();
        changed = true;
    }
    ty.for_each_child_mut(|child| changed |= project_property_result(child));
    changed
}

/// Map readonly arrays of declared string literals for property access while
/// leaving the source type available to record constructor planning.
fn project_readonly_literal_arrays(
    ty: &mut TsTypeRef,
    declarations: &BTreeMap<String, &TsDeclaration>,
) {
    if let TsTypeRef::Union(arms) = ty {
        for arm in arms {
            project_readonly_literal_arrays(arm, declarations);
        }
    } else if let TsTypeRef::ReadonlyArray(item) = ty {
        if matches!(item.as_ref(), TsTypeRef::Named(name)
            if matches!(declarations.get(name), Some(TsDeclaration::TypeAlias(alias))
                if alias.type_params.is_empty() && alias.ty.string_literals().is_some()))
        {
            *ty = TsTypeRef::Generic {
                name: "std.js.ReadonlyArray".into(),
                args: vec![item.as_ref().clone()],
            };
        }
    }
}

/// Maps one TypeScript method into a DOM method plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `method`: neutral method declaration.
/// - `allow_partial`: allow omitting an optional suffix in declaration bindings.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomMethodPlan)` when the method or its callable prefix maps.
/// - `None` when a required type mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts method signature types and derives Terlan names without changing
///   the underlying JavaScript method name.
fn map_method(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    map_method_with_bounds(
        interface_name,
        this_type,
        method,
        allow_partial,
        None,
        skipped,
    )
}

fn map_method_with_bounds(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    declarations: Option<&BTreeMap<String, &TsDeclaration>>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    map_method_contract(
        interface_name,
        this_type,
        method,
        allow_partial,
        declarations,
        None,
        skipped,
    )
}

fn map_method_contract(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    allow_partial: bool,
    declarations: Option<&BTreeMap<String, &TsDeclaration>>,
    projected_return: Option<String>,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomMethodPlan> {
    let projected = variadic_calls::project_open_arguments(method, this_type);
    let method = projected.as_ref().unwrap_or(method);
    let anchors: BTreeSet<_> = method
        .params
        .iter()
        .filter(|param| !param.optional && !param.rest)
        .filter_map(|param| match &param.ty {
            TsTypeRef::Named(name) if method.type_params.contains(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mut params = Vec::new();
    for (index, param) in method.params.iter().enumerate() {
        let source = format!("{interface_name}.{} parameter {}", method.name, param.name);
        let rest = if param.rest && matches!(&param.ty, TsTypeRef::ReadonlyArray(_)) {
            declarations
                .and_then(|declarations| {
                    raw_host_value(&param.ty, declarations, &method.type_params)
                })
                .map(|ty| TsParameterDeclaration {
                    ty,
                    ..param.clone()
                })
        } else {
            None
        };
        let param = rest.as_ref().unwrap_or(param);
        let deferred = (allow_partial && !param.optional && !param.rest)
            .then(|| {
                let mut projected = param.clone();
                let mut found = false;
                let valid =
                    defer_inference(&mut projected.ty, &method.type_params, &anchors, &mut found);
                (valid && found).then_some(projected)
            })
            .flatten();
        let mapped = map_param(
            source,
            this_type,
            deferred.as_ref().unwrap_or(param),
            matches!(
                method.call_kind,
                TsCallKind::Call
                    | TsCallKind::GuardedCall
                    | TsCallKind::UnionCall
                    | TsCallKind::NonconstructibleCall
                    | TsCallKind::ClassConstruct
                    | TsCallKind::Construct
                    | TsCallKind::ModuleFunction
            ),
            skipped,
        );
        match mapped {
            Some(mut mapped) => {
                mapped.skip_inference = deferred.is_some();
                params.push(mapped);
            }
            None if allow_partial && method.params[index..].iter().all(|param| param.optional) => {
                break;
            }
            None => return None,
        }
    }

    let return_type =
        super::ts_parser_adapter::specialize_this_type(&method.return_type, this_type);
    let narrows_parameter = matches!(method.call_kind, TsCallKind::Predicate { .. });
    let return_type = if let Some(projected) = projected_return {
        projected
    } else {
        mapped_type_or_skip(
            format!("{interface_name}.{} return", method.name),
            map_ts_result_to_terlan(&return_type),
            skipped,
        )?
    };
    let return_type = if narrows_parameter {
        format!("Option[{return_type}]")
    } else if matches!(
        method.call_kind,
        TsCallKind::GuardedCall | TsCallKind::NonconstructibleCall | TsCallKind::ClassConstruct
    ) {
        format!("std.core.Option[{return_type}]")
    } else {
        return_type
    };

    let mut type_constraints = Vec::new();
    let mut record_bounds = Vec::new();
    let mut property_key_bounds = Vec::new();
    let mut object_bounds = Vec::new();
    let mut raw_value_bounds = Vec::new();
    let independent_result = !method.type_params.iter().any(|parameter| {
        super::ts_parser_adapter::mentions_type_parameter(&method.return_type, parameter)
    });
    for (name, constraint) in method.type_params.iter().zip(&method.type_constraints) {
        let ty = if let Some(constraint) = constraint {
            if *constraint == TsTypeRef::ObjectBound {
                object_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            if matches!(constraint, TsTypeRef::Generic { name, args }
                if name == "std.js.Record" && matches!(args.as_slice(), [TsTypeRef::Named(value)] if value == "std.js.Unknown"))
            {
                record_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            if matches!(constraint, TsTypeRef::KeyedRecord { keys, value }
                if keys.index_key_domains().is_some_and(|domains| domains.len() == 3)
                    && (value.as_ref() == &TsTypeRef::Unknown
                        || matches!(value.as_ref(), TsTypeRef::Named(name) if name == "std.js.Unknown")))
            {
                property_key_bounds.push(name.clone());
                raw_value_bounds.push(name.clone());
                type_constraints.push(None);
                continue;
            }
            let named_bound = declarations.is_some_and(|declarations| {
                supports_named_method_bound(constraint, declarations, independent_result)
            }) || matches!(constraint, TsTypeRef::Generic { name, .. }
                    if name == crate::support::js_binding_registry::TYPESCRIPT_ARGUMENT);
            if !matches!(constraint, TsTypeRef::Record(_)) && !named_bound {
                skipped.push(DomSkippedDeclaration {
                    source: format!("{interface_name}.{}", method.name),
                    reason: "ts_bindgen.unsupported_generic_constraint",
                    detail: if constraint.is_key_constraint() {
                        "the general key-dependent signature requires indexed return types".into()
                    } else {
                        "generic method constraints must not be erased".into()
                    },
                });
                return None;
            }
            let ty = super::ts_parser_adapter::specialize_this_type(constraint, this_type);
            Some(mapped_type_or_skip(
                format!("{interface_name}.{} constraint {name}", method.name),
                map_ts_type_to_terlan(&ty),
                skipped,
            )?)
        } else {
            None
        };
        type_constraints.push(ty);
    }

    Some(DomMethodPlan {
        explicit_receiver: None,
        partial: method.partial
            || !raw_value_bounds.is_empty()
            || params.len() != method.params.len()
            || (method.fixed_key.is_some() && method.call_kind != TsCallKind::Call),
        fixed_key: method.fixed_key.clone(),
        fixed_key_prefix: method.fixed_key_prefix.clone(),
        index_template: None,
        call_kind: method.call_kind,
        type_params: method.type_params.clone(),
        type_constraints,
        callable_bounds: Vec::new(),
        record_bounds,
        property_key_bounds,
        object_bounds,
        field_projections: Vec::new(),
        string_key_bounds: Vec::new(),
        raw_value_bounds,
        omittable_record: None,
        payload_bound: None,
        application: None,
        record_guard: None,
        string_templates: None,
        js_name: method.name.clone(),
        terlan_name: match method.call_kind {
            TsCallKind::Call
            | TsCallKind::GuardedCall
            | TsCallKind::UnionCall
            | TsCallKind::NonconstructibleCall => "call".into(),
            TsCallKind::Construct | TsCallKind::ClassConstruct => "new".into(),
            TsCallKind::Index { .. } | TsCallKind::IndexSet => {
                let domain = method.name.trim_start_matches('[').trim_end_matches(']');
                let prefix = if method.call_kind == TsCallKind::IndexSet {
                    "set"
                } else {
                    "get"
                };
                format!("{prefix}_{domain}_index")
            }
            TsCallKind::Method
            | TsCallKind::ModuleFunction
            | TsCallKind::ModuleValue
            | TsCallKind::Predicate { .. } => match &method.fixed_key {
                Some(key) => {
                    let prefix = method.fixed_key_prefix.iter().fold(
                        method.name.clone(),
                        |name, literal| {
                            let label = literal
                                .split('/')
                                .rfind(|part| !part.is_empty())
                                .unwrap_or(literal);
                            format!("{name}_{label}")
                        },
                    );
                    source_name_to_terlan_identifier(&format!("{prefix}_{key}"))
                }
                None => source_name_to_terlan_identifier(&method.name),
            },
            TsCallKind::TuplePack
            | TsCallKind::RecordEntries
            | TsCallKind::Identity
            | TsCallKind::ReceiverFactory { .. }
            | TsCallKind::RecordNarrow
            | TsCallKind::RecordKeyNarrow
            | TsCallKind::StringNarrow
            | TsCallKind::PrimitiveNarrow
            | TsCallKind::ArrayNarrow
            | TsCallKind::ReceiverCall { .. } => {
                unreachable!("synthetic method is mapped separately")
            }
        },
        doc: method.doc.clone(),
        optional: method.optional,
        params,
        return_type,
        undefined_only: undefined_only(&method.return_type, false),
    })
}

// Follow aliases to host interfaces or named dictionaries. Direct dictionary
// bounds can use the existing string-key or method application plans.
fn supports_named_method_bound<'a>(
    mut bound: &'a TsTypeRef,
    declarations: &BTreeMap<String, &'a TsDeclaration>,
    independent_result: bool,
) -> bool {
    let mut visited = BTreeSet::new();
    loop {
        let (TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. }) = bound else {
            return false;
        };
        if name.starts_with("std.js.Dom.") || (name == "std.js.Record" && !visited.is_empty()) {
            return true;
        }
        if !visited.insert(name) {
            return false;
        }
        match declarations.get(name) {
            Some(declaration @ TsDeclaration::Interface(interface)) => {
                return (!interface.plain_record
                    && !interface.structural_record
                    && interface.alias.is_none())
                    || (independent_result
                        && interface.parents.is_empty()
                        && interface.alias.is_none()
                        && record_shapes::closed_record(declaration).is_some());
            }
            Some(declaration @ TsDeclaration::TypeAlias(alias)) => {
                if independent_result && record_shapes::closed_record(declaration).is_some() {
                    return true;
                }
                bound = &alias.ty;
            }
            _ => return false,
        }
    }
}

/// A whole argument can be checked after inference when its method type
/// parameters are all wrapped in NoInfer and have required input sources.
fn defer_inference(
    ty: &mut TsTypeRef,
    type_params: &[String],
    anchors: &BTreeSet<&str>,
    found: &mut bool,
) -> bool {
    if let TsTypeRef::NoInfer(operand) = ty {
        if !matches!(operand.as_ref(), TsTypeRef::Named(name) if anchors.contains(name.as_str())) {
            return false;
        }
        *found = true;
        *ty = operand.as_ref().clone();
        return true;
    }
    if matches!(ty, TsTypeRef::Named(name) if type_params.contains(name)) {
        return false;
    }
    let mut valid = true;
    ty.for_each_child_mut(|child| valid &= defer_inference(child, type_params, anchors, found));
    valid
}

fn map_index_members(
    interface_name: &str,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Vec<DomMemberPlan> {
    let TsCallKind::Index { readonly } = method.call_kind else {
        return Vec::new();
    };
    let Some(domains) = index_domains(&method.params[0].ty) else {
        skipped.push(DomSkippedDeclaration {
            source: format!("{interface_name}.{}", method.name),
            reason: "ts_bindgen.unsupported_index_key",
            detail:
                "index bindings require a string, number, symbol, or single-string template key"
                    .into(),
        });
        return Vec::new();
    };
    let value_type = index_value_type(&method.return_type);
    let mut result = Vec::new();
    for (name, key, template) in domains {
        let mut operation = method.clone();
        operation.name = name;
        operation.params[0].ty = key;
        if template.is_some() {
            operation.params[0].name = "key_fragment".into();
        }
        operation.return_type = index_read_type(&value_type);
        if let Some(mut reader) = map_method(interface_name, this_type, &operation, false, skipped)
        {
            apply_index_template(&mut reader, "get", &template);
            result.push(DomMemberPlan::Method(Box::new(reader)));
        }
        if readonly {
            continue;
        }
        operation.call_kind = TsCallKind::IndexSet;
        operation.params.push(TsParameterDeclaration {
            name: "value".into(),
            ty: value_type.clone(),
            optional: false,
            rest: false,
        });
        operation.return_type = TsTypeRef::Primitive(TsPrimitiveType::Void);
        if let Some(mut writer) = map_method(interface_name, this_type, &operation, false, skipped)
        {
            apply_index_template(&mut writer, "set", &template);
            result.push(DomMemberPlan::Method(Box::new(writer)));
        }
    }
    result
}

type IndexDomain = (String, TsTypeRef, Option<[String; 2]>);

fn index_domains(key: &TsTypeRef) -> Option<Vec<IndexDomain>> {
    if let Some(domains) = key.index_key_domains() {
        return Some(
            domains
                .into_iter()
                .map(|(domain, key)| (format!("[{domain}]"), key.clone(), None))
                .collect(),
        );
    }
    if let TsTypeRef::Union(arms) = key {
        let mut domains = BTreeMap::new();
        for arm in arms {
            for domain in index_domains(arm)? {
                domains.insert(domain.0.clone(), domain);
            }
        }
        return Some(domains.into_values().collect());
    }
    let (prefix, suffix) = key.index_template()?;
    Some(vec![(
        template_index_name(prefix, suffix),
        TsTypeRef::Primitive(TsPrimitiveType::String),
        Some([prefix.into(), suffix.into()]),
    )])
}

fn apply_index_template(method: &mut DomMethodPlan, verb: &str, template: &Option<[String; 2]>) {
    let Some([prefix, suffix]) = template else {
        return;
    };
    let identifier = |value: &str| {
        let name = source_name_to_terlan_identifier(value);
        let name = name.trim_matches('_');
        if name.is_empty() {
            "key".into()
        } else {
            name.to_owned()
        }
    };
    method.terlan_name = match (prefix.is_empty(), suffix.is_empty()) {
        (_, true) => format!("{verb}_{}_index", identifier(prefix)),
        (true, false) => format!("{verb}_index_ending_{}", identifier(suffix)),
        (false, false) => format!(
            "{verb}_{}_index_ending_{}",
            identifier(prefix),
            identifier(suffix)
        ),
    };
    method.index_template.clone_from(template);
}

fn index_value_type(value: &TsTypeRef) -> TsTypeRef {
    match value {
        TsTypeRef::Primitive(TsPrimitiveType::Void) => TsTypeRef::Named("std.js.Undefined".into()),
        TsTypeRef::Union(arms) => TsTypeRef::Union(arms.iter().map(index_value_type).collect()),
        other => other.clone(),
    }
}

fn index_read_type(value: &TsTypeRef) -> TsTypeRef {
    if matches!(
        value,
        TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
    ) {
        return TsTypeRef::Generic {
            name: "std.js.Callable.UndefinedOr".into(),
            args: vec![value.clone()],
        };
    }
    let missing = TsTypeRef::Named("std.js.Undefined".into());
    if value == &missing || matches!(value, TsTypeRef::Named(name) if name == "std.js.Unknown") {
        return value.clone();
    }
    let mut arms = match value {
        TsTypeRef::Union(arms) => arms.clone(),
        value => vec![value.clone()],
    };
    if !arms.contains(&missing) {
        arms.push(missing);
    }
    TsTypeRef::Union(arms)
}

/// Keeps the call open over input and result types whose exact application
/// can be proved by the declaration evaluator.
fn application_method(
    interface: &TsInterfaceDeclaration,
    this_type: &TsTypeRef,
    method: &TsMethodDeclaration,
    opaque_types: &BTreeSet<String>,
) -> Option<DomMethodPlan> {
    let (input, argument) = method.application_input()?;
    if !has_opaque_generic_result(method, opaque_types)
        || interface.type_params.contains(input)
        || interface.members.iter().filter(|member| {
            matches!(member, TsInterfaceMember::Method(candidate) if candidate.name == method.name
                && (argument == MethodApplicationArgument::Value
                    || (!candidate.type_params.is_empty() && candidate.type_defaults[1..].iter().all(Option::is_some))))
                || matches!(member, TsInterfaceMember::Unsupported(candidate) if candidate.source == method.name)
        }).count() != 1
    {
        return None;
    }
    let namespace = binding_namespace(&interface.namespace);
    let operation = format!(
        "{namespace}.{}.{}",
        terlan_type_name(&interface.name),
        method.name
    );
    let mut shape = method.clone();
    shape.type_constraints.fill(None);
    if argument == MethodApplicationArgument::Value {
        let mut output = "BindingOutput".to_string();
        while &output == input || interface.type_params.contains(&output) {
            output.push('_');
        }
        shape.type_params.push(output.clone());
        shape.type_constraints.push(None);
        shape.params[0].ty = TsTypeRef::Named(input.clone());
        shape.return_type = TsTypeRef::Named(output);
    }
    let mut plan = map_method(&interface.name, this_type, &shape, false, &mut Vec::new())?;
    plan.partial = true;
    plan.application = Some(MethodApplicationPlan::Open {
        operation,
        argument,
    });
    Some(plan)
}

fn has_opaque_generic_result(
    method: &TsMethodDeclaration,
    opaque_types: &BTreeSet<String>,
) -> bool {
    matches!(&method.return_type, TsTypeRef::Generic { name, .. } if opaque_types.contains(name))
}

/// An optional generic value can itself be null; only its declared absence is None.
fn undefined_only(ty: &TsTypeRef, optional: bool) -> bool {
    fn contains(ty: &TsTypeRef, null: bool) -> bool {
        match ty {
            TsTypeRef::Null => null,
            TsTypeRef::Undefined => !null,
            TsTypeRef::Union(types) => types.iter().any(|ty| contains(ty, null)),
            _ => false,
        }
    }
    (optional || contains(ty, false)) && !contains(ty, true)
}

/// Maps one TypeScript method parameter into a DOM parameter plan.
///
/// Inputs:
/// - `interface_name`: source interface name for diagnostics.
/// - `method_name`: source method name for diagnostics.
/// - `param`: neutral parameter declaration.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(DomParamPlan)` when the parameter type maps successfully.
/// - `None` when mapping is skipped with diagnostics.
///
/// Transformation:
/// - Converts the parameter type and normalizes the generated Terlan parameter
///   name.
fn map_param(
    source: String,
    this_type: &TsTypeRef,
    param: &TsParameterDeclaration,
    callable: bool,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<DomParamPlan> {
    let mut ty = super::ts_parser_adapter::specialize_this_type(&param.ty, this_type);
    if callable
        && !param.optional
        && (ty == TsTypeRef::Undefined
            || matches!(&ty, TsTypeRef::Union(arms) if arms.contains(&TsTypeRef::Undefined)))
    {
        // A required JavaScript undefined is a value and occupies its slot.
        ty = record_variants::raw_nullish(&ty);
    }
    let terlan_type = mapped_type_or_skip(source, map_ts_type_to_terlan(&ty), skipped)?;
    let optional_alternatives = match &ty {
        TsTypeRef::Union(arms)
            if callable
                && param.optional
                && arms.iter().all(|arm| {
                    !matches!(
                        arm,
                        TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never
                    )
                }) =>
        {
            arms.iter()
                .filter_map(|arm| {
                    map_ts_type_to_terlan(&TsTypeRef::Union(vec![arm.clone()])).terlan_type
                })
                .collect()
        }
        _ => Vec::new(),
    };

    Some(DomParamPlan {
        js_name: param.name.clone(),
        terlan_name: source_name_to_terlan_identifier(&param.name),
        optional: param.optional,
        rest: param.rest,
        skip_inference: false,
        terlan_type,
        optional_alternatives,
    })
}

/// Extracts a mapped Terlan type or records skip diagnostics.
///
/// Inputs:
/// - `source`: source declaration path for diagnostics.
/// - `mapping`: T0.3 type mapping result.
/// - `skipped`: shared skipped-declaration accumulator.
///
/// Output:
/// - `Some(String)` when a Terlan type was produced.
/// - `None` when one or more skip diagnostics were recorded.
///
/// Transformation:
/// - Converts type-level skip diagnostics into DOM declaration skip entries.
fn mapped_type_or_skip(
    source: String,
    mapping: TsTypeMapping,
    skipped: &mut Vec<DomSkippedDeclaration>,
) -> Option<String> {
    if let Some(terlan_type) = mapping.terlan_type {
        return Some(terlan_type);
    }

    for skip in mapping.skipped {
        skipped.push(skip_to_dom_skipped(source.clone(), skip));
    }
    None
}

/// Converts a type skip diagnostic into a DOM skip diagnostic.
///
/// Inputs:
/// - `source`: declaration path where the skip occurred.
/// - `skip`: type-level skip diagnostic.
///
/// Output:
/// - DOM-level skip diagnostic.
///
/// Transformation:
/// - Preserves the stable reason code and carries the source type label into
///   generated-manifest-ready detail text.
fn skip_to_dom_skipped(source: String, skip: TsTypeSkip) -> DomSkippedDeclaration {
    DomSkippedDeclaration {
        source,
        reason: skip.reason,
        detail: skip.source,
    }
}

// Read access may safely widen literal types; writes must preserve the full
// declaration contract. Opaque generic payloads retain their original type.
fn writable_type(ty: &TsTypeRef, type_params: &[String]) -> bool {
    use super::ts_type_mapping::TsPrimitiveType;
    match ty {
        TsTypeRef::Primitive(
            TsPrimitiveType::String | TsPrimitiveType::Number | TsPrimitiveType::Boolean,
        ) => true,
        TsTypeRef::Named(name) => type_params.contains(name),
        TsTypeRef::Array(inner) => writable_type(inner, type_params),
        TsTypeRef::Union(types) => types.iter().all(|ty| {
            matches!(ty, TsTypeRef::Null | TsTypeRef::Undefined) || writable_type(ty, type_params)
        }),
        _ => false,
    }
}

fn typed_opaque_field(ty: &TsTypeRef, opaque_types: &BTreeSet<String>) -> bool {
    match ty {
        TsTypeRef::Named(name) => opaque_types.contains(name),
        TsTypeRef::Generic { name, args } if name == "std.js.Record" => {
            matches!(args.as_slice(), [TsTypeRef::Named(value)] if opaque_types.contains(value))
        }
        _ => false,
    }
}

fn raw_readonly_array(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    matches!(ty, TsTypeRef::Generic { name, .. } if name == "std.js.ReadonlyArray")
        && record_variants::recursive_unions::is_raw_value(ty, declarations)
}

fn raw_union_field(ty: &TsTypeRef, declarations: &BTreeMap<String, &TsDeclaration>) -> bool {
    let resolved = match ty {
        TsTypeRef::Named(name) => match declarations.get(name) {
            Some(TsDeclaration::TypeAlias(alias)) if alias.type_params.is_empty() => &alias.ty,
            _ => return false,
        },
        value => value,
    };
    matches!(resolved, TsTypeRef::Union(arms) if arms.len() > 1)
        && record_variants::recursive_unions::is_raw_value(ty, declarations)
}
