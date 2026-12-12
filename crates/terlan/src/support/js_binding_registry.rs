//! Loads generated TypeScript host contracts for the selected JavaScript build.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

mod manifest;
mod queries;

const BUNDLED_MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../std/js/manifests/std_js_bindings.json"
));
pub(crate) const METHOD_APPLICATION_BOUND: &str = "std.js.Callable.TypeScriptMethod";
pub(crate) const RECORD_FIELD_TYPE_BOUND: &str = "std.js.Record.FieldType";
pub(crate) const RECORD_CONDITIONAL_FIELD_TYPE_BOUND: &str = "std.js.Record.ConditionalFieldType";
pub(crate) const RECORD_PROPERTY_TYPE_BOUND: &str = "std.js.Record.PropertyType";
pub(crate) const RECORD_RECORD_PROPERTY_TYPE_BOUND: &str = "std.js.Record.RecordPropertyType";
pub(crate) const RECORD_KEY_DEPENDENT_FIELD_BOUND: &str = "std.js.Record.KeyDependentFieldType";
pub(crate) const RECORD_STRING_KEY_BOUND: &str = "std.js.Record.StringKey";
pub(crate) const RECORD_WRITABLE_KEY_BOUND: &str = "std.js.Record.WritableKey";
pub(crate) const RECORD_PROPERTY_AT: &str = "std.js.Record.RecordPropertyAt";
pub(crate) const RECORD_INDEX: &str = "std.js.Record.Index";
pub(crate) const RECORD_READ_INDEX: &str = "std.js.Record.ReadIndex";
pub(crate) const RECORD_WRITE_INDEX: &str = "std.js.Record.WriteIndex";
pub(crate) const RECORD_READONLY_FIELD: &str = "std.js.Record.ReadonlyField";
pub(crate) const RECORD_KEY_OF: &str = "std.js.Record.KeyOf";
pub(crate) const RECORD_INFER_REQUIRED: &str = "std.js.Record.InferRequired";
pub(crate) const TYPESCRIPT_EVALUATE: &str = "std.js.TypeScript.Evaluate";
pub(crate) const TYPESCRIPT_ARGUMENT: &str = "std.js.TypeScript.Argument";
pub(crate) const FUNCTION_OR_CONSTRUCTOR: &str = "std.js.Callable.FunctionOrConstructor";
pub(crate) const FROM_CONSTRUCTOR: &str = "std.js.Callable.FromConstructor";
pub(crate) const CONSTRUCTOR_INSTANCE: &str = "std.js.Callable.ConstructorInstance";
pub(crate) const MAP_CONSTRUCTOR_INSTANCE: &str = "std.js.Callable.MapConstructorInstance";
pub(crate) const CONSTRUCTOR_ARGUMENTS: &str = "std.js.Callable.ConstructorArguments";
pub(crate) const CONSTRUCTOR_RESULT: &str = "std.js.Callable.ConstructorResult";
pub(crate) const STRING_LITERAL: &str = "std.js.String.Literal";

