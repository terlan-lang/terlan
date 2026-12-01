//! Maps parsed TypeScript declaration types to checked Terlan signatures.

use crate::terlan_hir::source_name_to_terlan_identifier;
use std::collections::{BTreeMap, BTreeSet};

/// TypeScript primitive type names accepted by the binding mapper.
///
/// Inputs:
/// - Values are produced by the TypeScript declaration parser.
///
/// Output:
/// - A closed primitive vocabulary that can be mapped into Terlan type text.
///
/// Transformation:
/// - Keeps primitive mapping independent from Oxc AST node shapes so the
///   generator owns a stable neutral model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TsPrimitiveType {
    String,
    Number,
    Boolean,
    BigInt,
    Void,
}

/// Neutral TypeScript record field used by binding-generation mapping.
///
/// Inputs:
/// - Values model TypeScript object/type-literal fields after parsing.
///
/// Output:
/// - Field name, optional marker, and field type reference.
///
/// Transformation:
/// - Keeps anonymous object fields structured until the mapper emits a Terlan
///   named-tuple type or records a skip diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct TsRecordField {
    pub(super) name: String,
    /// A declaration-local optional symbol, qualified by its declaring file.
    pub(super) private_symbol: bool,
    pub(super) optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) readonly: bool,
    pub(super) ty: TsTypeRef,
}

impl TsRecordField {
    pub(super) fn string_name(&self) -> Option<&str> {
        (!self.private_symbol).then_some(&self.name)
    }

