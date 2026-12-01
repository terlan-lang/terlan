//! Callable and conformance templates used during monomorphization.

use super::*;
use crate::support::js_binding_registry::{
    self, RecordFieldBound, RecordKeys, TypeScriptValueShape,
};
use crate::support::record_property_projection::{
    conditional_property_types, indexed_types, indexed_write_type, infer_property,
    required_property_types, ProjectionField, ProjectionType,
};

/// Every callable candidate grouped by its qualified name and arity.
#[derive(Default)]
pub(in crate::compiler::native_ir) struct CallableTemplates {
    pub(in crate::compiler::native_ir) functions: BTreeMap<(String, usize), Vec<CoreFunction>>,
    receivers: super::super::application::mutable_receivers::ReceiverTargets,
    conformances: HashMap<String, Vec<nominal_parameters::GenericConformance>>,
    nominal_types: HashMap<String, NominalTypeTemplate>,
}

#[derive(Clone)]
struct NominalTypeTemplate {
    params: Vec<String>,
    body: CoreType,
    transparent: bool,
}

impl CallableTemplates {
    /// Starts a callable catalog with the application's shared receiver index.
    pub(in crate::compiler::native_ir) fn new(cores: &[CoreModule]) -> Self {
        Self {
            functions: BTreeMap::new(),
            receivers: super::super::application::mutable_receivers::receiver_targets(cores),
            conformances: collect_conformances(cores),
            nominal_types: nominal_type_templates(cores),
        }
    }

    /// Expands transparent nominal applications for checked pattern binding.
    pub(super) fn pattern_type(&self, ty: &CoreType, module: &str) -> CoreType {
        self.pattern_type_inner(ty, module, &mut HashSet::new())
    }