pub(crate) fn record_key_matches(source: &str, key: &str) -> bool {
    source == key || serde_json::from_str::<String>(source).is_ok_and(|name| name == key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordFieldBound {
    Required,
    Conditional,
    Property,
    RecordProperty,
    KeyDependent,
}

impl RecordFieldBound {
    pub(crate) fn from_canonical_name(name: &str) -> Option<Self> {
        match name {
            RECORD_FIELD_TYPE_BOUND => Some(Self::Required),
            RECORD_CONDITIONAL_FIELD_TYPE_BOUND => Some(Self::Conditional),
            RECORD_PROPERTY_TYPE_BOUND => Some(Self::Property),
            RECORD_RECORD_PROPERTY_TYPE_BOUND => Some(Self::RecordProperty),
            RECORD_KEY_DEPENDENT_FIELD_BOUND => Some(Self::KeyDependent),
            _ => None,
        }
    }

    pub(crate) fn requires_presence(self) -> bool {
        !matches!(self, Self::Property | Self::RecordProperty)
    }

    pub(crate) fn canonical_name(self) -> &'static str {
        match self {
            Self::Required => RECORD_FIELD_TYPE_BOUND,
            Self::Conditional => RECORD_CONDITIONAL_FIELD_TYPE_BOUND,
            Self::Property => RECORD_PROPERTY_TYPE_BOUND,
            Self::RecordProperty => RECORD_RECORD_PROPERTY_TYPE_BOUND,
            Self::KeyDependent => RECORD_KEY_DEPENDENT_FIELD_BOUND,
        }
    }
}

pub(crate) enum RecordKeys {
    All,
    Finite(BTreeSet<String>),
}

impl RecordKeys {
    pub(crate) fn union(&mut self, other: Self) {
        match other {
            Self::All => *self = Self::All,
            Self::Finite(keys) => {
                if let Self::Finite(existing) = self {
                    existing.extend(keys);
                }
            }
        }
    }

    /// A missing key requests the element type shared by all string names.
    pub(crate) fn selections(&self) -> impl Iterator<Item = Option<&str>> {
        let finite = match self {
            Self::Finite(keys) => Some(keys),
            Self::All => None,
        };
        std::iter::once(None)
            .take(usize::from(finite.is_none()))
            .chain(finite.into_iter().flatten().map(|key| Some(key.as_str())))
    }

    pub(crate) fn intersect(&mut self, other: Self) {
        if let Self::Finite(keys) = other {
            match self {
                Self::All => *self = Self::Finite(keys),
                Self::Finite(common) => common.retain(|key| keys.contains(key)),
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Finite(keys) if keys.is_empty())
    }

    pub(crate) fn is_subset_of(&self, other: &Self) -> bool {
        match (self, other) {
            (_, Self::All) => true,
            (Self::Finite(keys), Self::Finite(other)) => keys.is_subset(other),
            (Self::All, Self::Finite(_)) => false,
        }
    }
}

#[derive(serde::Deserialize)]
struct Manifest {
    outputs: Vec<Module>,
    #[serde(default)]
    method_applications: Vec<MethodApplication>,
    #[serde(default)]
    typescript_method_programs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    typescript_literal_method_programs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    typescript_indexed_result_programs: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    indexed_receiver_lookups: Vec<IndexedReceiverLookup>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
pub(crate) struct IndexedReceiverLookup {
    pub(crate) receiver: String,
    pub(crate) js_name: String,
    pub(crate) record_parameter: usize,
    pub(crate) static_keys: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) constrained_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) distributive_result: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) result_cases: Vec<IndexedReceiverResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) result_program: Option<String>,
}

/// A conditional result proved for an application of a particular host type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
pub(crate) struct IndexedReceiverResult {
    pub(crate) input: String,
    pub(crate) input_arity: usize,
    pub(crate) output: String,
    pub(crate) output_arguments: Vec<usize>,
}

const INDEXED_METHOD_PREFIX: &str = "$indexed$";

impl IndexedReceiverLookup {
    pub(crate) fn has_conditional_result(&self) -> bool {
        !self.result_cases.is_empty() || self.result_program.is_some()
    }

    pub(crate) fn native_operation(&self, method: &str) -> String {
        format!("{}.{INDEXED_METHOD_PREFIX}{method}", self.receiver)
    }

    pub(crate) fn result_case(&self, input: &str, arity: usize) -> Option<&IndexedReceiverResult> {
        let input = primary_type_module(input);
        self.result_cases
            .iter()
            .find(|case| case.input == input && case.input_arity == arity)
    }
}

fn primary_type_module(path: &str) -> &str {
    path.rsplit_once('.')
        .filter(|(module, name)| module.rsplit('.').next() == Some(*name))
        .map_or(path, |(module, _)| module)
}