    pub(super) fn same_key(&self, other: &Self) -> bool {
        self.private_symbol == other.private_symbol && self.name == other.name
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct TsTupleElement {
    pub(super) label: Option<String>,
    pub(super) ty: TsTypeRef,
    pub(super) optional: bool,
    pub(super) rest: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct TsConditionalType {
    pub(super) check: TsTypeRef,
    pub(super) constraint: TsTypeRef,
    pub(super) then_type: TsTypeRef,
    pub(super) else_type: TsTypeRef,
    pub(super) distribute_over: Option<String>,
}

impl TsConditionalType {
    pub(super) fn empty_key_object(&self) -> Option<&TsTypeRef> {
        let TsTypeRef::KeyOf(object) = &self.check else {
            return None;
        };
        (self.constraint == TsTypeRef::Never && self.distribute_over.is_none())
            .then_some(object.as_ref())
    }

    pub(super) fn inferred_names(&self) -> Vec<String> {
        self.constraint.inferred_names()
    }
}

impl TsTypeRef {
    /// A single string substitution preserves the full domain of this template.
    pub(super) fn index_template(&self) -> Option<(&str, &str)> {
        let Self::TemplateLiteral { strings, holes } = self else {
            return None;
        };
        match (strings.as_slice(), holes.as_slice()) {
            ([prefix, suffix], [Self::Primitive(TsPrimitiveType::String)])
                if !prefix.is_empty() || !suffix.is_empty() =>
            {
                Some((prefix, suffix))
            }
            _ => None,
        }
    }

    pub(super) fn index_key_domains(&self) -> Option<BTreeMap<&'static str, &Self>> {
        let domain = match self {
            Self::Primitive(TsPrimitiveType::String) => "string",
            Self::Primitive(TsPrimitiveType::Number) => "number",
            Self::Named(name) if name == "std.js.Symbol" => "symbol",
            Self::Union(arms) => {
                let mut domains = BTreeMap::new();
                for arm in arms {
                    domains.extend(arm.index_key_domains()?);
                }
                return Some(domains);
            }
            _ => return None,
        };
        Some(BTreeMap::from([(domain, self)]))
    }

    pub(super) fn string_literals(&self) -> Option<BTreeSet<&str>> {
        let alternatives = match self {
            Self::Union(alternatives) => alternatives.as_slice(),
            literal => std::slice::from_ref(literal),
        };
        if alternatives.is_empty() {
            return None;
        }
        alternatives
            .iter()
            .map(|alternative| match alternative {
                Self::StringLiteral(value) => Some(value.as_str()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn string_templates(&self) -> Option<Vec<Vec<String>>> {
        let arms = match self {
            Self::Union(arms) => arms.as_slice(),
            value => std::slice::from_ref(value),
        };
        let templates: BTreeSet<_> = arms
            .iter()
            .map(|arm| match arm {
                Self::StringLiteral(value) => Some(vec![value.clone()]),
                Self::TemplateLiteral { strings, holes }
                    if !holes.is_empty()
                        && strings.len() == holes.len() + 1
                        && holes
                            .iter()
                            .all(|hole| *hole == Self::Primitive(TsPrimitiveType::String)) =>
                {
                    Some(strings.clone())
                }
                _ => None,
            })
            .collect::<Option<_>>()?;
        templates
            .iter()
            .any(|parts| parts.len() > 1)
            .then(|| templates.into_iter().collect())
    }

    pub(super) fn inferred_names(&self) -> Vec<String> {
        fn collect(ty: &TsTypeRef, names: &mut Vec<String>) {
            match ty {
                TsTypeRef::Union(parts)
                | TsTypeRef::TemplateLiteral { holes: parts, .. }
                | TsTypeRef::Generic { args: parts, .. } => {
                    for part in parts {
                        collect(part, names);
                    }
                }
                TsTypeRef::InferString(name) | TsTypeRef::Infer { name, .. } => {
                    names.push(name.clone());
                }
                TsTypeRef::Record(fields) => {
                    for field in fields {
                        collect(&field.ty, names);
                    }
                }
                TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements) => {
                    for element in elements {
                        collect(&element.ty, names);
                    }
                }
                TsTypeRef::Array(item)
                | TsTypeRef::ReadonlyArray(item)
                | TsTypeRef::StringRecord(item) => collect(item, names),
                TsTypeRef::Callback {
                    params,
                    return_type,
                }
                | TsTypeRef::MethodCallback {
                    params,
                    return_type,
                } => {
                    for param in params {
                        collect(param, names);
                    }
                    collect(return_type, names);
                }
                TsTypeRef::ReceiverCallback {
                    receiver,
                    params,
                    rest,
                    return_type,
                } => {
                    collect(receiver, names);
                    for param in params {
                        collect(param, names);
                    }
                    if let Some(rest) = rest {
                        collect(rest, names);
                    }
                    collect(return_type, names);
                }
                TsTypeRef::RestCallback {
                    rest, return_type, ..
                } => {
                    collect(rest, names);
                    collect(return_type, names);
                }
                TsTypeRef::PredicateCallback { narrowed, .. } => collect(narrowed, names),
                _ => {}
            }
        }
        let mut names = Vec::new();
        collect(self, &mut names);
        names
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct TsConstructorType {
    pub(super) is_abstract: bool,
    pub(super) params: Vec<TsTupleElement>,
    pub(super) instance: TsTypeRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TsConstructorUtility {
    Instance,
    Parameters,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct TsNumberLiteral {
    spelling: String,
    bits: u64,
}

impl TsNumberLiteral {
    pub(super) fn new(value: f64, spelling: String) -> Self {
        // TypeScript assigns both zero spellings the same singleton type.
        let bits = if value == 0.0 { 0 } else { value.to_bits() };
        Self { spelling, bits }
    }

    pub(super) fn bits(&self) -> u64 {
        self.bits
    }

    pub(super) fn json_number(&self) -> Option<serde_json::Number> {
        let value = f64::from_bits(self.bits);
        if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
            Some(serde_json::Number::from(value as i64))
        } else {
            serde_json::Number::from_f64(value)
        }
    }
}

impl std::fmt::Debug for TsNumberLiteral {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.spelling, formatter)
    }
}

impl PartialEq for TsNumberLiteral {
    fn eq(&self, other: &Self) -> bool {
        self.bits == other.bits
    }
}

impl Eq for TsNumberLiteral {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::commands::bind) enum TsMappedOptionality {
    Preserve,
    Add,
    Remove,
}

/// Neutral TypeScript type reference used by binding-generation mapping.
///
/// Inputs:
/// - Values model selected TypeScript declaration type shapes after parsing.
///
/// Output:
/// - Structured type references for the mapper.
///
/// Transformation:
/// - Separates Oxc parsing from Terlan type generation and lets unsupported
///   shapes carry stable skip reasons before generated files are written.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TsTypeRef {
    Primitive(TsPrimitiveType),
    BrandedPrimitive {
        name: String,
        primitive: TsPrimitiveType,
    },
    Named(String),
    Generic {
        name: String,
        args: Vec<TsTypeRef>,
    },
    ImportType {
        specifier: String,
        name: String,
        args: Vec<TsTypeRef>,
    },
    ValueQuery(String),
    UnresolvedGenericArguments(String),
    StringLiteral(String),
    NumberLiteral(TsNumberLiteral),
    BooleanLiteral(bool),
    TemplateLiteral {
        strings: Vec<String>,
        holes: Vec<TsTypeRef>,
    },
    InferString(String),
    Infer {
        name: String,
        bound: Option<Box<TsTypeRef>>,
    },
    Array(Box<TsTypeRef>),
    ReadonlyArray(Box<TsTypeRef>),
    Tuple(Vec<TsTupleElement>),
    ReadonlyTuple(Vec<TsTupleElement>),
    Union(Vec<TsTypeRef>),
    Intersection(Vec<TsTypeRef>),
    KeyOf(Box<TsTypeRef>),
    StringKeys(Box<TsTypeRef>),
    KeyPaths {
        shape: Box<TsTypeRef>,
        separator: String,
        suffix: String,
    },
    UnionFilter {
        members: Box<TsTypeRef>,
        constraint: Box<TsTypeRef>,
        keep_matches: bool,
    },
    Indexed {
        object: Box<TsTypeRef>,
        index: Box<TsTypeRef>,
    },
    Pick {
        object: Box<TsTypeRef>,
        keys: Box<TsTypeRef>,
    },
    Omit {
        object: Box<TsTypeRef>,
        keys: Box<TsTypeRef>,
    },
    MappedRecord {
        key: String,
        keys: Box<TsTypeRef>,
        remap: Option<Box<TsTypeRef>>,
        value: Box<TsTypeRef>,
        inherits_optional: bool,
        optionality: TsMappedOptionality,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        readonly: Option<bool>,
    },
    KeyedRecord {
        keys: Box<TsTypeRef>,
        value: Box<TsTypeRef>,
    },
    Partial(Box<TsTypeRef>),
    Awaited(Box<TsTypeRef>),
    NonNullable(Box<TsTypeRef>),
    NoInfer(Box<TsTypeRef>),
    ReturnType(Box<TsTypeRef>),
    MethodQuery {
        receiver: Box<TsTypeRef>,
        member: Option<String>,
        args: Vec<TsTypeRef>,
    },
    StringRecord(Box<TsTypeRef>),
    Record(Vec<TsRecordField>),
    /// A structural record whose keys and field values can cross the JS boundary unchanged.
    HostRecord(Vec<TsRecordField>),
    /// A computed object shape that still needs a checked JavaScript binding.
    ProjectedRecord(Vec<TsRecordField>),
    Callback {
        params: Vec<TsTypeRef>,
        return_type: Box<TsTypeRef>,
    },
    ReceiverCallback {
        receiver: Box<TsTypeRef>,
        params: Vec<TsTypeRef>,
        rest: Option<Box<TsTypeRef>>,
        return_type: Box<TsTypeRef>,
    },
    /// A method signature retains bivariant parameters in TypeScript relations.
    MethodCallback {
        params: Vec<TsTypeRef>,
        return_type: Box<TsTypeRef>,
    },
    RestCallback {
        rest: Box<TsTypeRef>,
        return_type: Box<TsTypeRef>,
        bivariant: bool,
    },
    PredicateCallback {
        params: Vec<TsTypeRef>,
        rest: Option<Box<TsTypeRef>>,
        subject: usize,
        narrowed: Box<TsTypeRef>,
    },
    CallableBound,
    ObjectBound,
    JsonParseResult,
    Conditional(Box<TsConditionalType>),
    /// Constructor-only operands can be distinguished from callable types.
    ConstructorType,
    Constructor(Box<TsConstructorType>),
    ConstructorUtility(TsConstructorUtility, Box<TsTypeRef>),
    Deferred {
        #[serde(skip, default = "deferred_binding_reason")]
        reason: &'static str,
        detail: String,
    },
    Never,
    #[cfg(test)]
    #[serde(skip)]
    OverloadSet(Vec<TsTypeRef>),
    Null,
    Undefined,
    Object,
    Any,
    Unknown,
}

fn deferred_binding_reason() -> &'static str {
    "ts_bindgen.unsupported_type"
}

impl TsTypeRef {
    pub(super) fn is_recursive_union(&self, name: &str) -> bool {
        fn references(ty: &mut TsTypeRef, name: &str) -> bool {
            if matches!(ty, TsTypeRef::Named(target) if target == name) {
                return true;
            }
            let mut found = false;
            ty.for_each_child_mut(|child| found |= references(child, name));
            found
        }

        matches!(self, Self::Union(arms) if arms.iter().any(|arm| references(&mut arm.clone(), name)))
    }

    pub(super) fn is_record_union(&self) -> bool {
        matches!(self, Self::Union(types) if !types.is_empty()
            && types.iter().all(|ty| ty.record_fields().is_some()))
    }

    /// Finds a distinct field for each arm that all other arms forbid.
    pub(super) fn exclusive_record_cases(&self) -> Option<Vec<(&[TsRecordField], &str)>> {
        let Self::Union(arms) = self else {
            return None;
        };
        if arms.len() < 2 {
            return None;
        }
        let records = arms
            .iter()
            .map(Self::record_fields)
            .collect::<Option<Vec<_>>>()?;
        records
            .iter()
            .enumerate()
            .map(|(index, &fields)| {
                let name = fields.iter().find_map(|field| {
                    let name = field.string_name()?;
                    (!matches!(field.ty, Self::Never | Self::Undefined)
                        && records.iter().enumerate().all(|(other, record)| {
                            index == other
                                || record.iter().any(|candidate| {
                                    candidate.same_key(field)
                                        && candidate.optional
                                        && candidate.ty == Self::Never
                                })
                        }))
                    .then_some(name)
                })?;
                Some((fields, name))
            })
            .collect()
    }

    pub(super) fn record_fields(&self) -> Option<&[TsRecordField]> {
        match self {
            Self::Record(fields) | Self::ProjectedRecord(fields) => Some(fields),
            _ => None,
        }
    }

    pub(super) fn record_discriminant(&self) -> Option<&str> {
        let Self::Union(arms) = self else {
            return None;
        };
        if arms.len() < 2 {
            return None;
        }
        let records = arms
            .iter()
            .map(Self::record_fields)
            .collect::<Option<Vec<_>>>()?;
        records[0].iter().find_map(|field| {
            field.string_name()?;
            let mut literals = Vec::new();
            for record in &records {
                let candidate = record.iter().find(|item| item.same_key(field))?;
                let literal = match &candidate.ty {
                    Self::StringLiteral(_) | Self::BooleanLiteral(_) => candidate.ty.clone(),
                    Self::NumberLiteral(value) if value.json_number().is_some() => {
                        candidate.ty.clone()
                    }
                    _ => return None,
                };
                if literals.contains(&literal) {
                    return None;
                }
                literals.push(literal);
            }
            Some(field.name.as_str())
        })
    }

    /// A broad string case can coexist with literal cases for construction.
    /// It cannot distinguish those cases when reading an existing object.
    pub(super) fn record_constructor_discriminant(&self) -> Option<&str> {
        if let Some(discriminator) = self.record_discriminant() {
            return Some(discriminator);
        }
        let Self::Union(arms) = self else {
            return None;
        };
        if arms.len() < 2 {
            return None;
        }
        let records = arms
            .iter()
            .map(Self::record_fields)
            .collect::<Option<Vec<_>>>()?;
        records[0].iter().find_map(|field| {
            field.string_name()?;
            let mut has_fallback = false;
            let mut literals = BTreeSet::new();
            for record in &records {
                let candidate = record.iter().find(|item| item.same_key(field))?;
                match &candidate.ty {
                    Self::StringLiteral(value) if literals.insert(value) => {}
                    Self::Primitive(TsPrimitiveType::String)
                        if !candidate.optional && !has_fallback =>
                    {
                        has_fallback = true;
                    }
                    _ => return None,
                }
            }
            has_fallback.then_some(field.name.as_str())
        })
    }

    /// Finds the required property that distinguishes a record from an absent-property arm.
    pub(super) fn record_presence_discriminant(
        &self,
    ) -> Option<(&[TsRecordField], &[TsRecordField], &TsRecordField)> {
        let Self::Union(arms) = self else {
            return None;
        };
        let [left, right] = arms.as_slice() else {
            return None;
        };
        let left = left.record_fields()?;
        let right = right.record_fields()?;
        let mut candidates =
            [(left, right), (right, left)]
                .into_iter()
                .filter_map(|(absent, present)| {
                    let field = absent.iter().find(|field| {
                        field.string_name().is_some()
                            && field.optional
                            && matches!(field.ty, Self::Undefined | Self::Never)
                            && present
                                .iter()
                                .any(|required| !required.optional && required.same_key(field))
                    })?;
                    Some((absent, present, field))
                });
        let candidate = candidates.next()?;
        candidates.next().is_none().then_some(candidate)
    }

    pub(super) fn is_string_record_bound(&self) -> bool {
        self.string_record().is_some_and(|(ty, _)| {
            *ty == Self::Unknown || matches!(ty, Self::Named(name) if name == "std.js.Unknown")
        })
    }

    pub(super) fn string_record(&self) -> Option<(&Self, bool)> {
        match self {
            Self::StringRecord(value) => Some((value, false)),
            Self::Generic { name, args }
                if matches!(name.as_str(), "std.js.Record" | "std.js.ReadonlyRecord") =>
            {
                let [value] = args.as_slice() else {
                    return None;
                };
                Some((value, name == "std.js.ReadonlyRecord"))
            }
            _ => None,
        }
    }

    pub(super) fn is_key_constraint(&self) -> bool {
        matches!(self, Self::KeyOf(_) | Self::StringKeys(_))
            || matches!(self, Self::Generic { name, args }
                if name == "Extract" && matches!(args.as_slice(), [Self::KeyOf(_), Self::Primitive(TsPrimitiveType::String)]))
    }

    pub(super) fn contains_receiver_callback(&self) -> bool {
        fn contains(ty: &mut TsTypeRef) -> bool {
            if matches!(ty, TsTypeRef::ReceiverCallback { .. }) {
                return true;
            }
            let mut found = false;
            ty.for_each_child_mut(|child| found = found || contains(child));
            found
        }

        contains(&mut self.clone())
    }

    pub(super) fn requires_declaration_graph(&self) -> bool {
        match self {
            Self::Never
            | Self::Tuple(_)
            | Self::ReadonlyTuple(_)
            | Self::ReadonlyArray(_)
            | Self::TemplateLiteral { .. }
            | Self::InferString(_)
            | Self::Infer { .. }
            | Self::MethodCallback { .. }
            | Self::PredicateCallback { .. }
            | Self::BrandedPrimitive { .. }
            | Self::HostRecord(_)
            | Self::ProjectedRecord(_)
            | Self::Conditional(_)
            | Self::Intersection(_)
            | Self::KeyOf(_)
            | Self::StringKeys(_)
            | Self::KeyPaths { .. }
            | Self::UnionFilter { .. }
            | Self::Indexed { .. }
            | Self::Pick { .. }
            | Self::Omit { .. }
            | Self::MappedRecord { .. }
            | Self::KeyedRecord { .. }
            | Self::Partial(_)
            | Self::Awaited(_)
            | Self::NonNullable(_)
            | Self::NoInfer(_)
            | Self::ReturnType(_)
            | Self::MethodQuery { .. }
            | Self::ImportType { .. }
            | Self::ValueQuery(_)
            | Self::StringRecord(_)
            | Self::Constructor(_)
            | Self::ConstructorUtility(..)
            | Self::JsonParseResult => true,
            Self::Generic { args, .. } | Self::Union(args) => {
                args.iter().any(Self::requires_declaration_graph)
            }
            Self::Array(item) => item.requires_declaration_graph(),
            Self::Record(fields) => fields
                .iter()
                .any(|field| field.private_symbol || field.ty.requires_declaration_graph()),
            Self::Callback {
                params,
                return_type,
            } => {
                params.iter().any(Self::requires_declaration_graph)
                    || return_type.requires_declaration_graph()
            }
            _ => false,
        }
    }

    pub(super) fn for_each_child_mut(&mut self, mut visit: impl FnMut(&mut Self)) {
        match self {
            Self::Generic { args, .. }
            | Self::ImportType { args, .. }
            | Self::Union(args)
            | Self::Intersection(args) => args.iter_mut().for_each(visit),
            Self::TemplateLiteral { holes, .. } => holes.iter_mut().for_each(visit),
            Self::Array(item)
            | Self::ReadonlyArray(item)
            | Self::KeyOf(item)
            | Self::StringKeys(item)
            | Self::KeyPaths { shape: item, .. }
            | Self::Partial(item)
            | Self::Awaited(item)
            | Self::NonNullable(item)
            | Self::NoInfer(item)
            | Self::ReturnType(item)
            | Self::StringRecord(item) => visit(item),
            Self::MethodQuery { receiver, args, .. } => {
                visit(receiver);
                args.iter_mut().for_each(visit);
            }
            Self::UnionFilter {
                members: object,
                constraint: index,
                ..
            }
            | Self::Indexed { object, index }
            | Self::Pick {
                object,
                keys: index,
            }
            | Self::Omit {
                object,
                keys: index,
            }
            | Self::KeyedRecord {
                value: object,
                keys: index,
                ..
            } => {
                visit(object);
                visit(index);
            }
            Self::MappedRecord {
                keys, remap, value, ..
            } => {
                visit(keys);
                if let Some(remap) = remap {
                    visit(remap);
                }
                visit(value);
            }
            Self::Tuple(elements) | Self::ReadonlyTuple(elements) => elements
                .iter_mut()
                .for_each(|element| visit(&mut element.ty)),
            Self::Record(fields) | Self::HostRecord(fields) | Self::ProjectedRecord(fields) => {
                fields.iter_mut().for_each(|field| visit(&mut field.ty))
            }
            Self::Callback {
                params,
                return_type,
            }
            | Self::MethodCallback {
                params,
                return_type,
            } => {
                params.iter_mut().for_each(&mut visit);
                visit(return_type);
            }
            Self::ReceiverCallback {
                receiver,
                params,
                rest,
                return_type,
            } => {
                visit(receiver);
                params.iter_mut().for_each(&mut visit);
                if let Some(rest) = rest {
                    visit(rest);
                }
                visit(return_type);
            }
            Self::Conditional(conditional) => {
                visit(&mut conditional.check);
                visit(&mut conditional.constraint);
                visit(&mut conditional.then_type);
                visit(&mut conditional.else_type);
            }
            Self::RestCallback {
                rest, return_type, ..
            } => {
                visit(rest);
                visit(return_type);
            }
            Self::PredicateCallback {
                params,
                rest,
                narrowed,
                ..
            } => {
                params.iter_mut().for_each(&mut visit);
                if let Some(rest) = rest {
                    visit(rest);
                }
                visit(narrowed);
            }
            Self::Constructor(constructor) => {
                constructor
                    .params
                    .iter_mut()
                    .for_each(|parameter| visit(&mut parameter.ty));
                visit(&mut constructor.instance);
            }
            Self::ConstructorUtility(_, argument) => visit(argument),
            Self::Infer {
                bound: Some(bound), ..
            } => visit(bound),
            _ => {}
        }
    }
}

/// Result of mapping one TypeScript type reference.
///
/// Inputs:
/// - Produced by `map_ts_type_to_terlan`.
///
/// Output:
/// - Terlan type text when mapping is conservative and supported.
/// - Stable skip diagnostics when mapping would be lossy or unsafe.
///
/// Transformation:
/// - Gives the generator a manifest-ready contract: every unsupported type
///   shape has a reason code instead of silently becoming `Dynamic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TsTypeMapping {
    pub(super) terlan_type: Option<String>,
    pub(super) skipped: Vec<TsTypeSkip>,
}

/// Stable skip diagnostic for a TypeScript type mapping.
///
/// Inputs:
/// - Produced when a TypeScript type cannot be emitted conservatively.
///
/// Output:
/// - Reason code and source type label suitable for generated manifests.
///
/// Transformation:
/// - Converts mapper refusal into deterministic metadata for release review
///   and CI drift checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TsTypeSkip {
    pub(super) reason: &'static str,
    pub(super) source: String,
}

/// Maps a neutral TypeScript type into Terlan type text.
///
/// Inputs:
/// - `ty`: neutral TypeScript type reference from the future parser adapter.
///
/// Output:
/// - `TsTypeMapping` with either a Terlan type or stable skip diagnostics.
///
/// Transformation:
/// - Maps primitive, named, generic, record, callback, array, optional,
///   nullable, and conservative simple-union shapes. Rejects unresolved
///   overload sets and broad dynamic TypeScript shapes with manifest-ready
///   reason codes.
pub(super) fn map_ts_type_to_terlan(ty: &TsTypeRef) -> TsTypeMapping {
    finish_mapping(map_ts_type_inner(ty))
}

/// Maps a host operation's result, where the backend can adapt a cleanup callback.
pub(super) fn map_ts_result_to_terlan(ty: &TsTypeRef) -> TsTypeMapping {
    if let TsTypeRef::Union(items) = ty {
        if items
            .iter()
            .any(|item| matches!(item, TsTypeRef::Null | TsTypeRef::Undefined))
        {
            let mut present = items.iter().filter(|item| {
                !matches!(
                    item,
                    TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never
                )
            });
            if let (Some(callback), None) = (present.next(), present.next()) {
                if matches!(callback, TsTypeRef::Callback { params, return_type }
                    | TsTypeRef::MethodCallback { params, return_type }
                    if params.is_empty() && return_type.as_ref() == &TsTypeRef::Primitive(TsPrimitiveType::Void))
                {
                    return finish_mapping(
                        map_ts_type_inner(callback).map(|ty| format!("Option[{ty}]")),
                    );
                }
            }
        }
    }
    map_ts_type_to_terlan(ty)
}

fn finish_mapping(result: Result<String, TsTypeSkip>) -> TsTypeMapping {
    match result {
        Ok(terlan_type) => TsTypeMapping {
            terlan_type: Some(terlan_type),
            skipped: Vec::new(),
        },
        Err(skip) => TsTypeMapping {
            terlan_type: None,
            skipped: vec![skip],
        },
    }
}

/// Maps one TypeScript type or returns one stable skip diagnostic.
///
/// Inputs:
/// - `ty`: neutral TypeScript type reference.
///
/// Output:
/// - `Ok(String)` with Terlan type text for supported shapes.
/// - `Err(TsTypeSkip)` for unsupported or lossy shapes.
///
/// Transformation:
/// - Delegates union handling to the optional/simple-union mapper and keeps
///   scalar and callback mapping local and deterministic.
fn map_ts_type_inner(ty: &TsTypeRef) -> Result<String, TsTypeSkip> {
    match ty {
        TsTypeRef::Primitive(TsPrimitiveType::String) => Ok("std.js.String.JsString".to_string()),
        TsTypeRef::Primitive(TsPrimitiveType::Number) => Ok("std.js.Number.JsNumber".to_string()),
        TsTypeRef::Primitive(TsPrimitiveType::Boolean) => Ok("Bool".to_string()),
        TsTypeRef::Primitive(TsPrimitiveType::BigInt) => Ok("std.js.BigInt".into()),
        TsTypeRef::Primitive(TsPrimitiveType::Void) => Ok("Unit".to_string()),
        TsTypeRef::Named(name) => Ok(name.clone()),
        TsTypeRef::BrandedPrimitive { name, .. } => Ok(name.clone()),
        TsTypeRef::Generic { name, args } => map_ts_generic_to_terlan(name, args),
        TsTypeRef::ImportType { .. } => Err(skip_type("ts_bindgen.unresolved_import_type", ty)),
        TsTypeRef::ValueQuery(name) => Err(TsTypeSkip {
            reason: "ts_bindgen.unresolved_value_type_query",
            source: format!("no checked value type for {name}"),
        }),
        TsTypeRef::UnresolvedGenericArguments(detail) => Err(TsTypeSkip {
            reason: "ts_bindgen.unresolved_generic_arguments",
            source: detail.clone(),
        }),
        TsTypeRef::Conditional(_) => Err(TsTypeSkip {
            reason: "ts_bindgen.unsupported_type",
            source: "conditional type requires a proven extends test".into(),
        }),
        TsTypeRef::Intersection(parts) => map_ts_intersection_to_terlan(ty, parts),
        TsTypeRef::KeyOf(_)
        | TsTypeRef::StringKeys(_)
        | TsTypeRef::UnionFilter { .. }
        | TsTypeRef::Indexed { .. }
        | TsTypeRef::Pick { .. }
        | TsTypeRef::Omit { .. }
        | TsTypeRef::MappedRecord { .. }
        | TsTypeRef::KeyedRecord { .. }
        | TsTypeRef::Partial(_)
        | TsTypeRef::Awaited(_)
        | TsTypeRef::NonNullable(_)
        | TsTypeRef::NoInfer(_)
        | TsTypeRef::ReturnType(_)
        | TsTypeRef::MethodQuery { .. }
        | TsTypeRef::KeyPaths { .. }
        | TsTypeRef::StringRecord(_)
        | TsTypeRef::ReadonlyArray(_)
        | TsTypeRef::TemplateLiteral { .. }
        | TsTypeRef::InferString(_)
        | TsTypeRef::Infer { .. } => Err(skip_type("ts_bindgen.unsupported_type", ty)),
        TsTypeRef::ConstructorType | TsTypeRef::Constructor(_) => {
            Err(skip_type("ts_bindgen.unsupported_type", ty))
        }
        TsTypeRef::ConstructorUtility(utility, _) => Err(TsTypeSkip {
            reason: "ts_bindgen.unsupported_type",
            source: format!("{utility:?} utility requires a known constructor signature"),
        }),
        TsTypeRef::ReceiverCallback { .. } => Err(TsTypeSkip {
            reason: "ts_bindgen.unsupported_callback_parameters",
            source: "generic, variadic, and receiver callbacks require an explicit adapter".into(),
        }),
        TsTypeRef::RestCallback { .. } => {
            Err(skip_type("ts_bindgen.unsupported_callback_parameters", ty))
        }
        TsTypeRef::PredicateCallback { .. } => {
            Err(skip_type("ts_bindgen.type_predicate_requires_binding", ty))
        }
        TsTypeRef::CallableBound | TsTypeRef::ObjectBound | TsTypeRef::JsonParseResult => {
            Err(skip_type("ts_bindgen.unsupported_type", ty))
        }
        TsTypeRef::Deferred { reason, detail } => Err(TsTypeSkip {
            reason,
            source: detail.clone(),
        }),
        TsTypeRef::Never => Ok("Never".into()),
        TsTypeRef::NumberLiteral(value) if value.spelling.starts_with('-') => Err(TsTypeSkip {
            reason: "ts_bindgen.unsupported_literal_type",
            source: "literal type is outside the first DOM binding slice".into(),
        }),
        TsTypeRef::StringLiteral(_)
        | TsTypeRef::NumberLiteral(_)
        | TsTypeRef::BooleanLiteral(_) => Err(skip_type("ts_bindgen.unsupported_literal_type", ty)),
        TsTypeRef::Array(item) => Ok(format!("std.js.Array[{}]", map_ts_type_inner(item)?)),
        TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements)
            if !elements.is_empty()
                && elements
                    .iter()
                    .all(|element| !element.rest && !element.optional) =>
        {
            let elements = elements
                .iter()
                .map(|element| map_ts_type_inner(&element.ty))
                .collect::<Result<Vec<_>, _>>()?;
            if elements.iter().any(|ty| ty.starts_with("Option[")) {
                return Err(skip_type("ts_bindgen.unsupported_tuple_element", ty));
            }
            Ok(format!("{{{}}}", elements.join(", ")))
        }
        TsTypeRef::Tuple(_) | TsTypeRef::ReadonlyTuple(_) => {
            Err(skip_type("ts_bindgen.tuple_requires_binding", ty))
        }
        TsTypeRef::Union(items) => map_ts_union_to_terlan(items),
        TsTypeRef::Record(fields) => map_ts_record_to_terlan(fields, false),
        TsTypeRef::HostRecord(fields) => map_ts_record_to_terlan(fields, true),
        TsTypeRef::ProjectedRecord(_) => Err(TsTypeSkip {
            reason: "ts_bindgen.record_requires_binding",
            source: "computed record needs a checked JavaScript object representation".into(),
        }),
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => {
            let parameters = params
                .iter()
                .map(map_ts_type_inner)
                .collect::<Result<Vec<_>, _>>()?;
            let result = map_ts_type_inner(return_type)?;
            let result = if matches!(
                return_type.as_ref(),
                TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } | TsTypeRef::Union(_)
            ) {
                format!("({result})")
            } else {
                result
            };
            Ok(format!("({}) -> {result}", parameters.join(", ")))
        }
        #[cfg(test)]
        TsTypeRef::OverloadSet(_) => Err(skip_type("ts_bindgen.overload_requires_resolution", ty)),
        TsTypeRef::Null => Ok("std.js.Null".into()),
        TsTypeRef::Undefined => Ok("std.js.Undefined".into()),
        TsTypeRef::Object => Err(skip_type("ts_bindgen.unsupported_object_type", ty)),
        TsTypeRef::Any => Err(skip_type("ts_bindgen.unsupported_any", ty)),
        TsTypeRef::Unknown => Err(skip_type("ts_bindgen.unsupported_unknown", ty)),
    }
}

