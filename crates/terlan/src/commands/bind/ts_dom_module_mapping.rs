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

#[path = "ts_dom_alias_mapping.rs"]
mod alias_mapping;
#[path = "ts_conditional_tuple_calls.rs"]
mod conditional_tuple_calls;
#[path = "ts_constructor_aliases.rs"]
mod constructor_aliases;
#[path = "ts_indexed_callbacks.rs"]
mod indexed_callbacks;
#[path = "ts_indexed_records.rs"]
mod indexed_records;
#[path = "ts_dom_interface_mapping.rs"]
mod interface_mapping;
#[path = "ts_key_path_methods.rs"]
mod key_path_methods;
#[path = "ts_keyed_payload_methods.rs"]
mod keyed_payload_methods;
#[path = "ts_keyed_record_views.rs"]
mod keyed_record_views;
#[path = "ts_method_applications.rs"]
mod method_applications;
#[path = "ts_dom_method_mapping.rs"]
mod method_mapping;
#[path = "ts_named_record_unions.rs"]
mod named_record_unions;
#[path = "ts_dom_mapping_orchestration.rs"]
mod orchestration;
#[path = "ts_partial_record_methods.rs"]
mod partial_record_methods;
#[path = "ts_dom_property_mapping.rs"]
mod property_mapping;
#[path = "ts_record_index_aliases.rs"]
mod record_index_aliases;
#[path = "ts_record_narrowing.rs"]
mod record_narrowing;
#[path = "ts_record_shapes.rs"]
pub(super) mod record_shapes;
#[path = "ts_record_variants.rs"]
mod record_variants;
#[path = "ts_dom_type_helpers.rs"]
mod type_helpers;
#[path = "ts_variadic_calls.rs"]
mod variadic_calls;

pub(super) use alias_mapping::*;
pub(super) use interface_mapping::*;
pub(super) use method_mapping::*;
pub(super) use orchestration::*;
pub(super) use property_mapping::*;
pub(super) use record_variants::recursive_unions::{
    is_raw_value as is_raw_host_value, raw_value as raw_host_value,
};
use record_variants::{RecordParameterModules, RecordVariant};
pub(super) use type_helpers::*;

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
        crate::terlan_hir::render_head_generic_bounds(&bounds, &self.type_parameters())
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
    pub(super) fn constraint_list(&self, receiver: &str, generics: &[String]) -> String {
        let mut constraints = self
            .callable_bounds
            .iter()
            // A concrete function shape already proves Callable. Keep this
            // evidence in the manifest, without inventing a source type binder.
            .filter(|ty| {
                !matches!(
                    crate::terlan_typeck::core_type_from_text(ty),
                    Some(crate::terlan_typeck::CoreType::Arrow { .. })
                )
            })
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
        crate::terlan_hir::render_head_generic_bounds(&constraints, generics)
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