    /// Restores a generic struct constructor's nominal result after checked
    /// transparent-layout expansion. Native specialization needs the applied
    /// type arguments for later receiver and trait dispatch; the expanded
    /// fields remain available through `nominal_types` when layout is needed.
    pub(super) fn nominal_constructor_result(
        &self,
        constructor: &str,
        inferred: CoreType,
        module: &str,
    ) -> CoreType {
        if matches!(inferred, CoreType::Apply { .. }) {
            return inferred;
        }
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let Some(template) = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))
            .filter(|template| {
                !template.params.is_empty() && matches!(template.body, CoreType::Struct { .. })
            })
        else {
            return inferred;
        };
        let (
            CoreType::Struct {
                fields: declared, ..
            },
            CoreType::Struct { fields: actual, .. },
        ) = (&template.body, &inferred)
        else {
            return inferred;
        };
        if declared.len() != actual.len() {
            return inferred;
        }
        let mut values = HashMap::new();
        for field in declared {
            let Some(actual) = actual.iter().find(|candidate| candidate.name == field.name) else {
                return inferred;
            };
            if super::generic_unification::unify(
                &field.ty,
                &actual.ty,
                &template.params,
                &mut values,
            )
            .is_err()
            {
                return inferred;
            }
        }
        let Some(args) = template
            .params
            .iter()
            .map(|parameter| values.get(parameter).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            return inferred;
        };
        CoreType::Apply {
            constructor: identity.to_string(),
            args,
        }
    }

    /// Restores an expanded generic nominal value before callable unification.
    pub(super) fn nominal_inferred_type(&self, inferred: CoreType, module: &str) -> CoreType {
        match inferred {
            CoreType::Struct { ref name, .. } => {
                let constructor = name.clone();
                let restored =
                    self.nominal_constructor_result(&constructor, inferred.clone(), module);
                if restored != inferred {
                    restored
                } else {
                    inferred
                }
            }
            CoreType::Apply { constructor, args } => CoreType::Apply {
                constructor,
                args: args
                    .into_iter()
                    .map(|arg| self.nominal_inferred_type(arg, module))
                    .collect(),
            },
            CoreType::List(element) => {
                CoreType::List(Box::new(self.nominal_inferred_type(*element, module)))
            }
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .into_iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(self.nominal_inferred_type(ty, module))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name,
                            ty: self.nominal_inferred_type(ty, module),
                        },
                    })
                    .collect(),
            ),
            CoreType::Union(arms) => CoreType::Union(
                arms.into_iter()
                    .map(|arm| self.nominal_inferred_type(arm, module))
                    .collect(),
            ),
            other => other,
        }
    }

    fn pattern_type_inner(
        &self,
        ty: &CoreType,
        module: &str,
        active: &mut HashSet<String>,
    ) -> CoreType {
        let nominal = match ty {
            CoreType::Named(name) => Some((name.as_str(), &[][..])),
            CoreType::Apply { constructor, args } => Some((constructor.as_str(), args.as_slice())),
            _ => None,
        };
        if let Some((constructor, args)) = nominal {
            let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
            let identity = qualified.as_deref().unwrap_or(constructor);
            if let Some(template) = self
                .nominal_types
                .get(identity)
                .or_else(|| self.nominal_types.get(constructor))
                .filter(|template| template.transparent && template.params.len() == args.len())
            {
                if active.insert(identity.to_string()) {
                    let values = template
                        .params
                        .iter()
                        .cloned()
                        .zip(args.iter().cloned())
                        .collect();
                    let body = substitute(&template.body, &template.params, &values);
                    let expanded = self.pattern_type_inner(&body, module, active);
                    active.remove(identity);
                    return expanded;
                }
            }
        }
        match ty {
            CoreType::Apply { constructor, args } => CoreType::Apply {
                constructor: constructor.clone(),
                args: args
                    .iter()
                    .map(|arg| self.pattern_type_inner(arg, module, active))
                    .collect(),
            },
            CoreType::List(element) => {
                CoreType::List(Box::new(self.pattern_type_inner(element, module, active)))
            }
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(self.pattern_type_inner(ty, module, active))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name: name.clone(),
                            ty: self.pattern_type_inner(ty, module, active),
                        },
                    })
                    .collect(),
            ),
            CoreType::Union(items) => CoreType::Union(
                items
                    .iter()
                    .map(|item| self.pattern_type_inner(item, module, active))
                    .collect(),
            ),
            _ => ty.clone(),
        }
    }

    /// Projects one checked field through a nominal generic application.
    pub(super) fn field_type(&self, ty: &CoreType, field: &str, module: &str) -> Option<CoreType> {
        self.field_type_inner(ty, field, module, &mut HashSet::new())
    }

    fn field_type_inner(
        &self,
        ty: &CoreType,
        field: &str,
        module: &str,
        active: &mut HashSet<String>,
    ) -> Option<CoreType> {
        if let Some(field_type) = structural_field_type(ty, field) {
            return Some(field_type.clone());
        }
        let (constructor, args) = match ty {
            CoreType::Named(name) => (name.as_str(), &[][..]),
            CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
            _ => return None,
        };
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let declaration = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))?;
        if declaration.params.len() != args.len() || !active.insert(identity.to_string()) {
            return None;
        }
        let values = declaration
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let body = substitute(&declaration.body, &declaration.params, &values);
        let projected = self.field_type_inner(&body, field, module, active);
        active.remove(identity);
        projected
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

    /// Specializes a receiver result from the receiver index's preserved
    /// nominal parameters. This remains authoritative after transparent type
    /// expansion has converted the value itself to structural storage.
    pub(super) fn receiver_result(
        &self,
        method: &str,
        arity: usize,
        receiver: &CoreType,
        caller: &str,
    ) -> Option<CoreType> {
        let (expected, expected_storage, result, generics) =
            super::super::application::mutable_receivers::receiver_signature(
                &self.receivers,
                method,
                arity,
                receiver,
                caller,
            )?;
        if generics.is_empty() {
            return Some(result);
        }
        let receiver = self.nominal_inferred_type(receiver.clone(), caller);
        let mut substitution = HashMap::new();
        let direct = unify(&expected, &receiver, &generics, &mut substitution);
        let incomplete = generics.iter().any(|parameter| {
            contains_generic_parameter(&expected, std::slice::from_ref(parameter))
                && !substitution.contains_key(parameter)
        });
        if direct.is_err() || incomplete {
            substitution.clear();
            let expanded = expected_storage.unwrap_or_else(|| self.pattern_type(&expected, caller));
            unify(&expanded, &receiver, &generics, &mut substitution).ok()?;
        }
        let specialized = substitute(&result, &generics, &substitution);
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

    pub(super) fn refine_generic_bounds(
        &self,
        template: &CoreFunction,
        substitution: &mut HashMap<String, CoreType>,
    ) {
        for bound in &template.generic_bounds {
            let CoreType::Apply { constructor, .. } = bound else {
                continue;
            };
            let required = substitute(bound, &template.generic_params, substitution);
            if constructor == js_binding_registry::METHOD_APPLICATION_BOUND {
                refine_typescript_application(&required, &template.generic_params, substitution);
                continue;
            }
            if RecordFieldBound::from_canonical_name(constructor).is_some() {
                let module = template
                    .name
                    .rsplit_once('.')
                    .map_or("", |(module, _)| module);
                refine_record_field_bound(
                    bound,
                    &template.generic_params,
                    substitution,
                    |shape, key, kind| {
                        declared_record_field_type(shape, key, kind)
                            .map(|value| self.resolve_declared_alias(value))
                            .or_else(|| self.field_type(shape, key, module))
                    },
                );
                continue;
            }
            let Some(candidates) = self
                .conformances
                .get(constructor)
                .or_else(|| self.conformances.get(constructor.rsplit('.').next()?))
            else {
                continue;
            };
            let mut refinements = Vec::new();
            for candidate in candidates {
                let instantiated = if candidate.generic_params.is_empty() {
                    candidate.instance.clone()
                } else {
                    let mut candidate_values = HashMap::new();
                    if unify(
                        &candidate.instance,
                        &required,
                        &candidate.generic_params,
                        &mut candidate_values,
                    )
                    .is_err()
                        || candidate
                            .generic_params
                            .iter()
                            .any(|parameter| !candidate_values.contains_key(parameter))
                    {
                        continue;
                    }
                    substitute(
                        &candidate.instance,
                        &candidate.generic_params,
                        &candidate_values,
                    )
                };
                let mut trial = substitution.clone();
                if unify(
                    &required,
                    &instantiated,
                    &template.generic_params,
                    &mut trial,
                )
                .is_ok()
                    && !refinements.iter().any(|existing| existing == &trial)
                {
                    refinements.push(trial);
                }
            }
            if let [refinement] = refinements.as_slice() {
                *substitution = refinement.clone();
            }
        }
    }

    fn resolve_declared_alias(&self, value: CoreType) -> CoreType {
        let mut current = &value;
        let mut seen = HashSet::new();
        while let CoreType::Named(name) = current {
            let Some(alias) = self.nominal_types.get(name) else {
                break;
            };
            if !alias.transparent || !alias.params.is_empty() || !seen.insert(name) {
                break;
            }
            let CoreType::Named(target) = &alias.body else {
                break;
            };
            if !target.contains('.') {
                break;
            }
            current = &alias.body;
        }
        current.clone()
    }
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

fn nominal_type_templates(cores: &[CoreModule]) -> HashMap<String, NominalTypeTemplate> {
    let mut templates = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let template = NominalTypeTemplate {
                params: declaration.parameter_names(),
                body: body.clone(),
                transparent: declaration.visibility != crate::terlan_typeck::CoreVisibility::Opaque,
            };
            templates.insert(
                format!("{}.{}", core.module, declaration.name),
                template.clone(),
            );
            templates.insert(
                crate::terlan_hir::public_type_path(&core.module, &declaration.name),
                template,
            );
        }
    }
    templates
}