// Each operand must be an independently usable host type. Inline structural
// operands can require component-wise conversion and need a separate projection.
pub(super) fn host_intersection_operands(parts: &[TsTypeRef]) -> bool {
    parts.len() >= 2
        && parts
            .iter()
            .all(|part| matches!(part, TsTypeRef::Named(_) | TsTypeRef::Generic { .. }))
}

fn map_ts_intersection_to_terlan(
    ty: &TsTypeRef,
    parts: &[TsTypeRef],
) -> Result<String, TsTypeSkip> {
    let Some((last, rest)) = parts.split_last() else {
        return Err(skip_type("ts_bindgen.unsupported_type", ty));
    };
    if !host_intersection_operands(parts) {
        return Err(skip_type("ts_bindgen.unsupported_type", ty));
    }
    rest.iter()
        .rev()
        .try_fold(map_ts_type_inner(last)?, |right, left| {
            let left = map_ts_type_inner(left)?;
            Ok(format!("std.js.Intersection[{left}, {right}]"))
        })
}

/// Maps a generic TypeScript reference into Terlan type text.
///
/// Inputs:
/// - `name`: TypeScript generic type constructor name.
/// - `args`: neutral type arguments.
///
/// Output:
/// - `Ok(String)` with Terlan generic syntax for supported constructors.
/// - `Err(TsTypeSkip)` when a type argument is unsupported.
///
/// Transformation:
/// - Special-cases source-known JS wrappers such as `Promise` and `Array`, then
///   preserves other generic constructors with Terlan bracket arguments.
fn map_ts_generic_to_terlan(name: &str, args: &[TsTypeRef]) -> Result<String, TsTypeSkip> {
    let mapped_args = args
        .iter()
        .map(map_ts_type_inner)
        .collect::<Result<Vec<_>, _>>()?;
    let terlan_name = match name {
        "Array" | "ReadonlyArray" => "std.js.Array",
        "Promise" => "std.js.Promise",
        other => other,
    };

    Ok(format!("{terlan_name}[{}]", mapped_args.join(", ")))
}

