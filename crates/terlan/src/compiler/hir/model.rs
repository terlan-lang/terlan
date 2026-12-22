use std::collections::{HashMap, HashSet};

use crate::terlan_syntax::span::Span;
use crate::terlan_syntax::SyntaxExprOutput;

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
/// Public module interface used by downstream resolver/typecheck phases.
///
/// Inputs: syntax-output module or decoded interface-bundle payload. Output:
/// importable module surface. Transformation: strips implementation bodies while
/// preserving exported types, constructors, functions, traits, conformances,
/// docs, and overload metadata.
pub struct ModuleInterface {
    pub module: String,
    /// Provider candidates derived from the same parsed interface bytes.
    pub dependency_modules: std::collections::BTreeSet<String>,
    pub docs: Vec<String>,
    pub public_types: HashSet<String>,
    pub private_types: HashSet<String>,
    pub opaque_types: HashSet<String>,
    pub type_params: HashMap<String, Vec<String>>,
    pub type_bodies: HashMap<String, Vec<String>>,
    pub type_variant_docs: HashMap<String, Vec<Vec<String>>>,
    pub struct_fields: HashMap<String, Vec<StructFieldSignature>>,
    pub type_docs: HashMap<String, Vec<String>>,
    pub shapes: HashMap<String, ShapeSignature>,
    pub traits: HashMap<String, TraitSignature>,
    pub trait_conformances: Vec<TraitConformanceSignature>,
    pub constructors: HashMap<String, Vec<ConstructorSignature>>,
    #[serde(with = "callables")]
    pub functions: HashMap<(String, usize), FunctionSignature>,
    #[serde(with = "callables")]
    pub function_overloads: HashMap<(String, usize), Vec<FunctionSignature>>,
    pub constants: HashMap<String, ConstantSignature>,
    #[serde(with = "callables")]
    pub const_functions: HashMap<(String, usize), ConstFunctionSignature>,
    #[serde(with = "callables")]
    pub expression_macros: HashMap<(String, usize), ExpressionMacroSignature>,
    pub valued_unions: HashMap<String, ValuedUnionSignature>,
    pub associated_constants: HashMap<String, ConstantSignature>,
}

#[derive(Debug)]
pub(crate) struct AmbiguousArm;