fn structural_field_type<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    match ty {
        CoreType::Tuple(elements) => elements.iter().find_map(|element| match element {
            crate::terlan_typeck::CoreTupleTypeElem::Field { name: field, ty } if field == name => {
                Some(ty)
            }
            _ => None,
        }),
        CoreType::Struct { fields, .. } => fields
            .iter()
            .find(|candidate| candidate.name == name)
            .map(|candidate| &candidate.ty),
        CoreType::Map(fields) => fields
            .iter()
            .find(|candidate| candidate.key == name)
            .map(|candidate| &candidate.value),
        _ => None,
    }
}

fn refine_typescript_application(
    bound: &CoreType,
    generics: &[String],
    substitution: &mut HashMap<String, CoreType>,
) {
    let CoreType::Apply { args, .. } = bound else {
        return;
    };
    let [CoreType::AtomLiteral(operation), receiver, input, output] = args.as_slice() else {
        return;
    };
    let required_receiver = canonical_binding_types(receiver.clone());
    let required_input = canonical_binding_types(input.clone());
    let mut results = js_binding_registry::method_applications(operation)
        .iter()
        .filter_map(|application| {
            let receiver = binding_type(&application.receiver)?;
            let input = binding_type(&application.input)?;
            if receiver == required_receiver && input == required_input {
                binding_type(&application.output)
            } else {
                None
            }
        });
    let Some(result) = results.next() else {
        if let Some(result) = crate::commands::bind::type_projection::evaluate_core_method(
            operation,
            &required_receiver,
            &required_input,
        )
        .as_ref()
        .and_then(declared_value_type)
        {
            let _ = unify(output, &result, generics, substitution);
        }
        return;
    };
    if results.all(|candidate| candidate == result) {
        let _ = unify(output, &result, generics, substitution);
    }
}

pub(super) fn binding_type(text: &str) -> Option<CoreType> {
    crate::terlan_typeck::core_type_from_text(text).map(canonical_binding_types)
}

fn canonical_binding_types(ty: CoreType) -> CoreType {
    let qualify = |name: String| {
        if js_binding_registry::registry()
            .is_ok_and(|registry| registry.modules.contains_key(&name))
        {
            if let Some(leaf) = name.rsplit('.').next() {
                return format!("{name}.{leaf}");
            }
        }
        name
    };
    match ty {
        CoreType::Named(name) if name == "std.js.String.JsString" => CoreType::String,
        CoreType::Named(name) if name == "std.js.Null" => {
            CoreType::Named("std.js.Null.Null".into())
        }
        CoreType::Named(name) if name == "std.js.Undefined" => {
            CoreType::Named("std.js.Undefined.Undefined".into())
        }
        CoreType::Named(name) => CoreType::Named(qualify(name)),
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: qualify(constructor),
            args: args.into_iter().map(canonical_binding_types).collect(),
        },
        other => other,
    }
}

#[cfg(test)]
#[path = "templates_test.rs"]
mod tests;