/// Maps an anonymous TypeScript object shape into a Terlan named tuple type.
///
/// Inputs:
/// - `fields`: neutral record fields in source order.
/// - `preserve_keys`: the declaration graph has checked exact JavaScript keys.
///
/// Output:
/// - `Ok(String)` with Terlan `{name: Type}` syntax.
/// - `Err(TsTypeSkip)` when any field type is unsupported.
///
/// Transformation:
/// - Treats optional fields as `Option[T]` by adding `undefined` to the field
///   type before mapping.
fn map_ts_record_to_terlan(
    fields: &[TsRecordField],
    preserve_keys: bool,
) -> Result<String, TsTypeSkip> {
    let mut mapped = Vec::new();
    for field in fields {
        if field.private_symbol {
            return Err(TsTypeSkip {
                reason: "ts_bindgen.unsupported_property_key",
                source: "symbol keys require declaration graph projection".into(),
            });
        }
        let key = if preserve_keys {
            std::borrow::Cow::Borrowed(field.name.as_str())
        } else {
            std::borrow::Cow::Owned(source_name_to_terlan_identifier(&field.name))
        };
        let value = map_ts_record_field(field)?;
        let value = if field.readonly {
            format!(
                "{}[{value}]",
                crate::support::js_binding_registry::RECORD_READONLY_FIELD
            )
        } else {
            value
        };
        mapped.push(format!("{key}: {value}"));
    }
    Ok(format!("{{{}}}", mapped.join(", ")))
}