impl ModuleInterface {
    /// An unqualified arm must identify one exported union independently
    /// of the order of the interface's hash table.
    pub(crate) fn valued_union_arm(
        &self,
        name: &str,
    ) -> Result<Option<(&ValuedUnionSignature, &ValuedUnionArmSignature)>, AmbiguousArm> {
        let mut matches = self.valued_unions.values().filter_map(|union| {
            let arm = union.arms.iter().find(|arm| arm.name == name)?;
            Some((union, arm))
        });
        let first = matches.next();
        if matches.next().is_some() {
            return Err(AmbiguousArm);
        }
        Ok(first)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing expression macro signature.
pub struct ExpressionMacroSignature {
    pub name: String,
    pub params: Vec<ParamSignature>,
    pub return_type: String,
    pub template: SyntaxExprOutput,
    pub fingerprint: String,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing constant signature.
pub struct ConstantSignature {
    pub name: String,
    pub annotation: String,
    pub value: SyntaxExprOutput,
    pub value_text: String,
    pub fingerprint: String,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing const function signature.
pub struct ConstFunctionSignature {
    pub name: String,
    pub params: Vec<ParamSignature>,
    pub return_type: String,
    pub body: SyntaxExprOutput,
    pub body_text: String,
    pub fingerprint: String,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing valued union signature.
pub struct ValuedUnionSignature {
    pub name: String,
    pub representation: String,
    pub arms: Vec<ValuedUnionArmSignature>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing valued union arm signature.
pub struct ValuedUnionArmSignature {
    pub name: String,
    pub value: SyntaxExprOutput,
    pub value_text: String,
    pub fingerprint: String,
    pub docs: Vec<String>,
}

/// Public field signature for a struct exported through a module interface.
///
/// Inputs:
/// - One source struct field from syntax output.
///
/// Output:
/// - Stable interface metadata containing the field name and normalized type.
///
/// Transformation:
/// - Drops source spans and default expressions so imported modules can type
///   check and expand included struct shape without depending on implementation
///   source text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StructFieldSignature {
    pub name: String,
    pub annotation: String,
    pub is_private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Shape signature exported through a module interface.
///
/// Inputs: public parse-preserved `shape` declaration. Output: source-shaped
/// raw signature metadata. Transformation: keeps shape declarations visible in
/// generated summaries and supplies canonical source to imported-shape
/// expansion without exposing provider implementation bodies.
pub struct ShapeSignature {
    pub name: String,
    pub signature: String,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Constructor signature exported through a module interface.
///
/// Inputs: syntax-output constructor clause. Output: callable constructor
/// signature. Transformation: records fixed parameters, optional vararg,
/// return type, body summary, arity policy, visibility, and docs.
pub struct ConstructorSignature {
    pub parameter_bounds: Vec<(usize, String)>,
    pub name: String,
    pub type_params: Vec<String>,
    pub params: Vec<ParamSignature>,
    pub vararg: Option<ParamSignature>,
    pub return_type: String,
    pub body: String,
    pub min_arity: usize,
    pub varargs: bool,
    pub public: bool,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Function or receiver-method signature exported through an interface.
///
/// Inputs: syntax-output function or receiver-method signature. Output:
/// callable signature metadata. Transformation: records normalized parameter
/// and return annotations plus receiver/visibility/purity/doc metadata.
pub struct FunctionSignature {
    pub name: String,
    pub generic_params: Vec<String>,
    pub params: Vec<ParamSignature>,
    pub return_type: String,
    pub generic_bounds: Vec<String>,
    pub receiver_method: bool,
    pub receiver_mutable: bool,
    pub public: bool,
    pub pure: bool,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Trait signature exported through an interface.
///
/// Inputs: public syntax-output trait declaration. Output: trait methods and
/// inheritance metadata. Transformation: keeps type params, super traits,
/// method signatures, and docs without implementation bodies.
pub struct TraitSignature {
    pub name: String,
    pub type_params: Vec<String>,
    pub super_traits: Vec<String>,
    pub methods: HashMap<String, TraitMethodSignature>,
    pub constants: HashMap<String, TraitConstantSignature>,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Data describing trait constant signature.
pub struct TraitConstantSignature {
    pub annotation: String,
    pub default: Option<SyntaxExprOutput>,
    pub default_text: Option<String>,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Trait method signature exported through an interface.
///
/// Inputs: syntax-output trait method declaration. Output: method signature.
/// Transformation: records params, return type, generic bounds, default-body
/// availability, and docs.
pub struct TraitMethodSignature {
    pub has_receiver: bool,
    pub generic_params: Vec<String>,
    pub params: Vec<ParamSignature>,
    pub return_type: String,
    pub generic_bounds: Vec<String>,
    pub has_default: bool,
    pub pure: bool,
    pub docs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
/// Trait conformance fact exported through an interface.
///
/// Inputs: declaration-site `implements` or explicit impl declaration. Output:
/// normalized conformance metadata. Transformation: records trait, owner type,
/// polarity, source category, and visibility for imported conformance checks.
pub struct TraitConformanceSignature {
    pub trait_ref: String,
    pub generic_params: Vec<String>,
    pub for_type: String,
    pub is_negative: bool,
    pub source: TraitConformanceSource,
    pub public: bool,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
/// Source form that introduced a trait conformance.
///
/// Inputs: syntax declaration kind. Output: implements or explicit-impl tag.
/// Transformation: classifies conformance provenance without affecting backend
/// lowering.
pub enum TraitConformanceSource {
    Implements,
    ExplicitImpl,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
/// Parameter signature used by HIR interfaces.
///
/// Inputs: syntax-output parameter. Output: name, normalized annotation, and
/// mutability/default metadata. Transformation: removes spans while preserving
/// callable type shape plus structured and source-like defaults for executable
/// lowering and generated interface summaries.
pub struct ParamSignature {
    pub name: String,
    pub annotation: String,
    pub is_mutable: bool,
    /// Structured compile-time default retained for executable call lowering.
    pub default: Option<SyntaxExprOutput>,
    pub default_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Visibility of a type name in HIR.
///
/// Inputs: declaration visibility. Output: public or private tag.
/// Transformation: normalizes source visibility for import and export checks.
pub enum TypeVisibility {
    Public,
    Private,
}

#[derive(Debug, Clone)]
/// Function symbol resolved in the current module.
///
/// Inputs: syntax-output function or method declaration. Output: local symbol
/// table entry. Transformation: records callable shape, export/public flags,
/// purity metadata, docs, and source span for duplicate/export diagnostics.
pub struct FunctionSymbol {
    pub name: String,
    pub arity: usize,
    pub generic_params: Vec<String>,
    pub params: Vec<ParamSignature>,
    pub return_type: String,
    pub generic_bounds: Vec<String>,
    pub receiver_method: bool,
    pub receiver_mutable: bool,
    pub public: bool,
    pub exported: bool,
    pub pure: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
/// Imported type or trait item resolved from an interface.
///
/// Inputs: import item and provider interface. Output: local import binding.
/// Transformation: records local alias, provider module/name, visibility, and
/// source span for duplicate diagnostics.
pub struct ImportedItem {
    pub local_name: String,
    pub source_module: String,
    pub source_name: String,
    pub visibility: TypeVisibility,
    pub span: Span,
}

#[derive(Debug, Clone)]
/// Fully resolved module summary.
///
/// Inputs: syntax-output module plus visible interfaces. Output: local symbols,
/// imports, generated interface, and diagnostics. Transformation: resolves
/// imports/exports/types/functions while preserving loaded interface metadata.
pub struct ResolvedModule {
    pub name: String,
    pub function_symbols: HashMap<(String, usize), FunctionSymbol>,
    pub local_type_names: HashMap<String, TypeVisibility>,
    pub imported_types: HashMap<String, ImportedItem>,
    pub imported_traits: HashMap<String, ImportedItem>,
    pub imported_constants: HashMap<String, ImportedItem>,
    pub interface_map: std::sync::Arc<HashMap<String, ModuleInterface>>,
    pub interface: ModuleInterface,
    /// Trait headers rejected before insertion of their implicit owner.
    /// Resolve errors can move to the phase report before type checking.
    pub invalid_trait_headers: Vec<Span>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone)]
/// HIR diagnostic.
///
/// Inputs: resolver error condition. Output: span/message diagnostic.
/// Transformation: attaches HIR messages to source spans for later display.
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

#[derive(Debug)]
/// Resolver result wrapper.
///
/// Inputs: syntax-output module resolution. Output: resolved module.
/// Transformation: packages the resolved module for callers while leaving room
/// for future resolver metadata.
pub struct ResolveResult {
    pub module: ResolvedModule,
}

// JSON object keys cannot preserve (name, arity) tuples. Store the overloads
// as sorted entries so no name mangling or iteration order enters the cache.
mod callables {
    use super::HashMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Key = (String, usize);

    pub(super) fn serialize<S: Serializer, V: Serialize>(
        values: &HashMap<Key, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut entries = values.iter().collect::<Vec<_>>();
        entries.sort_unstable_by_key(|(key, _)| *key);
        entries.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<HashMap<Key, V>, D::Error> {
        let entries = Vec::<(Key, V)>::deserialize(deserializer)?;
        let mut result = HashMap::with_capacity(entries.len());
        for (key, value) in entries {
            if result.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("duplicate callable identity"));
            }
        }
        Ok(result)
    }
}