#[derive(serde::Deserialize)]
struct Module {
    module: String,
    #[serde(default)]
    source: Option<PathBuf>,
    #[serde(default)]
    string_literal_domain: Option<Vec<String>>,
    #[serde(default)]
    object_type: bool,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    typescript_type: Option<TypeScriptType>,
    #[serde(default)]
    typescript_heritage: Option<TypeScriptHeritage>,
    #[serde(default)]
    typescript_record_keys: Option<Vec<String>>,
    #[serde(default)]
    typescript_record_shape: Option<TypeScriptRecordShape>,
    #[serde(default)]
    typescript_dictionary_shape: Option<TypeScriptValueShape>,
    #[serde(default)]
    typescript_property_key_record: bool,
    #[serde(default)]
    typescript_constructor_signature: Option<TypeScriptConstructorSignature>,
    #[serde(default)]
    typescript_type_program: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct TypeScriptConstructorSignature {
    pub(crate) parameters: Vec<String>,
    pub(crate) instance: String,
    pub(crate) factory: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum TypeScriptValueShape {
    Type(String),
    Application {
        constructor: String,
        arguments: Vec<TypeScriptValueShape>,
    },
    Function {
        parameters: Vec<TypeScriptValueShape>,
        result: Box<TypeScriptValueShape>,
    },
    Record(TypeScriptRecordShape),
    Dictionary(Box<TypeScriptValueShape>),
    ReadonlyDictionary(Box<TypeScriptValueShape>),
    Union(Vec<TypeScriptValueShape>),
}

impl TypeScriptValueShape {
    pub(crate) fn dictionary_element(&self) -> Option<(&Self, bool)> {
        match self {
            Self::Dictionary(value) => Some((value, false)),
            Self::ReadonlyDictionary(value) => Some((value, true)),
            _ => None,
        }
    }
}

pub(crate) type TypeScriptRecordShape = Vec<TypeScriptRecordField>;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct TypeScriptRecordField {
    pub(crate) key: String,
    pub(crate) required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) readonly: bool,
    pub(crate) value: TypeScriptValueShape,
}

#[derive(serde::Deserialize)]
pub(crate) struct TypeScriptHeritage {
    pub(crate) parameters: Vec<String>,
    pub(crate) parents: Vec<String>,
}

#[derive(Clone, serde::Deserialize)]
pub(crate) struct TypeScriptType {
    pub(crate) source: PathBuf,
    pub(crate) name: String,
}

#[derive(Clone, serde::Deserialize)]
pub(crate) struct Member {
    pub(crate) name: String,
    pub(crate) js_name: String,
    #[serde(default)]
    pub(crate) js_module: Option<String>,
    pub(crate) kind: String,
    pub(crate) arity: usize,
    pub(crate) return_type: String,
    #[serde(default)]
    type_parameters: Vec<String>,
    #[serde(default)]
    pub(crate) optional_method: bool,
    #[serde(default)]
    receiver_type: Option<String>,
    #[serde(default)]
    specializes: Option<String>,
    #[serde(default)]
    type_application: Option<String>,
    #[serde(default)]
    application_argument: MethodApplicationArgument,
    #[serde(default)]
    pub(crate) fixed_key: Option<String>,
    #[serde(default)]
    pub(crate) fixed_key_prefix: Vec<String>,
    #[serde(default)]
    receiver_alias_of: Option<String>,
    #[serde(default)]
    receiver_overload_of: Option<String>,
    #[serde(default)]
    conditionally_omittable_payload: bool,
    #[serde(default)]
    conditionally_omittable_record: Option<usize>,
    #[serde(default)]
    pub(crate) index_template: Option<[String; 2]>,
    #[serde(default)]
    pub(crate) parameters: Vec<Parameter>,
    #[serde(default)]
    pub(crate) js_names: Vec<String>,
    #[serde(default)]
    pub(crate) shape: Option<BindingShape>,
    #[serde(default)]
    pub(crate) record_guard: Option<Vec<BindingFieldCheck>>,
    #[serde(default)]
    pub(crate) string_templates: Option<Vec<Vec<String>>>,
    #[serde(default)]
    pub(crate) predicate_subject: Option<usize>,
    #[serde(default)]
    pub(crate) undefined_only: bool,
}

impl Member {
    fn can_omit_after(&self, provided: usize) -> bool {
        let omitted = &self.parameters[provided..];
        let optional = |parameter: &Parameter| parameter.optional && !parameter.rest;
        omitted.iter().all(optional)
            || matches!(omitted, [first, tail @ ..]
                if !first.optional && !first.rest
                    && ((self.conditionally_omittable_payload && tail.is_empty())
                        || (self.conditionally_omittable_record == Some(provided)
                            && tail.iter().all(optional))))
    }
}

pub(crate) fn template_index_name(prefix: &str, suffix: &str) -> String {
    let escape = |text: &str| {
        text.replace('\\', "\\\\")
            .replace('`', "\\`")
            .replace("${", "\\${")
    };
    format!("[`{}${{string}}{}`]", escape(prefix), escape(suffix))
}

pub(crate) fn valid_module_specifier(specifier: &str) -> bool {
    !specifier.is_empty()
        && !specifier
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MethodApplicationArgument {
    #[default]
    Value,
    Type,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
pub(crate) struct MethodApplication {
    pub(crate) operation: String,
    pub(crate) receiver: String,
    pub(crate) input: String,
    pub(crate) output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum BindingShape {
    Literal(BindingLiteral),
    Null,
    Undefined,
    Argument(usize),
    Object(Vec<(String, BindingShape)>),
    Tuple(Vec<BindingShape>),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum BindingLiteral {
    String(String),
    Number(serde_json::Number),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct BindingFieldCheck {
    pub(crate) key: String,
    pub(crate) optional: bool,
    pub(crate) check: BindingTypeCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum BindingTypeCheck {
    Literal(BindingLiteral),
    Null,
    Undefined,
    String,
    Number,
    Boolean,
    BigInt,
    Unknown,
    Never,
    Union(Vec<BindingTypeCheck>),
    Object(Vec<BindingFieldCheck>),
}

impl BindingTypeCheck {
    fn valid(&self) -> bool {
        match self {
            Self::Union(arms) => !arms.is_empty() && arms.iter().all(Self::valid),
            Self::Object(fields) => valid_record_checks(fields),
            _ => true,
        }
    }

    fn literal_domain(&self) -> bool {
        match self {
            Self::Literal(_) => true,
            Self::Union(arms) => !arms.is_empty() && arms.iter().all(Self::literal_domain),
            _ => false,
        }
    }
}

fn valid_record_checks(fields: &[BindingFieldCheck]) -> bool {
    let mut keys = BTreeSet::new();
    fields
        .iter()
        .all(|field| keys.insert(&field.key) && field.check.valid())
}

impl BindingShape {
    fn valid_arguments(
        &self,
        parameters: &[Parameter],
        used: &mut BTreeSet<usize>,
        object_field: bool,
    ) -> bool {
        match self {
            Self::Literal(_) | Self::Null | Self::Undefined => true,
            Self::Argument(index) => parameters.get(*index).is_some_and(|parameter| {
                (object_field || !parameter.optional) && used.insert(*index)
            }),
            Self::Object(fields) => {
                let mut keys = BTreeSet::new();
                fields.iter().all(|(key, value)| {
                    keys.insert(key) && value.valid_arguments(parameters, used, true)
                })
            }
            Self::Tuple(values) => values
                .iter()
                .all(|value| value.valid_arguments(parameters, used, false)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct Parameter {
    #[serde(default)]
    pub(crate) undefined_only: bool,
    pub(crate) optional: bool,
    #[serde(default)]
    pub(crate) rest: bool,
    #[serde(default)]
    pub(crate) skip_inference: bool,
    #[serde(rename = "type")]
    pub(crate) ty: String,
}

#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) modules: BTreeMap<String, Vec<Member>>,
    object_types: BTreeSet<String>,
    string_literal_domains: BTreeMap<String, Vec<String>>,
    sources: BTreeMap<String, PathBuf>,
    typescript_types: BTreeMap<String, TypeScriptType>,
    typescript_heritage: BTreeMap<String, TypeScriptHeritage>,
    typescript_record_keys: BTreeMap<String, Vec<String>>,
    typescript_record_shapes: BTreeMap<String, TypeScriptRecordShape>,
    typescript_dictionary_shapes: BTreeMap<String, TypeScriptValueShape>,
    property_key_records: BTreeSet<String>,
    typescript_constructor_signatures: BTreeMap<String, TypeScriptConstructorSignature>,
    typescript_type_programs: BTreeMap<String, serde_json::Value>,
    method_applications: BTreeMap<String, Vec<MethodApplication>>,
    typescript_method_programs: BTreeMap<String, serde_json::Value>,
    indexed_receiver_lookups: BTreeMap<String, Vec<IndexedReceiverLookup>>,
    fixed_key_methods: OnceLock<FixedKeyMethods>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixedKeyOperation {
    pub(crate) module: String,
    pub(crate) name: String,
    pub(crate) arity: usize,
    literals: Vec<String>,
}

impl FixedKeyOperation {
    pub(crate) fn consumed(&self) -> usize {
        self.literals.len()
    }

    pub(crate) fn matches_literals<'a>(
        &self,
        values: impl Iterator<Item = Option<&'a str>>,
    ) -> bool {
        matches_fixed_literals(self.literals.iter().map(String::as_str), values)
    }

    pub(crate) fn agrees_with_source_literals<'a>(
        &self,
        values: impl Iterator<Item = Option<&'a str>>,
    ) -> bool {
        self.literals.iter().zip(values).all(|(expected, value)| {
            value.is_none_or(|value| {
                serde_json::from_str::<String>(value).is_ok_and(|actual| actual == *expected)
            })
        })
    }
}

fn matches_fixed_literals<'a, 'b>(
    mut expected: impl Iterator<Item = &'a str>,
    mut values: impl Iterator<Item = Option<&'b str>>,
) -> bool {
    expected.all(|expected| {
        values
            .next()
            .flatten()
            .and_then(|value| serde_json::from_str::<String>(value).ok())
            .as_deref()
            == Some(expected)
    })
}

type ClosedKeyMethods = BTreeMap<String, BTreeMap<(String, usize), Vec<FixedKeyOperation>>>;

#[derive(Debug, Default)]
struct FixedKeyMethods {
    projected: ClosedKeyMethods,
    closed: ClosedKeyMethods,
    dependent: ClosedKeyMethods,
}

/// An identity receiver operation proves that the generated host type already
/// has the JavaScript string representation, including finite literal aliases.
pub(crate) fn has_string_identity(module: &str) -> bool {
    registry()
        .ok()
        .and_then(|registry| registry.modules.get(module))
        .is_some_and(|members| {
            members.iter().any(|member| {
                member.kind == "identity"
                    && member.receiver_type.is_none()
                    && member.specializes.is_none()
                    && member.return_type == "std.js.String.JsString"
            })
        })
}

pub(crate) fn contains_string_literal(module: &str, literal: &str) -> bool {
    has_string_identity(module)
        && registry()
            .ok()
            .and_then(|registry| registry.modules.get(module))
            .is_some_and(|members| {
                members.iter().any(|member| {
                    member.kind == "shape_construct"
                        && matches!(
                            &member.shape,
                            Some(BindingShape::Literal(BindingLiteral::String(value)))
                                if value == literal
                        )
                })
            })
}

/// The complete domain of a generated, closed JavaScript string type.
pub(crate) fn string_literal_domain(module: &str) -> Option<&'static [String]> {
    let domains = &registry().ok()?.string_literal_domains;
    domains
        .get(canonical_binding_module(module, domains))
        .map(Vec::as_slice)
}

pub(crate) fn is_declared_object_type(module: &str) -> bool {
    registry().is_ok_and(|registry| registry.object_types.contains(module))
}

pub(crate) fn is_declared_non_nullish_type(path: &str) -> bool {
    let module = primary_type_module(path);
    module == "std.js.Object"
        || is_declared_object_type(module)
        || is_callable(module)
        || is_constructor(module)
}

/// Loads the bundled DOM contracts and optional generated package manifests.
pub(crate) fn registry() -> Result<&'static Registry, String> {
    static REGISTRY: OnceLock<Result<Registry, String>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            let mut registry = Registry::default();
            registry.merge(BUNDLED_MANIFEST, None)?;
            if let Some(paths) = std::env::var_os("TERLAN_JS_BINDING_MANIFESTS") {
                for path in std::env::split_paths(&paths) {
                    let source = std::fs::read_to_string(&path).map_err(|error| {
                        format!(
                            "cannot read JavaScript binding manifest `{}`: {error}",
                            path.display()
                        )
                    })?;
                    registry.merge(&source, Some(&path))?;
                }
            }
            Ok(registry)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn equivalent_unary_receivers(left: &str, right: &str, name: &str) -> bool {
    let Ok(registry) = registry() else {
        return false;
    };
    let unary = |module: &str| {
        registry
            .binding_member(module, name, 1)
            .filter(|member| matches!(member.kind.as_str(), "property" | "identity"))
    };
    let (Some(left), Some(right)) = (unary(left), unary(right)) else {
        return false;
    };
    left.kind == right.kind && Registry::equivalent_method_adapters(left, right)
}

/// Finds an ambient DOM type in the bundled browser declarations.
pub(crate) fn browser_type(name: &str) -> Option<String> {
    let module = format!("std.js.Dom.{name}");
    bundled_type(&module).then_some(module)
}

/// Identifies generated host types and aliases in the bundled library.
pub(crate) fn bundled_type(name: &str) -> bool {
    static TYPES: OnceLock<BTreeSet<String>> = OnceLock::new();
    TYPES
        .get_or_init(|| {
            let manifest: Manifest = serde_json::from_str(BUNDLED_MANIFEST)
                .expect("bundled JavaScript binding manifest");
            manifest
                .outputs
                .into_iter()
                .map(|module| module.module)
                .collect()
        })
        .contains(name)
}

/// Returns package-generated Terlan source before consulting bundled modules.
pub(crate) fn source_path(module: &str) -> Option<PathBuf> {
    registry().ok()?.sources.get(module).cloned()
}

pub(crate) fn typescript_type(module: &str) -> Option<TypeScriptType> {
    registry().ok()?.typescript_types.get(module).cloned()
}

pub(crate) fn typescript_heritage(module: &str) -> Option<&'static TypeScriptHeritage> {
    registry().ok()?.typescript_heritage.get(module)
}

pub(crate) fn typescript_record_keys(module: &str) -> Option<&'static [String]> {
    registry()
        .ok()?
        .typescript_record_keys
        .get(module)
        .map(Vec::as_slice)
}

pub(crate) fn typescript_record_key_domain(module: &str) -> Option<RecordKeys> {
    let keys = if let Some(keys) = typescript_record_keys(module) {
        keys.iter().cloned().collect()
    } else {
        typescript_record_shape(module)?
            .iter()
            .map(|field| field.key.clone())
            .collect()
    };
    Some(RecordKeys::Finite(keys))
}

pub(crate) fn typescript_record_shape(module: &str) -> Option<&'static TypeScriptRecordShape> {
    registry().ok()?.typescript_record_shapes.get(module)
}

pub(crate) fn typescript_dictionary_shape(module: &str) -> Option<&'static TypeScriptValueShape> {
    registry().ok()?.typescript_dictionary_shapes.get(module)
}

pub(crate) fn is_property_key_record(module: &str) -> bool {
    registry().is_ok_and(|registry| registry.property_key_records.contains(module))
}

pub(crate) fn is_constructor(module: &str) -> bool {
    constructor_signature(module).is_some() || has_signature(module, "construct")
}

pub(crate) fn is_callable(module: &str) -> bool {
    has_signature(module, "call")
}

fn has_signature(module: &str, kind: &str) -> bool {
    let Some(registry) = registry().ok() else {
        return false;
    };
    let module = canonical_binding_module(module, &registry.modules);
    registry
        .modules
        .get(module)
        .is_some_and(|members| members.iter().any(|member| member.kind == kind))
}

pub(crate) fn constructor_signature(
    module: &str,
) -> Option<&'static TypeScriptConstructorSignature> {
    let signatures = &registry().ok()?.typescript_constructor_signatures;
    signatures.get(canonical_binding_module(module, signatures))
}

pub(crate) fn typescript_type_program(module: &str) -> Option<&'static serde_json::Value> {
    registry().ok()?.typescript_type_programs.get(module)
}

fn canonical_binding_module<'a, V>(module: &'a str, values: &BTreeMap<String, V>) -> &'a str {
    if values.contains_key(module) {
        return module;
    }
    if let Some((owner, leaf)) = module.rsplit_once('.') {
        if owner.rsplit_once('.').is_some_and(|(_, name)| name == leaf) {
            return owner;
        }
    }
    module
}