fn map_ts_record_field(field: &TsRecordField) -> Result<String, TsTypeSkip> {
    if !field.optional {
        return map_ts_type_inner(&field.ty);
    }
    let arms = match &field.ty {
        TsTypeRef::Union(arms) => arms.as_slice(),
        ty => std::slice::from_ref(ty),
    };
    if arms.iter().all(|arm| {
        matches!(
            arm,
            TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never
        )
    }) {
        let value = map_ts_type_inner(&field.ty)?;
        return Ok(format!("Option[{value}]"));
    }
    let optional = arms
        .iter()
        .cloned()
        .chain(std::iter::once(TsTypeRef::Undefined));
    map_ts_union_to_terlan(&optional.collect::<Vec<_>>())
}

/// Maps optional, nullable, and conservative TypeScript unions.
///
/// Inputs:
/// - `items`: union members in source order.
///
/// Output:
/// - `Ok(String)` for nullable single-type unions, nullable simple unions, and
///   non-null simple unions.
/// - `Err(TsTypeSkip)` when any member is complex or unsupported.
///
/// Transformation:
/// - Keeps nullish-only domains as raw JavaScript values. Wraps a simple
///   value union with nullish alternatives in `Option[...]`.
fn map_ts_union_to_terlan(items: &[TsTypeRef]) -> Result<String, TsTypeSkip> {
    let mut nullish = Vec::new();
    let mut mapped = Vec::new();

    for item in items {
        match item {
            TsTypeRef::Null | TsTypeRef::Undefined => {
                nullish.push(map_ts_type_inner(item)?);
            }
            TsTypeRef::Never => {}
            TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } => {
                mapped.push(format!("({})", map_ts_type_inner(item)?));
            }
            other if is_simple_union_member(other) => mapped.push(map_ts_type_inner(other)?),
            other => return Err(skip_type("ts_bindgen.complex_union", other)),
        }
    }

    mapped.sort();
    mapped.dedup();

    if mapped.is_empty() {
        if !nullish.is_empty() {
            nullish.sort();
            nullish.dedup();
            return Ok(nullish.join(" | "));
        }
        if items.contains(&TsTypeRef::Never) {
            return Ok("Never".into());
        }
        return Err(skip_type(
            "ts_bindgen.nullish_without_value_type",
            &TsTypeRef::Union(items.to_vec()),
        ));
    }

    let inner = mapped.join(" | ");

    if !nullish.is_empty() {
        Ok(format!("Option[{inner}]"))
    } else {
        Ok(inner)
    }
}

