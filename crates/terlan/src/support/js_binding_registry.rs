//! Loads generated TypeScript host contracts for the selected JavaScript build.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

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
    string_literal_domain: Option<Vec<String>>,
    #[serde(default)]
    object_type: bool,
    #[serde(default)]
    summary: Option<PathBuf>,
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
    summaries: BTreeMap<String, PathBuf>,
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

/// Returns a package-generated summary before consulting bundled interfaces.
pub(crate) fn summary_path(module: &str) -> Option<PathBuf> {
    registry().ok()?.summaries.get(module).cloned()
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

impl Registry {
    pub(crate) fn rest_tuple_pack(&self, module: &str, result: &str) -> Option<&Member> {
        self.modules.get(module)?.iter().find(|member| {
            member.arity == 2
                && member.preserves_tuple_tail(result)
                && matches!(member.parameters.as_slice(), [prefix, tail]
                    if prefix.rest && !prefix.optional && !tail.optional)
        })
    }

    pub(crate) fn equivalent_keyed_runtime<'a>(
        &'a self,
        owner: &str,
        provider: &str,
        method: &str,
        arity: usize,
    ) -> Option<&'a str> {
        let left = self.keyed_runtime_member(owner, method, arity)?;
        let right = self.keyed_runtime_member(provider, method, arity)?;
        (left.type_parameters == right.type_parameters
            && Self::equivalent_method_adapters(left, right))
        .then_some(right.name.as_str())
    }

    fn keyed_runtime_member(&self, owner: &str, method: &str, arity: usize) -> Option<&Member> {
        let mut adapters = self.modules.get(owner)?.iter().filter(|member| {
            (member.name == method || member.receiver_alias_of.as_deref() == Some(method))
                && member.kind == "method"
                && member.arity == arity
                && member.fixed_key.is_none()
                && !member.optional_method
        });
        let adapter = adapters.next()?;
        adapters.next().is_none().then_some(adapter)
    }

    pub(crate) fn dependent_method_program(
        &self,
        module: &str,
        method: &str,
        arity: usize,
    ) -> Option<(String, usize)> {
        let base = self.keyed_runtime_member(module, method, arity)?;
        let operation = format!("{module}.{}", base.js_name);
        let key_arity = self
            .typescript_method_programs
            .get(&operation)?
            .get("key_arity")?
            .as_u64()
            .and_then(|arity| usize::try_from(arity).ok())?;
        let prefix = base.parameters.get(..key_arity)?;
        (key_arity >= 2
            && prefix.iter().all(|parameter| {
                !parameter.optional && !parameter.rest && parameter.ty == "std.js.String.JsString"
            }))
        .then_some((operation, key_arity))
    }

    /// Finds a checked projection of a method whose first argument is a string key.
    pub(crate) fn fixed_key_method(
        &self,
        module: &str,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> Option<&str> {
        self.fixed_key_projection(module, method, literal, arity, "method")
    }

    pub(crate) fn fixed_key_module_function(
        &self,
        module: &str,
        function: &str,
        literal: &str,
        arity: usize,
    ) -> Option<&str> {
        self.fixed_key_projection(module, function, literal, arity, "module_function")
    }

    pub(crate) fn closed_key_module_function(
        &self,
        module: &str,
        function: &str,
        literals: &[&str],
        arity: usize,
    ) -> Option<(&str, usize)> {
        let members = self.modules.get(module)?;
        if members.iter().any(|member| {
            member.kind == "module_function"
                && member.name == function
                && member.arity == arity
                && member.fixed_key.is_none()
        }) {
            return None;
        }
        let mut candidates = members.iter().filter_map(|member| {
            let key = member.fixed_key.as_deref()?;
            let consumed = member.fixed_key_prefix.len() + 1;
            (member.kind == "module_function"
                && member.arity + consumed == arity
                && crate::terlan_hir::source_name_to_terlan_identifier(&member.js_name) == function
                && matches_fixed_literals(
                    member
                        .fixed_key_prefix
                        .iter()
                        .map(String::as_str)
                        .chain(std::iter::once(key)),
                    literals.iter().copied().map(Some),
                ))
            .then_some((member.name.as_str(), consumed))
        });
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }

    fn fixed_key_projection(
        &self,
        module: &str,
        source_name: &str,
        literal: &str,
        arity: usize,
        kind: &str,
    ) -> Option<&str> {
        let key = serde_json::from_str::<String>(literal).ok()?;
        let base = self.string_key_call(module, source_name, arity, kind)?;
        self.fixed_key_projection_member(module, base, &key)
            .map(|projection| projection.name.as_str())
    }

    fn fixed_key_projection_member(
        &self,
        module: &str,
        base: &Member,
        key: &str,
    ) -> Option<&Member> {
        let members = self.modules.get(module)?;
        let mut matches = members.iter().filter(|member| {
            member.kind == base.kind
                && member.arity + 1 == base.arity
                && member.js_name == base.js_name
                && member.js_module == base.js_module
                && member.fixed_key.as_deref() == Some(key)
                && member.fixed_key_prefix.is_empty()
                && !member.optional_method
                && member.parameters == base.parameters[1..]
        });
        let projection = matches.next()?;
        matches.next().is_none().then_some(projection)
    }

    /// A singleton key selects the declared result without changing the host call.
    pub(crate) fn literal_result_method(
        &self,
        module: &str,
        method: &str,
        key: &str,
    ) -> Option<&str> {
        let base = self.string_key_call(module, method, 2, "method")?;
        let projection = self.fixed_key_projection_member(module, base, key)?;
        let program = literal_method_result_program(&projection.return_type)?;
        let broad = &base.return_type;
        (self.typescript_type_programs.contains_key(&program)
            && option_payload(broad).is_none()
            && !is_unit_type(broad)
            && !is_cleanup_callback(broad))
        .then_some(projection.name.as_str())
    }

    /// Reports whether an indexed result can use the same JS value as the
    /// corresponding fixed-key projection, without a return adapter.
    pub(crate) fn raw_fixed_key_result(&self, module: &str, method: &str, key: &str) -> bool {
        self.string_key_call(module, method, 2, "method")
            .and_then(|base| self.fixed_key_projection_member(module, base, key))
            .is_some_and(|member| {
                let result = &member.return_type;
                member.predicate_subject.is_none()
                    && option_payload(result).is_none()
                    && !is_unit_type(result)
                    && !is_cleanup_callback(result)
            })
    }

    fn string_key_call(
        &self,
        module: &str,
        name: &str,
        arity: usize,
        kind: &str,
    ) -> Option<&Member> {
        let members = self.modules.get(module)?;
        let mut base = members.iter().filter(|member| {
            member.name == name
                && member.kind == kind
                && member.arity == arity
                && member.fixed_key.is_none()
                && !member.optional_method
                && matches!(member.parameters.as_slice(), [parameter, ..]
                    if !parameter.optional && !parameter.rest
                        && parameter.ty == "std.js.String.JsString")
        });
        let first = base.next()?;
        base.next().is_none().then_some(first)
    }

    /// Finds the indexed overload that precedes a generic string fallback.
    pub(crate) fn indexed_receiver_fallback(
        &self,
        module: &str,
        method: &str,
        receiver: &str,
    ) -> Option<&IndexedReceiverLookup> {
        let base = self.string_key_call(module, method, 2, "method")?;
        if !matches!(base.type_parameters.as_slice(), [result] if result == &base.return_type) {
            return None;
        }
        let mut rules = self
            .indexed_receiver_rules(receiver)
            .iter()
            .filter(|rule| !rule.constrained_only && rule.js_name == base.js_name);
        let rule = rules.next()?;
        rules.next().is_none().then_some(rule)
    }

    pub(crate) fn constrained_receiver_lookup(
        &self,
        receiver: &str,
        method: &str,
        key: Option<&str>,
    ) -> Option<&IndexedReceiverLookup> {
        let rule = self.constrained_receiver_rule(receiver, method)?;
        let unshadowed = match key {
            Some(key) => !rule.static_keys.contains(key),
            None => rule.static_keys.is_empty(),
        };
        unshadowed.then_some(rule)
    }

    pub(crate) fn constrained_receiver_operation(
        &self,
        receiver: &str,
        operation: &str,
    ) -> Option<&IndexedReceiverLookup> {
        self.constrained_receiver_rule(receiver, operation.strip_prefix(INDEXED_METHOD_PREFIX)?)
    }

    pub(crate) fn projected_receiver_methods(
        &self,
        receiver: &str,
    ) -> impl Iterator<Item = (String, usize)> + '_ {
        let constrained = self
            .constrained_receiver_methods(receiver)
            .map(|name| (name, 1));
        let projected = self
            .modules
            .get(receiver)
            .into_iter()
            .flatten()
            .filter_map(|member| {
                let source = member
                    .receiver_alias_of
                    .clone()
                    .or_else(|| fixed_key_source_name(member))?;
                Some((source, member.arity))
            });
        constrained.chain(projected)
    }

    pub(crate) fn constrained_receiver_methods(
        &self,
        receiver: &str,
    ) -> impl Iterator<Item = String> + '_ {
        self.indexed_receiver_rules(receiver)
            .iter()
            .filter(|rule| rule.constrained_only)
            .map(|rule| crate::terlan_hir::source_name_to_terlan_identifier(&rule.js_name))
    }

    pub(crate) fn constrained_receiver_rule(
        &self,
        receiver: &str,
        method: &str,
    ) -> Option<&IndexedReceiverLookup> {
        let mut rules = self.indexed_receiver_rules(receiver).iter().filter(|rule| {
            rule.constrained_only
                && crate::terlan_hir::source_name_to_terlan_identifier(&rule.js_name) == method
        });
        let rule = rules.next()?;
        rules.next().is_none().then_some(rule)
    }

    fn indexed_receiver_rules(&self, receiver: &str) -> &[IndexedReceiverLookup] {
        self.indexed_receiver_lookups
            .get(primary_type_module(receiver))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn has_indexed_receiver(&self, receiver: &str) -> bool {
        !self.indexed_receiver_rules(receiver).is_empty()
    }

    /// Finds projected operations without an ordinary method under the source name.
    pub(crate) fn closed_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().closed, method, literal, arity)
    }

    pub(crate) fn projected_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().projected, method, literal, arity)
    }

    pub(crate) fn dependent_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().dependent, method, literal, arity)
    }

    pub(crate) fn has_dependent_key_methods(&self, method: &str) -> bool {
        self.fixed_key_methods().dependent.contains_key(method)
    }

    fn key_methods<'a>(
        &self,
        methods: &'a ClosedKeyMethods,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &'a [FixedKeyOperation] {
        let Some(method) = methods.get(method) else {
            return &[];
        };
        let Ok(key) = serde_json::from_str::<String>(literal) else {
            return &[];
        };
        method.get(&(key, arity)).map_or(&[], Vec::as_slice)
    }

    fn fixed_key_methods(&self) -> &FixedKeyMethods {
        self.fixed_key_methods.get_or_init(|| {
            let mut methods = FixedKeyMethods::default();
            for (module, members) in &self.modules {
                for projection in members {
                    let Some(key) = &projection.fixed_key else {
                        continue;
                    };
                    let Some(method) = fixed_key_source_name(projection) else {
                        continue;
                    };
                    let mut literals = projection.fixed_key_prefix.clone();
                    literals.push(key.clone());
                    let source_arity = projection.arity + literals.len() - 1;
                    let entry = (literals[0].clone(), source_arity);
                    let operation = FixedKeyOperation {
                        module: module.clone(),
                        name: projection.name.clone(),
                        arity: projection.arity,
                        literals,
                    };
                    if operation.consumed() > 1 {
                        methods
                            .dependent
                            .entry(method.clone())
                            .or_default()
                            .entry(entry.clone())
                            .or_default()
                            .push(operation.clone());
                    }
                    if !members.iter().any(|member| {
                        member.kind == "method"
                            && member.arity == source_arity + 1
                            && member.name == method
                            && member.fixed_key.is_none()
                    }) {
                        methods
                            .closed
                            .entry(method.clone())
                            .or_default()
                            .entry(entry.clone())
                            .or_default()
                            .push(operation.clone());
                    }
                    methods
                        .projected
                        .entry(method)
                        .or_default()
                        .entry(entry)
                        .or_default()
                        .push(operation);
                }
            }
            methods
        })
    }

    pub(crate) fn equivalent_fixed_key_adapters(
        &self,
        left: &FixedKeyOperation,
        right: &FixedKeyOperation,
    ) -> bool {
        let (Some(left), Some(right)) = (
            self.binding_member(&left.module, &left.name, left.arity),
            self.binding_member(&right.module, &right.name, right.arity),
        ) else {
            return false;
        };
        Self::equivalent_method_adapters(left, right)
    }

    fn binding_member(&self, module: &str, name: &str, arity: usize) -> Option<&Member> {
        self.modules
            .get(module)?
            .iter()
            .find(|member| member.name == name && member.arity == arity)
    }

    pub(crate) fn call_binding(&self, module: &str, name: &str, arity: usize) -> Option<&Member> {
        self.modules.get(module)?.iter().find(|member| {
            member.arity == arity
                && (member.name == name || member.receiver_alias_of.as_deref() == Some(name))
        })
    }

    pub(crate) fn receiver_method_alias(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<&str> {
        self.binding_member(module, name, arity)?
            .receiver_alias_of
            .as_deref()
    }

    /// A closed method query can use receiver syntax when a generated
    /// nominal argument records which TypeScript specialization was selected.
    pub(crate) fn method_query_receiver(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<&str> {
        if name != "invoke" {
            return None;
        }
        let member = self.binding_member(module, name, arity)?;
        if member.kind != "method"
            || member.receiver_type.is_none()
            || member.fixed_key.is_some()
            || member.optional_method
            || !member.type_parameters.is_empty()
        {
            return None;
        }
        let owns_argument = member.parameters.iter().any(|parameter| {
            !parameter.optional
                && !parameter.rest
                && parameter
                    .ty
                    .strip_prefix(module)
                    .is_some_and(|suffix| suffix.starts_with('.'))
                && self.modules.get(&parameter.ty).is_some_and(|operations| {
                    operations
                        .iter()
                        .any(|operation| operation.kind == "record")
                })
        });
        (owns_argument && !member.js_name.is_empty()).then_some(member.js_name.as_str())
    }

    pub(crate) fn receiver_method_overload(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<(&str, usize)> {
        let members = self.modules.get(module)?;
        let (position, member) = members
            .iter()
            .enumerate()
            .find(|(_, member)| member.name == name && member.arity == arity)?;
        let original = member.receiver_overload_of.as_deref().or_else(|| {
            let source = member.receiver_alias_of.as_deref()?;
            members
                .iter()
                .find(|member| member.name == source)?
                .receiver_overload_of
                .as_deref()
        })?;
        Some((original, position))
    }

    pub(crate) fn equivalent_receiver_aliases(
        &self,
        left: (&str, &str),
        right: (&str, &str),
        arity: usize,
    ) -> bool {
        let (Some(left), Some(right)) = (
            self.binding_member(left.0, left.1, arity),
            self.binding_member(right.0, right.1, arity),
        ) else {
            return false;
        };
        let same_receiver_adapter = matches!(
            left.kind.as_str(),
            "method"
                | "call"
                | "guarded_call"
                | "union_call"
                | "construct"
                | "primitive_narrow"
                | "array_narrow"
                | "nonconstructible_call"
                | "class_construct"
        );
        left.kind == right.kind
            && left.receiver_alias_of == right.receiver_alias_of
            && (same_receiver_adapter || left.receiver_alias_of.is_some())
            && Self::equivalent_method_adapters(left, right)
    }

    fn equivalent_method_adapters(left: &Member, right: &Member) -> bool {
        left.js_name == right.js_name
            && left.fixed_key == right.fixed_key
            && left.fixed_key_prefix == right.fixed_key_prefix
            && left.parameters == right.parameters
            && left.return_type == right.return_type
            && left.optional_method == right.optional_method
            && left.predicate_subject == right.predicate_subject
            && left.undefined_only == right.undefined_only
    }

    fn merge(&mut self, source: &str, manifest_path: Option<&Path>) -> Result<(), String> {
        let manifest: Manifest = serde_json::from_str(source)
            .map_err(|error| format!("invalid JavaScript binding manifest: {error}"))?;
        let mut seen = std::collections::BTreeSet::new();
        let mut open_operations = BTreeSet::new();
        let mut keyed_operations = BTreeMap::<String, BTreeSet<usize>>::new();
        for module in manifest.outputs {
            if !seen.insert(module.module.clone()) {
                return Err(format!(
                    "duplicate JavaScript binding module `{}`",
                    module.module
                ));
            }
            for member in &module.members {
                if member.kind == "method"
                    && member.fixed_key.is_some()
                    && !member.fixed_key_prefix.is_empty()
                {
                    keyed_operations
                        .entry(format!("{}.{}", module.module, member.js_name))
                        .or_default()
                        .insert(member.fixed_key_prefix.len() + 1);
                }
                if member.js_module.is_some()
                    != matches!(member.kind.as_str(), "module_function" | "module_value")
                    || member.js_module.as_deref().is_some_and(|specifier| {
                        member.js_name.is_empty()
                            || member.receiver_type.is_some()
                            || member.optional_method
                            || !valid_module_specifier(specifier)
                    })
                {
                    return Err(format!(
                        "invalid JavaScript module export for {}.{}",
                        module.module, member.name
                    ));
                }
                if let Some(original) = &member.receiver_overload_of {
                    let ordinary_method = |candidate: &Member| {
                        matches!(candidate.kind.as_str(), "method" | "call")
                            && candidate.fixed_key.is_none()
                            && candidate.type_application.is_none()
                            && candidate.specializes.is_none()
                            && candidate.receiver_alias_of.is_none()
                    };
                    if !ordinary_method(member)
                        || !module.members.iter().any(|base| {
                            base.name == *original
                                && base.receiver_overload_of.is_none()
                                && ordinary_method(base)
                                && base.kind == member.kind
                                && base.js_name == member.js_name
                                && base.receiver_type == member.receiver_type
                                && base.arity == member.arity
                        })
                    {
                        return Err(format!(
                            "invalid receiver overload for {}.{}",
                            module.module, member.name
                        ));
                    }
                }
                if let Some(original) = &member.receiver_alias_of {
                    let valid = matches!(
                        member.kind.as_str(),
                        "method" | "call" | "guarded_call" | "union_call"
                    ) && member.fixed_key.is_none()
                        && module.members.iter().any(|source| {
                            source.name == *original
                                && source.kind == member.kind
                                && source.receiver_alias_of.is_none()
                                && source.fixed_key.is_none()
                                && source.js_name == member.js_name
                                && source.receiver_type == member.receiver_type
                                && source.type_parameters == member.type_parameters
                                && source.return_type == member.return_type
                                && source.optional_method == member.optional_method
                                && source.undefined_only == member.undefined_only
                                && source.predicate_subject == member.predicate_subject
                                && source.parameters.len() > member.parameters.len()
                                && source.parameters.starts_with(&member.parameters)
                                && source.can_omit_after(member.parameters.len())
                        });
                    if !valid
                        && !omitted_literal_overload(
                            member,
                            original,
                            &module.members,
                            &manifest.typescript_literal_method_programs,
                        )
                    {
                        return Err(format!(
                            "invalid omitted-argument binding for {}.{}",
                            module.module, member.name
                        ));
                    }
                }
                if member.record_guard.is_some() != (member.kind == "record_narrow") {
                    return Err(format!(
                        "invalid JavaScript record guard for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if member.string_templates.is_some() != (member.kind == "string_narrow") {
                    return Err(format!(
                        "invalid JavaScript string template for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if let Some(subject) = member.predicate_subject {
                    if member.kind != "method"
                        || member.fixed_key.is_some()
                        || !member.return_type.starts_with("std.core.Option[")
                        || !member
                            .parameters
                            .get(subject)
                            .is_some_and(|parameter| !parameter.optional && !parameter.rest)
                    {
                        return Err(format!(
                            "invalid JavaScript predicate for `{}.{}`",
                            module.module, member.name
                        ));
                    }
                }
                if member.shape.is_some() && member.kind != "shape_construct" {
                    return Err(format!(
                        "unexpected JavaScript shape for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if member.index_template.is_some()
                    && !matches!(member.kind.as_str(), "index" | "index_set")
                {
                    return Err(format!(
                        "unexpected JavaScript index template for `{}.{}`",
                        module.module, member.name
                    ));
                }
                let expected = match member.kind.as_str() {
                    "property" => 1,
                    "identity" if member.parameters.is_empty() && member.js_name.is_empty() => 1,
                    "record_entries"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [p] if !p.optional && !p.rest) =>
                    {
                        1
                    }
                    "receiver_function"
                    | "receiver_procedure"
                    | "receiver_variadic_function"
                    | "receiver_variadic_procedure"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [p] if !p.optional && !p.rest) =>
                    {
                        1
                    }
                    "receiver_call"
                        if member.js_name.is_empty()
                            && !member.parameters.is_empty()
                            && member.parameters.iter().all(|p| !p.optional && !p.rest) =>
                    {
                        member.parameters.len() + 1
                    }
                    "receiver_variadic_call"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [receiver, args]
                                if !receiver.optional && !receiver.rest && !args.optional && !args.rest) =>
                    {
                        3
                    }
                    "record_narrow"
                        if member.js_name.is_empty()
                            && member.parameters.is_empty()
                            && member.return_type.starts_with("std.core.Option[")
                            && member.record_guard.as_ref().is_some_and(|fields| {
                                fields
                                    .first()
                                    .is_some_and(|first| first.check.literal_domain())
                                    && valid_record_checks(fields)
                            }) =>
                    {
                        1
                    }
                    "record_key_narrow"
                        if !member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [key] if !key.optional && !key.rest)
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        2
                    }
                    "string_narrow"
                        if member.js_name.is_empty()
                            && matches!(member.parameters.as_slice(), [parameter]
                                if !parameter.optional && !parameter.rest
                                    && parameter.ty == "std.js.String.JsString")
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[")
                            && member.string_templates.as_ref().is_some_and(|templates| {
                                templates.iter().all(|parts| !parts.is_empty())
                                    && templates.iter().any(|parts| parts.len() > 1)
                            }) =>
                    {
                        1
                    }
                    "primitive_narrow"
                        if matches!(
                            member.js_name.as_str(),
                            "string" | "number" | "boolean" | "bigint"
                        ) && member.parameters.is_empty()
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        1
                    }
                    "array_narrow"
                        if member.js_name.is_empty()
                            && member.parameters.is_empty()
                            && member.undefined_only
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        1
                    }
                    "guarded_call" | "nonconstructible_call" | "class_construct"
                        if member.js_name.is_empty()
                            && member.return_type.starts_with("std.core.Option[") =>
                    {
                        member.parameters.len() + 1
                    }
                    "setter"
                        if member.parameters.len() == 1
                            && member.js_names.len() == 1
                            && member.js_names[0] == member.js_name =>
                    {
                        2
                    }
                    "record"
                        if member.js_names.len() == member.parameters.len()
                            && member
                                .js_names
                                .iter()
                                .collect::<std::collections::BTreeSet<_>>()
                                .len()
                                == member.js_names.len() =>
                    {
                        member.parameters.len()
                    }
                    "method" | "call" | "union_call" | "construct" => member.parameters.len() + 1,
                    "module_function" => member.parameters.len(),
                    "module_value"
                        if member.parameters.is_empty() && member.type_parameters.is_empty() =>
                    {
                        0
                    }
                    "index" | "index_set"
                        if (matches!(
                            member.js_name.as_str(),
                            "[string]" | "[number]" | "[symbol]"
                        ) && member.index_template.is_none()
                            || member.index_template.as_ref().is_some_and(
                                |[prefix, suffix]| {
                                    (!prefix.is_empty() || !suffix.is_empty())
                                        && member.js_name == template_index_name(prefix, suffix)
                                        && member.parameters.first().is_some_and(|parameter| {
                                            parameter.ty == "std.js.String.JsString"
                                        })
                                },
                            ))
                            && member.parameters.len()
                                == if member.kind == "index" { 1 } else { 2 }
                            && member
                                .parameters
                                .iter()
                                .all(|parameter| !parameter.optional && !parameter.rest) =>
                    {
                        member.parameters.len() + 1
                    }
                    "shape_construct" => {
                        let mut used = BTreeSet::new();
                        let inputs = member.parameters.len();
                        if member.shape.as_ref().is_none_or(|shape| {
                            !shape.valid_arguments(&member.parameters, &mut used, false)
                        }) || used.len() != inputs
                            || member.parameters.iter().any(|param| param.rest)
                        {
                            return Err(format!(
                                "invalid JavaScript shape for `{}.{}`",
                                module.module, member.name
                            ));
                        }
                        inputs
                    }
                    "tuple_pack"
                        if member
                            .parameters
                            .iter()
                            .filter(|parameter| parameter.rest)
                            .count()
                            <= 1
                            && member
                                .parameters
                                .iter()
                                .all(|parameter| !parameter.optional) =>
                    {
                        member.parameters.len()
                    }
                    "mixin" if member.js_names.len() == member.parameters.len() => {
                        member.parameters.len() + 1
                    }
                    other => return Err(format!("unknown JavaScript binding kind `{other}`")),
                };
                if member.arity != expected {
                    return Err(format!("invalid JavaScript binding arity for `{}.{}`: expected {expected}, found {}", module.module, member.name, member.arity));
                }
                if (member.fixed_key.is_some()
                    && !matches!(member.kind.as_str(), "method" | "call" | "module_function"))
                    || (member.fixed_key.is_none() && !member.fixed_key_prefix.is_empty())
                {
                    return Err(format!(
                        "a fixed argument requires a JavaScript call for `{}.{}`",
                        module.module, member.name
                    ));
                }
                if let Some(operation) = &member.specializes {
                    let (Some(receiver), [input]) =
                        (&member.receiver_type, member.parameters.as_slice())
                    else {
                        return Err(format!("invalid TypeScript application for `{operation}`"));
                    };
                    if member.kind != "method" || input.optional || input.rest {
                        return Err(format!("invalid TypeScript application for `{operation}`"));
                    }
                    self.method_applications
                        .entry(operation.clone())
                        .or_default()
                        .push(MethodApplication {
                            operation: operation.clone(),
                            receiver: receiver.clone(),
                            input: input.ty.clone(),
                            output: member.return_type.clone(),
                        });
                }
                if let Some(operation) = &member.type_application {
                    let valid_parameters = match member.application_argument {
                        MethodApplicationArgument::Value => matches!(
                            member.parameters.as_slice(), [parameter]
                                if !parameter.optional && !parameter.rest
                        ),
                        MethodApplicationArgument::Type => {
                            member.parameters.iter().all(|p| !p.rest)
                        }
                    };
                    if member.kind != "method" || !valid_parameters || member.fixed_key.is_some() {
                        return Err(format!("invalid open TypeScript method `{operation}`"));
                    }
                    open_operations.insert(operation.clone());
                }
            }
            if let (Some(path), Some(relative)) = (manifest_path, module.summary) {
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err(format!(
                        "JavaScript binding summary must be package-relative: `{}`",
                        relative.display()
                    ));
                }
                let summary = path
                    .ancestors()
                    .skip(1)
                    .map(|root| root.join(&relative))
                    .find(|candidate| candidate.is_file())
                    .ok_or_else(|| {
                        format!(
                            "missing JavaScript binding summary `{}` for `{}`",
                            relative.display(),
                            module.module
                        )
                    })?;
                self.summaries.insert(module.module.clone(), summary);
            }
            if let (Some(path), Some(mut declaration)) = (manifest_path, module.typescript_type) {
                if declaration.source.is_absolute()
                    || declaration
                        .source
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err("TypeScript source must be package-relative".into());
                }
                declaration.source = path
                    .ancestors()
                    .skip(1)
                    .map(|root| root.join(&declaration.source))
                    .find(|candidate| candidate.is_file())
                    .ok_or_else(|| format!("missing TypeScript source for `{}`", module.module))?
                    .canonicalize()
                    .map_err(|error| error.to_string())?;
                self.typescript_types
                    .insert(module.module.clone(), declaration);
            }
            if module.object_type {
                self.object_types.insert(module.module.clone());
            } else {
                self.object_types.remove(&module.module);
            }
            if let Some(literals) = module.string_literal_domain {
                self.string_literal_domains
                    .insert(module.module.clone(), literals);
            } else {
                self.string_literal_domains.remove(&module.module);
            }
            if let Some(heritage) = module.typescript_heritage {
                self.typescript_heritage
                    .insert(module.module.clone(), heritage);
            } else {
                self.typescript_heritage.remove(&module.module);
            }
            if let Some(keys) = module.typescript_record_keys {
                self.typescript_record_keys
                    .insert(module.module.clone(), keys);
            } else {
                self.typescript_record_keys.remove(&module.module);
            }
            if let Some(shape) = module.typescript_record_shape {
                self.typescript_record_shapes
                    .insert(module.module.clone(), shape);
            } else {
                self.typescript_record_shapes.remove(&module.module);
            }
            if let Some(shape) = module.typescript_dictionary_shape {
                self.typescript_dictionary_shapes
                    .insert(module.module.clone(), shape);
            } else {
                self.typescript_dictionary_shapes.remove(&module.module);
            }
            if module.typescript_property_key_record {
                self.property_key_records.insert(module.module.clone());
            } else {
                self.property_key_records.remove(&module.module);
            }
            if let Some(signature) = module.typescript_constructor_signature {
                self.typescript_constructor_signatures
                    .insert(module.module.clone(), signature);
            } else {
                self.typescript_constructor_signatures
                    .remove(&module.module);
            }
            self.typescript_type_programs.remove(&module.module);
            if let Some(program) = module.typescript_type_program {
                self.typescript_type_programs
                    .insert(module.module.clone(), program);
            }
            self.indexed_receiver_lookups.remove(&module.module);
            self.modules.insert(module.module, module.members);
        }
        for application in manifest.method_applications {
            if !open_operations.contains(&application.operation)
                || !seen.contains(&application.input)
            {
                return Err(format!(
                    "invalid TypeScript application for `{}`",
                    application.operation
                ));
            }
            self.method_applications
                .entry(application.operation.clone())
                .or_default()
                .push(application);
        }
        for operation in &open_operations {
            self.typescript_method_programs.remove(operation);
        }
        self.typescript_method_programs.retain(|_, program| {
            program.get("key_arity").is_none()
                || !program
                    .get("receiver")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|owner| seen.contains(owner))
        });
        for (operation, program) in manifest.typescript_method_programs {
            let valid = if let Some(arity) = program.get("key_arity") {
                arity
                    .as_u64()
                    .and_then(|arity| usize::try_from(arity).ok())
                    .is_some_and(|arity| {
                        operation.rsplit_once('.').is_some_and(|(owner, _)| {
                            program.get("receiver").and_then(serde_json::Value::as_str)
                                == Some(owner)
                                && keyed_operations
                                    .get(&operation)
                                    .is_some_and(|keys| keys.contains(&arity))
                        })
                    })
            } else {
                open_operations.contains(&operation)
            };
            if !valid {
                return Err(format!(
                    "invalid TypeScript method program for `{operation}`"
                ));
            }
            self.typescript_method_programs.insert(operation, program);
        }
        self.typescript_type_programs
            .extend(manifest.typescript_literal_method_programs);
        self.typescript_type_programs
            .extend(manifest.typescript_indexed_result_programs);
        for rule in manifest.indexed_receiver_lookups {
            if !seen.contains(&rule.receiver)
                || rule.js_name.is_empty()
                || rule.result_program.as_ref().is_some_and(|name| {
                    rule.result_cases.is_empty()
                        || !self.typescript_type_programs.contains_key(name)
                })
            {
                return Err(format!(
                    "invalid indexed JavaScript receiver `{}`",
                    rule.receiver
                ));
            }
            let entries = self
                .indexed_receiver_lookups
                .entry(rule.receiver.clone())
                .or_default();
            if !entries.contains(&rule) {
                entries.push(rule);
            }
        }
        Ok(())
    }
}

fn omitted_literal_overload(
    adapter: &Member,
    original: &str,
    members: &[Member],
    programs: &BTreeMap<String, serde_json::Value>,
) -> bool {
    adapter.kind == "method"
        && adapter.fixed_key.is_none()
        && adapter.parameters.is_empty()
        && !adapter.optional_method
        && crate::terlan_hir::source_name_to_terlan_identifier(&adapter.js_name) == original
        && members.iter().any(|literal| {
            literal.kind == "method"
                && literal.fixed_key.is_some()
                && literal.fixed_key_prefix.is_empty()
                && literal.parameters.is_empty()
                && literal.js_name == adapter.js_name
                && literal.receiver_type == adapter.receiver_type
                && literal.type_parameters == adapter.type_parameters
                && literal.return_type == adapter.return_type
                && literal.undefined_only == adapter.undefined_only
        })
        && literal_method_result_program(&adapter.return_type)
            .is_some_and(|program| programs.contains_key(&program))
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
