//! Callable and conformance templates used during monomorphization.

use super::super::application::mutable_receivers::{receiver_target, ReceiverTarget};
use super::*;
use crate::support::js_binding_registry::{
    self, RecordFieldBound, RecordKeys, TypeScriptValueShape,
};

mod bound_dispatch;
mod bound_refinement;
mod callables;
pub(super) use callables::callable_templates;
mod constructor_parameters;
mod nominal_types;
use crate::support::record_property_projection::{
    conditional_property_types, indexed_types, indexed_write_type, infer_property,
    required_property_types, ProjectionField, ProjectionType,
};
pub(super) use bound_refinement::binding_type;
use bound_refinement::canonical_binding_types;

/// Every callable candidate grouped by its qualified name and arity.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct CallableTemplates {
    pub(super) preserve_calls: bool,
    pub(in crate::compiler::native_ir) functions: callables::Callables,
    receivers: super::super::application::mutable_receivers::ReceiverTargets,
    conformances: HashMap<String, Vec<nominal_parameters::GenericConformance>>,
    nominal_types: HashMap<String, NominalTypeTemplate>,
}

#[derive(Clone)]
struct NominalTypeTemplate {
    module: String,
    params: Vec<String>,
    body: CoreType,
    transparent: bool,
}

impl CallableTemplates {
    /// Starts a callable catalog with the application's shared receiver index.
    pub(in crate::compiler::native_ir) fn new(cores: &[CoreModule]) -> Self {
        Self::declarations(cores).with_dispatch(cores)
    }

    /// Open inputs need field declarations before callable signatures settle.
    pub(in crate::compiler::native_ir) fn declarations(cores: &[CoreModule]) -> Self {
        Self {
            nominal_types: nominal_types::nominal_type_templates(cores),
            ..Self::default()
        }
    }

    pub(super) fn with_dispatch(mut self, cores: &[CoreModule]) -> Self {
        self.receivers = super::super::application::mutable_receivers::receiver_targets(cores);
        self.conformances = collect_conformances(cores);
        self
    }

    pub(super) fn receiver_callable(
        &self,
        method: &str,
        arity: usize,
        receiver: &CoreType,
        caller: &str,
    ) -> Option<String> {
        super::super::application::mutable_receivers::receiver_callable(
            &self.receivers,
            method,
            arity,
            receiver,
            caller,
        )
    }

    pub(super) fn select_receiver(
        &self,
        method: &str,
        arity: usize,
        receiver: &CoreType,
        caller: &str,
    ) -> Option<&ReceiverTarget> {
        receiver_target(method, arity, receiver, caller, &self.receivers)
    }

    /// Specialize the preserved declaration, sharing selection with the
    /// callable fallback when argument inference is still needed.
    pub(super) fn receiver_result(
        &self,
        target: &ReceiverTarget,
        method: &str,
        arity: usize,
        receiver: &CoreType,
        caller: &str,
    ) -> Option<CoreType> {
        let (expected, expected_storage, result, generics) = target.signature()?;
        if generics.is_empty() {
            return Some(result.clone());
        }
        let receiver = self.nominal_inferred_type(receiver.clone(), caller);
        let substitution =
            unify_with_storage(expected, &receiver, generics, &HashMap::new(), || {
                expected_storage
                    .cloned()
                    .unwrap_or_else(|| self.pattern_type(expected, caller))
            })
            .ok()?;
        let specialized = substitute(result, generics, &substitution);
        if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
            eprintln!(
                "[native-aot receiver-result] module={caller} method={method}/{arity} receiver={} expected={} generics={generics:?} substitution={substitution:?} result={}",
                receiver.contract_text(),
                expected.contract_text(),
                specialized.contract_text(),
            );
        }
        Some(specialized)
    }
}

/// Prefer the nominal signature. A checked value may instead expose its
/// storage, so retry with a different layout from the original bindings.
pub(super) fn unify_with_storage(
    expected: &CoreType,
    actual: &CoreType,
    parameters: &[String],
    bindings: &HashMap<String, CoreType>,
    storage: impl FnOnce() -> CoreType,
) -> Result<HashMap<String, CoreType>, String> {
    let mut trial = bindings.clone();
    let direct = unify(expected, actual, parameters, &mut trial);
    if direct.is_err() || contains_unbound_parameter(expected, parameters, &trial) {
        let expanded = storage();
        if expanded != *expected {
            trial.clone_from(bindings);
            unify(&expanded, actual, parameters, &mut trial)?;
            return Ok(trial);
        }
    }
    direct?;
    Ok(trial)
}