pub(crate) fn fixed_constructor_signature(module: &str) -> Option<&'static Member> {
    let modules = &registry().ok()?.modules;
    let mut constructors = modules
        .get(canonical_binding_module(module, modules))?
        .iter()
        .filter(|member| member.kind == "construct");
    let signature = constructors.next()?;
    (constructors.next().is_none()
        && signature.type_parameters.is_empty()
        && signature
            .parameters
            .iter()
            .all(|parameter| !parameter.optional && !parameter.rest))
    .then_some(signature)
}

pub(crate) fn method_applications(operation: &str) -> &[MethodApplication] {
    registry()
        .ok()
        .and_then(|registry| registry.method_applications.get(operation))
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn typescript_method_program(operation: &str) -> Option<&'static serde_json::Value> {
    registry().ok()?.typescript_method_programs.get(operation)
}

pub(crate) fn typescript_method_has_const_input(operation: &str) -> bool {
    typescript_method_program(operation)
        .and_then(|program| program.get("const_input"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or_default()
}

pub(crate) fn typescript_argument_widened_fields(
    operation: &str,
) -> Option<&'static [serde_json::Value]> {
    let program = typescript_type_program(operation)?;
    program.get("const_argument")?.as_bool()?.then(|| {
        program
            .get("widened_argument_fields")
            .and_then(serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    })
}

pub(crate) fn tuple_pack_preserves_final_type(
    module: &str,
    operation: &str,
    arity: usize,
    result: &str,
) -> bool {
    registry()
        .ok()
        .and_then(|registry| registry.binding_member(module, operation, arity))
        .is_some_and(|member| member.preserves_tuple_tail(result))
}

impl Member {
    fn preserves_tuple_tail(&self, result: &str) -> bool {
        let [parameter] = self.type_parameters.as_slice() else {
            return false;
        };
        self.kind == "tuple_pack"
            && self.return_type == format!("{result}[{parameter}]")
            && self
                .parameters
                .last()
                .is_some_and(|argument| !argument.rest && argument.ty == *parameter)
    }
}

fn literal_method_result_program(result: &str) -> Option<String> {
    let arguments = result.strip_prefix("std.js.TypeScript.Evaluate[Atom[")?;
    serde_json::Deserializer::from_str(arguments)
        .into_iter::<String>()
        .next()?
        .ok()
}

pub(crate) fn is_unit_type(ty: &str) -> bool {
    matches!(ty, "Unit" | "std.core.Unit" | "std.core.Unit.Unit")
}

pub(crate) fn is_cleanup_callback(ty: &str) -> bool {
    use crate::terlan_typeck::{core_type_from_text, CoreType};
    let Some(CoreType::Arrow {
        params,
        return_type,
    }) = core_type_from_text(ty)
    else {
        return false;
    };
    params.is_empty() && matches!(return_type.as_ref(), CoreType::Named(name) if is_unit_type(name))
}

pub(crate) fn option_payload(ty: &str) -> Option<&str> {
    ty.strip_prefix("Option[")
        .or_else(|| ty.strip_prefix("std.core.Option["))
        .or_else(|| ty.strip_prefix("std.core.Option.Option["))
        .and_then(|inner| inner.strip_suffix(']'))
}

fn fixed_key_source_name(member: &Member) -> Option<String> {
    (member.kind == "method" && !member.optional_method && member.fixed_key.is_some())
        .then(|| crate::terlan_hir::source_name_to_terlan_identifier(&member.js_name))
}

#[cfg(test)]
#[path = "js_binding_registry_inline_test.rs"]
mod tests;