/// Returns whether a TypeScript type is safe inside a simple union.
///
/// Inputs:
/// - `ty`: neutral TypeScript type reference.
///
/// Output:
/// - `true` for primitive, named, literal, generic, and array members whose
///   nested types are also simple.
///
/// Transformation:
/// - Defines the conservative union subset admitted before the broader DOM
///   type mapper exists.
fn is_simple_union_member(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Never
        | TsTypeRef::Null
        | TsTypeRef::Undefined
        | TsTypeRef::Primitive(_)
        | TsTypeRef::Named(_)
        | TsTypeRef::BrandedPrimitive { .. }
        | TsTypeRef::HostRecord(_)
        | TsTypeRef::Callback { .. }
        | TsTypeRef::ReceiverCallback { .. }
        | TsTypeRef::MethodCallback { .. }
        | TsTypeRef::StringLiteral(_)
        | TsTypeRef::NumberLiteral(_)
        | TsTypeRef::BooleanLiteral(_) => true,
        TsTypeRef::Array(item) => match item.as_ref() {
            TsTypeRef::Union(items) => items.iter().all(is_simple_union_member),
            other => is_simple_union_member(other),
        },
        TsTypeRef::Generic { args, .. } => args.iter().all(|argument| match argument {
            TsTypeRef::Union(items) => items.iter().all(is_simple_union_member),
            other => is_simple_union_member(other),
        }),
        TsTypeRef::Intersection(parts) => map_ts_intersection_to_terlan(ty, parts).is_ok(),
        TsTypeRef::Union(_)
        | TsTypeRef::KeyOf(_)
        | TsTypeRef::StringKeys(_)
        | TsTypeRef::KeyPaths { .. }
        | TsTypeRef::UnionFilter { .. }
        | TsTypeRef::Indexed { .. }
        | TsTypeRef::Pick { .. }
        | TsTypeRef::Omit { .. }
        | TsTypeRef::MappedRecord { .. }
        | TsTypeRef::KeyedRecord { .. }
        | TsTypeRef::Partial(_)
        | TsTypeRef::Awaited(_)
        | TsTypeRef::NonNullable(_)
        | TsTypeRef::NoInfer(_)
        | TsTypeRef::ReturnType(_)
        | TsTypeRef::MethodQuery { .. }
        | TsTypeRef::ImportType { .. }
        | TsTypeRef::ValueQuery(_)
        | TsTypeRef::StringRecord(_)
        | TsTypeRef::ReadonlyArray(_)
        | TsTypeRef::TemplateLiteral { .. }
        | TsTypeRef::InferString(_)
        | TsTypeRef::Infer { .. }
        | TsTypeRef::Record(_)
        | TsTypeRef::ProjectedRecord(_)
        | TsTypeRef::Tuple(_)
        | TsTypeRef::ReadonlyTuple(_)
        | TsTypeRef::RestCallback { .. }
        | TsTypeRef::PredicateCallback { .. }
        | TsTypeRef::CallableBound
        | TsTypeRef::ObjectBound
        | TsTypeRef::JsonParseResult
        | TsTypeRef::Conditional(_)
        | TsTypeRef::ConstructorType
        | TsTypeRef::Constructor(_)
        | TsTypeRef::ConstructorUtility(..)
        | TsTypeRef::Deferred { .. }
        | TsTypeRef::UnresolvedGenericArguments(_)
        | TsTypeRef::Object
        | TsTypeRef::Any
        | TsTypeRef::Unknown => false,
        #[cfg(test)]
        TsTypeRef::OverloadSet(_) => false,
    }
}

/// Builds one stable TypeScript mapping skip diagnostic.
///
/// Inputs:
/// - `reason`: stable manifest reason code.
/// - `ty`: source type shape that could not be mapped.
///
/// Output:
/// - `TsTypeSkip` containing reason and debug source label.
///
/// Transformation:
/// - Converts mapper failures into deterministic manifest entries without
///   requiring the caller to inspect enum internals.
fn skip_type(reason: &'static str, ty: &TsTypeRef) -> TsTypeSkip {
    TsTypeSkip {
        reason,
        source: format!("{ty:?}"),
    }
}