/// Carries checked indexed-type evidence into type-directed Core lowering.
pub(in crate::compiler::native_ir) fn refine_record_field_bound(
    bound: &CoreType,
    generics: &[String],
    substitution: &mut HashMap<String, CoreType>,
    field_type: impl Fn(&CoreType, &str, RecordFieldBound) -> Option<CoreType>,
) {
    let CoreType::Apply { constructor, args } = bound else {
        return;
    };
    let Some(kind) = RecordFieldBound::from_canonical_name(constructor) else {
        return;
    };
    let [shape, key, CoreType::Named(value)] = args.as_slice() else {
        return;
    };
    if !generics.contains(value) || substitution.contains_key(value) {
        return;
    }
    let shape = substitute(shape, generics, substitution);
    let key = substitute(key, generics, substitution);
    if !contains_generic_parameter(&shape, generics) && !contains_generic_parameter(&key, generics)
    {
        let field = if kind == RecordFieldBound::Conditional {
            conditional_record_field_type(&shape, &key, &field_type)
        } else {
            indexed_field_type(&shape, &key, &|shape, key| field_type(shape, key, kind))
        };
        let field = field.or_else(|| {
            let CoreType::AtomLiteral(key) = &key else {
                return None;
            };
            if kind == RecordFieldBound::RecordProperty
                && !matches!(shape, CoreType::Union(_))
                && matches!(core_record_keys(&shape), Some(RecordKeys::Finite(keys)) if !keys.contains(key))
            {
                return Some(CoreType::Apply {
                    constructor: "std.js.Record.Record".into(),
                    args: vec![CoreType::Never],
                });
            }
            None
        });
        if let Some(ty) = field {
            let ty = match kind {
                RecordFieldBound::Required | RecordFieldBound::Conditional => ty,
                RecordFieldBound::Property | RecordFieldBound::RecordProperty => {
                    present_property_type(ty)
                }
                RecordFieldBound::KeyDependent => {
                    let Some(keys) = core_record_keys(&ty) else {
                        return;
                    };
                    if keys.is_empty() {
                        let mut variants = match ty {
                            CoreType::Union(variants) => variants,
                            value => vec![value],
                        };
                        variants.push(CoreType::Named("std.js.Undefined.Undefined".into()));
                        CoreType::Union(variants)
                    } else {
                        ty
                    }
                }
            };
            substitution.insert(value.clone(), ty);
        }
    }
}

fn conditional_record_field_type(
    shape: &CoreType,
    key: &CoreType,
    field_type: &impl Fn(&CoreType, &str, RecordFieldBound) -> Option<CoreType>,
) -> Option<CoreType> {
    use crate::terlan_typeck::CoreTupleTypeElem::Type;
    let CoreType::Tuple(keys) = key else {
        return None;
    };
    let [Type(CoreType::AtomLiteral(property)), required @ ..] = keys.as_slice() else {
        return None;
    };
    let required = required
        .iter()
        .map(|key| match key {
            Type(CoreType::AtomLiteral(name)) => Some(name.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let mut pending = conditional_property_types(
        shape,
        property,
        &required,
        projection_type,
        |arm, key| {
            if let Some(property) = projection_field(arm, Some(key)) {
                if !matches!(property, ProjectionField::Named { .. })
                    && !crate::commands::bind::type_projection::object_excludes_field(key)
                {
                    return None;
                }
                return Some(property);
            }
            if matches!(arm, CoreType::Named(name) if matches!(name.as_str(),
            "std.js.Unknown" | "std.js.Unknown.Unknown"
                | "std.js.Null" | "std.js.Null.Null"
                | "std.js.Undefined" | "std.js.Undefined.Undefined"))
                || matches!(arm, CoreType::Bool)
                    && crate::commands::bind::type_projection::boolean_excludes_field(key)
            {
                return Some(ProjectionField::Missing);
            }
            if let Some(value) = field_type(arm, key, RecordFieldBound::Required) {
                return Some(ProjectionField::Named {
                    value,
                    required: true,
                });
            }
            (crate::commands::bind::type_projection::object_excludes_field(key)
            && matches!(core_record_keys(arm), Some(RecordKeys::Finite(keys)) if !keys.contains(key)))
            .then_some(ProjectionField::Missing)
        },
    )?;
    if pending.is_empty() {
        return Some(CoreType::Named("std.js.Unknown.Unknown".into()));
    }
    let mut values = Vec::new();
    while let Some(value) = pending.pop() {
        match value {
            CoreType::Union(arms) => pending.extend(arms),
            CoreType::Never => {}
            value => values.push(value),
        }
    }
    Some(indexed_union(values.into_iter().map(Some)).unwrap_or(CoreType::Never))
}

fn core_record_keys(ty: &CoreType) -> Option<RecordKeys> {
    match ty {
        CoreType::Map(fields) => Some(RecordKeys::Finite(
            fields
                .iter()
                .map(|field| serde_json::from_str(&field.key).unwrap_or_else(|_| field.key.clone()))
                .collect(),
        )),
        CoreType::Struct { fields, .. } => Some(RecordKeys::Finite(
            fields
                .iter()
                .filter(|field| !field.is_private)
                .map(|field| field.name.clone())
                .collect(),
        )),
        CoreType::Apply { constructor, args }
            if matches!(
                constructor.as_str(),
                "std.js.Record" | "std.js.Record.Record"
            ) && args.len() == 1 =>
        {
            Some(RecordKeys::All)
        }
        CoreType::Named(name)
            if matches!(name.as_str(), "std.js.Object" | "std.js.Object.Object") =>
        {
            Some(RecordKeys::Finite(Default::default()))
        }
        CoreType::Named(name) => {
            let (owner, leaf) = name.rsplit_once('.')?;
            let path = crate::terlan_hir::public_type_path(owner, leaf);
            js_binding_registry::typescript_record_key_domain(&path)
        }
        CoreType::Union(arms) => {
            let (first, rest) = arms.split_first()?;
            let mut keys = core_record_keys(first)?;
            for arm in rest {
                keys.intersect(core_record_keys(arm)?);
            }
            Some(keys)
        }
        _ => None,
    }
}

fn indexed_field_type(
    shape: &CoreType,
    key: &CoreType,
    field_type: &impl Fn(&CoreType, &str) -> Option<CoreType>,
) -> Option<CoreType> {
    if let CoreType::Union(keys) = key {
        return indexed_union(
            keys.iter()
                .map(|key| indexed_field_type(shape, key, field_type)),
        );
    }
    if let CoreType::Union(shapes) = shape {
        return indexed_union(
            shapes
                .iter()
                .map(|shape| indexed_field_type(shape, key, field_type)),
        );
    }
    if let CoreType::Apply { constructor, args } = shape {
        if matches!(
            constructor.as_str(),
            "std.js.Record" | "std.js.Record.Record"
        ) {
            if let [value] = args.as_slice() {
                return Some(value.clone());
            }
        }
    }
    if let CoreType::AtomLiteral(key) = key {
        return field_type(shape, key);
    }
    if let Some(key) = key.js_string_literal() {
        return field_type(shape, key);
    }
    let CoreType::Named(key) = key else {
        return None;
    };
    let (owner, leaf) = key.rsplit_once('.')?;
    let path = crate::terlan_hir::public_type_path(owner, leaf);
    let keys = js_binding_registry::string_literal_domain(&path)?;
    indexed_union(keys.iter().map(|key| field_type(shape, key)))
}

pub(in crate::compiler::native_ir) fn declared_record_field_type(
    shape: &CoreType,
    key: &str,
    kind: RecordFieldBound,
) -> Option<CoreType> {
    let CoreType::Named(name) = shape else {
        return None;
    };
    let (owner, leaf) = name.rsplit_once('.')?;
    let path = crate::terlan_hir::public_type_path(owner, leaf);
    let field = js_binding_registry::typescript_record_shape(&path)?
        .iter()
        .find(|field| (!kind.requires_presence() || field.required) && field.key == key)?;
    declared_value_type(&field.value)
}

pub(in crate::compiler::native_ir) fn declared_value_type(
    value: &TypeScriptValueShape,
) -> Option<CoreType> {
    match value {
        TypeScriptValueShape::Type(text) => binding_type(text),
        TypeScriptValueShape::Application {
            constructor,
            arguments,
        } => Some(canonical_binding_types(CoreType::Apply {
            constructor: constructor.clone(),
            args: arguments
                .iter()
                .map(declared_value_type)
                .collect::<Option<_>>()?,
        })),
        TypeScriptValueShape::Function { parameters, result } => Some(CoreType::Arrow {
            params: parameters
                .iter()
                .map(declared_value_type)
                .collect::<Option<_>>()?,
            return_type: Box::new(declared_value_type(result)?),
        }),
        TypeScriptValueShape::Record(fields) => fields
            .iter()
            .map(|field| {
                Some(crate::terlan_typeck::CoreMapTypeField {
                    key: field.key.clone(),
                    operator: if field.required { ":" } else { "?:" }.into(),
                    readonly: field.readonly,
                    value: declared_value_type(&field.value)?,
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(CoreType::Map),
        TypeScriptValueShape::Dictionary(value) => Some(CoreType::Apply {
            constructor: "std.js.Record.Record".into(),
            args: vec![declared_value_type(value)?],
        }),
        TypeScriptValueShape::ReadonlyDictionary(value) => Some(CoreType::Apply {
            constructor: "std.js.ReadonlyRecord.ReadonlyRecord".into(),
            args: vec![declared_value_type(value)?],
        }),
        TypeScriptValueShape::Union(variants) => {
            indexed_union(variants.iter().map(declared_value_type))
        }
    }
}

pub(in crate::compiler::native_ir) fn record_property_at(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [shape, key, CoreType::AtomLiteral(property)] = arguments else {
        return None;
    };
    let inferred = infer_property(shape, key, property, projection_type, projection_field)?;
    if inferred.is_empty() {
        return Some(CoreType::Apply {
            constructor: "std.js.Record.Record".into(),
            args: vec![CoreType::Never],
        });
    }
    indexed_union(inferred.into_iter().map(Some))
}

pub(in crate::compiler::native_ir) fn record_index(arguments: &[CoreType]) -> Option<CoreType> {
    record_index_with(arguments, projection_field)
}

pub(in crate::compiler::native_ir) fn record_read_index(
    arguments: &[CoreType],
) -> Option<CoreType> {
    record_index_with(arguments, |shape, key| {
        projection_field(shape, key).map(ProjectionField::for_read)
    })
}

fn record_write_index(arguments: &[CoreType]) -> Option<CoreType> {
    let [shape, key] = arguments else {
        return None;
    };
    indexed_write_type(
        shape,
        key,
        projection_type,
        |shape, key| field_for_access(shape, key, true),
        |left, right| CoreType::Apply {
            constructor: "std.js.Intersection.Intersection".into(),
            args: vec![left, right],
        },
    )
}

type ComputedTypeProjection = fn(&[CoreType]) -> Option<CoreType>;

pub(in crate::compiler::native_ir) fn computed_type_projection(
    constructor: &str,
) -> Option<ComputedTypeProjection> {
    use js_binding_registry::{
        CONSTRUCTOR_ARGUMENTS, CONSTRUCTOR_RESULT, FROM_CONSTRUCTOR, MAP_CONSTRUCTOR_INSTANCE,
        RECORD_INDEX, RECORD_INFER_REQUIRED, RECORD_KEY_OF, RECORD_PROPERTY_AT, RECORD_READ_INDEX,
        RECORD_WRITE_INDEX, TYPESCRIPT_EVALUATE,
    };

    Some(match constructor {
        RECORD_PROPERTY_AT => record_property_at,
        RECORD_INDEX => record_index,
        RECORD_READ_INDEX => record_read_index,
        RECORD_WRITE_INDEX => record_write_index,
        RECORD_INFER_REQUIRED => record_infer_required,
        RECORD_KEY_OF => record_key_of,
        FROM_CONSTRUCTOR => constructor_factory,
        MAP_CONSTRUCTOR_INSTANCE => map_constructor_instance,
        CONSTRUCTOR_ARGUMENTS => constructor_arguments,
        CONSTRUCTOR_RESULT => constructor_result,
        TYPESCRIPT_EVALUATE => |args| {
            crate::commands::bind::type_projection::evaluate_core(args)
                .as_ref()
                .and_then(declared_value_type)
        },
        _ => return None,
    })
}

fn record_index_with(
    arguments: &[CoreType],
    lookup: impl Fn(&CoreType, Option<&str>) -> Option<ProjectionField<CoreType>>,
) -> Option<CoreType> {
    let [shape, key] = arguments else {
        return None;
    };
    record_index_key_with(shape, key, lookup)
}

pub(in crate::compiler::native_ir) fn record_index_key_with(
    shape: &CoreType,
    key: &CoreType,
    lookup: impl Fn(&CoreType, Option<&str>) -> Option<ProjectionField<CoreType>>,
) -> Option<CoreType> {
    let mut values = Vec::new();
    for (value, required) in indexed_types(shape, key, projection_type, lookup)? {
        values.push(value);
        if !required {
            values.push(CoreType::Named("std.js.Undefined.Undefined".into()));
        }
    }
    values.retain(|value| *value != CoreType::Never);
    Some(indexed_union(values.into_iter().map(Some)).unwrap_or(CoreType::Never))
}

pub(in crate::compiler::native_ir) fn record_key_of(arguments: &[CoreType]) -> Option<CoreType> {
    let [shape] = arguments else {
        return None;
    };
    if *shape == CoreType::Never {
        return Some(CoreType::Union(vec![
            CoreType::String,
            CoreType::Named("std.js.Number.JsNumber".into()),
            CoreType::Named("std.js.Symbol.Symbol".into()),
        ]));
    }
    Some(match core_record_keys(shape)? {
        RecordKeys::All => CoreType::String,
        RecordKeys::Finite(keys) => {
            indexed_union(keys.into_iter().map(|key| Some(CoreType::AtomLiteral(key))))
                .unwrap_or(CoreType::Never)
        }
    })
}

pub(in crate::compiler::native_ir) fn record_infer_required(
    arguments: &[CoreType],
) -> Option<CoreType> {
    let [shape, CoreType::AtomLiteral(property)] = arguments else {
        return None;
    };
    if *shape == CoreType::Never {
        return Some(CoreType::Named("std.js.Unknown.Unknown".into()));
    }
    let mut values = required_property_types(shape, property, projection_type, projection_field)?;
    values.retain(|value| *value != CoreType::Never);
    Some(indexed_union(values.into_iter().map(Some)).unwrap_or(CoreType::Never))
}

pub(in crate::compiler::native_ir) fn projection_type(
    ty: &CoreType,
) -> ProjectionType<'_, CoreType> {
    match ty {
        CoreType::AtomLiteral(key) => ProjectionType::LiteralKey(key),
        CoreType::String => ProjectionType::String,
        CoreType::Union(arms) => ProjectionType::Union(arms),
        CoreType::Never => ProjectionType::Never,
        CoreType::Bool
        | CoreType::Int
        | CoreType::IntLiteral(_)
        | CoreType::Float
        | CoreType::Number
        | CoreType::List(_)
        | CoreType::Tuple(_)
        | CoreType::Struct { .. }
        | CoreType::Map(_)
        | CoreType::Arrow { .. } => ProjectionType::NonNullish,
        CoreType::Named(name) => match name.as_str() {
            "std.js.Undefined" | "std.js.Undefined.Undefined" => ProjectionType::Undefined,
            "std.js.Null" | "std.js.Null.Null" => ProjectionType::Null,
            "std.js.Unknown" | "std.js.Unknown.Unknown" => ProjectionType::Unknown,
            _ if js_binding_registry::is_declared_non_nullish_type(name) => {
                ProjectionType::NonNullish
            }
            _ => ProjectionType::Other,
        },
        CoreType::Apply { constructor, .. }
            if js_binding_registry::is_declared_non_nullish_type(constructor) =>
        {
            ProjectionType::NonNullish
        }
        _ => ProjectionType::Other,
    }
}

pub(in crate::compiler::native_ir) fn projection_field(
    shape: &CoreType,
    key: Option<&str>,
) -> Option<ProjectionField<CoreType>> {
    field_for_access(shape, key, false)
}

fn field_for_access(
    shape: &CoreType,
    key: Option<&str>,
    write: bool,
) -> Option<ProjectionField<CoreType>> {
    match shape {
        CoreType::Map(fields) => Some(
            match fields.iter().find(|field| {
                key.is_some_and(|key| js_binding_registry::record_key_matches(&field.key, key))
            }) {
                Some(field) if write && field.readonly => return None,
                Some(field) => ProjectionField::Named {
                    value: field.value.clone(),
                    required: field.operator == ":",
                },
                None if fields.is_empty() => ProjectionField::EmptyRecord,
                None => ProjectionField::Missing,
            },
        ),
        CoreType::Apply { constructor, args }
            if matches!(
                constructor.as_str(),
                "std.js.Record"
                    | "std.js.Record.Record"
                    | "std.js.ReadonlyRecord"
                    | "std.js.ReadonlyRecord.ReadonlyRecord"
            ) =>
        {
            if write
                && matches!(
                    constructor.as_str(),
                    "std.js.ReadonlyRecord" | "std.js.ReadonlyRecord.ReadonlyRecord"
                )
            {
                return None;
            }
            let [value] = args.as_slice() else {
                return None;
            };
            Some(ProjectionField::Index(value.clone()))
        }
        CoreType::Named(name) => {
            let (owner, leaf) = name.rsplit_once('.')?;
            let path = crate::terlan_hir::public_type_path(owner, leaf);
            if let Some(dictionary) = js_binding_registry::typescript_dictionary_shape(&path) {
                let (value, readonly) = dictionary.dictionary_element()?;
                return if !write || !readonly {
                    Some(ProjectionField::Index(declared_value_type(value)?))
                } else {
                    None
                };
            }
            let shape = js_binding_registry::typescript_record_shape(&path)?;
            Some(
                match shape.iter().find(|field| Some(field.key.as_str()) == key) {
                    Some(field) if write && field.readonly => return None,
                    Some(field) => ProjectionField::Named {
                        value: declared_value_type(&field.value)?,
                        required: field.required,
                    },
                    None if shape.is_empty() => ProjectionField::EmptyRecord,
                    None => ProjectionField::Missing,
                },
            )
        }
        _ => None,
    }
}

fn present_property_type(value: CoreType) -> CoreType {
    match value {
        CoreType::Named(name)
            if matches!(
                name.as_str(),
                "std.js.Undefined" | "std.js.Undefined.Undefined"
            ) =>
        {
            CoreType::Never
        }
        CoreType::Union(values) => indexed_union(
            values
                .into_iter()
                .map(present_property_type)
                .filter(|value| *value != CoreType::Never)
                .map(Some),
        )
        .unwrap_or(CoreType::Never),
        value => value,
    }
}

pub(in crate::compiler::native_ir) fn indexed_union(
    types: impl Iterator<Item = Option<CoreType>>,
) -> Option<CoreType> {
    let mut variants = Vec::new();
    for ty in types {
        let ty = ty?;
        if !variants.contains(&ty) {
            variants.push(ty);
        }
    }
    match variants.as_slice() {
        [] => None,
        [ty] => Some(ty.clone()),
        _ => Some(CoreType::Union(variants)),
    }
}

pub(in crate::compiler::native_ir) fn record_key_parameter(
    template: &CoreFunction,
    parameter: &CoreType,
) -> bool {
    template.generic_bounds.iter().any(|bound| {
        matches!(bound, CoreType::Apply { constructor, args }
            if matches!(constructor.as_str(),
                js_binding_registry::RECORD_STRING_KEY_BOUND | js_binding_registry::RECORD_WRITABLE_KEY_BOUND)
                && matches!(args.as_slice(), [_, key] if key == parameter))
    })
}

pub(in crate::compiler::native_ir) fn record_key_literal(expr: &CoreExpr) -> Option<CoreType> {
    let CoreExpr::Binary(text) = expr else {
        return None;
    };
    serde_json::from_str::<String>(text)
        .ok()
        .map(CoreType::AtomLiteral)
}

#[cfg(test)]
#[path = "templates_test.rs"]
mod tests;
