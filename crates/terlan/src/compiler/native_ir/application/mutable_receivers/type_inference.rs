//! Contextual type inference used while resolving mutable receiver calls.

use std::{collections::HashMap, sync::OnceLock};

use crate::support::js_binding_registry::{IndexedReceiverLookup, RecordFieldBound, RecordKeys};
use crate::support::record_property_projection::{
    has_named_property, overlapping_property_types, ProjectionField,
};
use crate::terlan_typeck::{
    core_type_from_text, CoreEffectSet, CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CoreType,
};

use super::super::super::generic_specialization::{
    contains_generic_parameter, declared_record_field_type, declared_value_type, indexed_union,
    infer_record_application, projection_field, projection_type, record_index_key_with,
    record_key_literal, refine_record_field_bound, substitute, unify,
};
use super::{
    callable_identity, fixed_key_target, projected_key_target, receiver_target, NominalTypes,
    ReceiverTarget, ReceiverTargets,
};

/// Both spellings of a declaration refer to one checked result in this pass.
/// Unresolved generic results still reserve their callable identity.
pub(super) struct Signature<'a> {
    pub(super) module: &'a str,
    pub(super) name: &'a str,
    pub(super) arity: usize,
    pub(super) checked: Option<&'a CoreType>,
    pub(super) spelling: &'a str,
    pub(super) parameters: &'a [String],
    pub(super) concrete: OnceLock<bool>,
    pub(super) parsed: OnceLock<Option<Box<CoreType>>>,
}

impl Signature<'_> {
    fn result(&self) -> Option<&CoreType> {
        let ty = self.checked.or_else(|| {
            self.parsed
                .get_or_init(|| core_type_from_text(self.spelling).map(Box::new))
                .as_deref()
        })?;
        let concrete = self.parameters.is_empty()
            || *self
                .concrete
                .get_or_init(|| !contains_generic_parameter(ty, self.parameters));
        concrete.then_some(ty)
    }
}

#[derive(Default)]
pub(super) struct ResultIndex<'a> {
    pub(super) declarations: Vec<Signature<'a>>,
    qualified: OnceLock<HashMap<usize, HashMap<String, usize>>>,
}

pub(super) struct FunctionResults<'a> {
    pub(super) index: &'a ResultIndex<'a>,
    pub(super) local: HashMap<(&'a str, usize), usize>,
}

impl FunctionResults<'_> {
    fn position(&self, name: &str, arity: usize) -> Option<usize> {
        if let Some(position) = self.local.get(&(name, arity)) {
            return Some(*position);
        }
        // An unqualified miss cannot be a qualified declaration. Most
        // post-specialization scans never need to materialize this index.
        if !name.contains('.') {
            return None;
        }
        let qualified = self.index.qualified.get_or_init(|| {
            let mut names = HashMap::<usize, HashMap<String, usize>>::new();
            for (position, decl) in self.index.declarations.iter().enumerate() {
                names
                    .entry(decl.arity)
                    .or_default()
                    .insert(format!("{}.{}", decl.module, decl.name), position);
            }
            names
        });
        qualified.get(&arity)?.get(name).copied()
    }

    pub(super) fn get(&self, name: &str, arity: usize) -> Option<&CoreType> {
        self.index.declarations[self.position(name, arity)?].result()
    }

    pub(super) fn contains(&self, name: &str, arity: usize) -> bool {
        self.position(name, arity).is_some()
    }
}

#[cfg(test)]
impl FunctionResults<'static> {
    pub(super) fn empty() -> Self {
        static EMPTY: std::sync::LazyLock<ResultIndex> =
            std::sync::LazyLock::new(ResultIndex::default);
        Self {
            index: &EMPTY,
            local: HashMap::new(),
        }
    }
}

pub(super) fn infer_core_type(
    expr: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionResults<'_>,
    targets: &ReceiverTargets,
    types: &NominalTypes,
    module: &str,
) -> Option<CoreType> {
    match expr {
        CoreExpr::Var(name) => variables
            .get(name)
            .cloned()
            .or_else(|| CoreType::implicit_value(name)),
        CoreExpr::Atom(value) => Some(CoreType::atom_value(value)),
        CoreExpr::Int(_) => Some(CoreType::Int),
        CoreExpr::Float(_) => Some(CoreType::Float),
        CoreExpr::Binary(_) => Some(CoreType::String),
        CoreExpr::Intrinsic(call) => Some(call.return_type.clone()),
        CoreExpr::RecordConstruct { name, fields, .. } => {
            let declaration = types
                .get(&format!("{module}.{name}"))
                .or_else(|| types.get(name));
            let Some(declaration) = declaration.filter(|ty| !ty.params.is_empty()) else {
                return Some(CoreType::Named(name.clone()));
            };
            let CoreType::Struct {
                fields: declared, ..
            } = &declaration.body
            else {
                return None;
            };
            infer_record_application(
                name,
                &declaration.params,
                declared.iter().map(|p| (p.name.as_str(), Some(&p.ty))),
                fields,
                |expr| infer_core_type(expr, variables, functions, targets, types, module),
            )
        }
        CoreExpr::RecordUpdate { base, .. } => {
            infer_core_type(base, variables, functions, targets, types, module)
        }
        CoreExpr::FieldAccess { base, field } | CoreExpr::RecordAccess { base, field, .. } => {
            let base = infer_core_type(base, variables, functions, targets, types, module)?;
            nominal_field_type(&base, field, types, None)
        }
        CoreExpr::Call {
            function,
            args,
            type_args,
        } => {
            if let Some(callable) = variables.get(function) {
                return callback_result(callable, args.len());
            }
            let context = TypeInferenceContext {
                variables,
                functions,
                targets,
                types,
                module,
            };
            specialized_call_result(function, args, type_args, &context)
                .or_else(|| functions.get(function, args.len()).cloned())
        }
        CoreExpr::FunctionCall { callee, args } => {
            let callable = infer_core_type(callee, variables, functions, targets, types, module)?;
            callback_result(&callable, args.len())
        }
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            type_args,
        } => {
            let qualified = format!("{owner}.{function}");
            let context = TypeInferenceContext {
                variables,
                functions,
                targets,
                types,
                module,
            };
            specialized_call_result(&qualified, args, type_args, &context)
                .or_else(|| functions.get(&qualified, args.len()).cloned())
        }
        CoreExpr::Cast { target_type, .. } => Some(target_type.clone()),
        CoreExpr::List(items) => {
            super::super::super::expression::checked_list_type(items, |item| {
                infer_core_type(item, variables, functions, targets, types, module)
            })
        }
        CoreExpr::ListCons { tail, .. } => {
            infer_core_type(tail, variables, functions, targets, types, module)
        }
        CoreExpr::Tuple(items) => Some(CoreType::Tuple(
            items
                .iter()
                .map(|item| {
                    infer_core_type(item, variables, functions, targets, types, module)
                        .map(crate::terlan_typeck::CoreTupleTypeElem::Type)
                })
                .collect::<Option<Vec<_>>>()?,
        )),
        CoreExpr::BinaryOp {
            operator,
            left,
            right,
        } => super::super::super::expression::infer_core_binary_type(
            operator,
            infer_core_type(left, variables, functions, targets, types, module),
            infer_core_type(right, variables, functions, targets, types, module),
        ),
        CoreExpr::Let { bindings, body } => {
            let mut locals = variables.clone();
            for binding in bindings {
                let binding_type =
                    infer_core_type(&binding.value, &locals, functions, targets, types, module);
                super::replace_binding_type(&binding.pattern, binding_type.as_ref(), &mut locals);
            }
            infer_core_type(body, &locals, functions, targets, types, module)
        }
        CoreExpr::If { clauses } => common_branch_type(clauses.iter().map(|clause| {
            infer_core_type(&clause.body, variables, functions, targets, types, module)
        })),
        CoreExpr::Case { scrutinee, clauses } => {
            let pattern_type =
                infer_core_type(scrutinee, variables, functions, targets, types, module)
                    .map(|ty| super::case_pattern_type(&ty, types));
            common_branch_type(clauses.iter().map(|clause| {
                let mut locals = variables.clone();
                super::replace_binding_type(&clause.pattern, pattern_type.as_ref(), &mut locals);
                infer_core_type(&clause.body, &locals, functions, targets, types, module)
            }))
        }
        _ => None,
    }
}

fn callback_result(callable: &CoreType, arity: usize) -> Option<CoreType> {
    let CoreType::Arrow {
        params,
        return_type,
    } = callable
    else {
        return None;
    };
    (params.len() == arity).then(|| return_type.as_ref().clone())
}

fn nominal_field_type(
    base: &CoreType,
    field: &str,
    types: &NominalTypes,
    record_bound: Option<RecordFieldBound>,
) -> Option<CoreType> {
    match base {
        CoreType::Struct { fields, .. } => fields
            .iter()
            .find(|candidate| {
                candidate.name == field && (record_bound.is_none() || !candidate.is_private)
            })
            .map(|candidate| candidate.ty.clone()),
        CoreType::Map(fields) => fields
            .iter()
            .find(|candidate| {
                crate::support::js_binding_registry::record_key_matches(&candidate.key, field)
                    && (!record_bound.is_some_and(RecordFieldBound::requires_presence)
                        || candidate.operator == ":")
            })
            .map(|candidate| candidate.value.clone()),
        CoreType::Tuple(elements) if record_bound.is_none() => {
            elements.iter().find_map(|element| match element {
                crate::terlan_typeck::CoreTupleTypeElem::Field { name, ty } if name == field => {
                    Some(ty.clone())
                }
                _ => None,
            })
        }
        CoreType::Named(name) => {
            let declaration = types.get(name)?;
            if record_bound.is_some() && declaration.opaque {
                return None;
            }
            nominal_field_type(&declaration.body, field, types, record_bound)
        }
        CoreType::Apply { constructor, args } => {
            let declaration = types.get(constructor)?;
            if record_bound.is_some() && declaration.opaque {
                return None;
            }
            let substitution = declaration
                .params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<HashMap<_, _>>();
            let body = substitute(&declaration.body, &declaration.params, &substitution);
            nominal_field_type(&body, field, types, record_bound)
        }
        _ => None,
    }
}

pub(super) fn indexed_receiver_type_arguments(
    target: &ReceiverTarget,
    receiver: &CoreType,
    args: &[CoreExpr],
    type_args: &[CoreType],
    types: &NominalTypes,
    targets: &ReceiverTargets,
    infer_key_type: impl FnOnce(&CoreExpr) -> Option<CoreType>,
) -> Option<Vec<CoreType>> {
    let ([key], Some(CoreType::Named(result))) = (args, &target.result) else {
        return None;
    };
    if !target.generic_params.contains(result) {
        return None;
    }
    let (rule, record) = indexed_receiver_record(target, receiver, types)?;
    let actual_keys = receiver_string_keys(key, types, infer_key_type);
    let explicit = match type_args {
        [] => None,
        [argument] => Some(argument),
        _ => return None,
    };
    let keys = match explicit {
        None => actual_keys,
        Some(argument) => runtime_string_keys(argument, types, 16)
            .filter(|keys| actual_keys.is_some_and(|actual| actual.is_subset_of(keys))),
    };
    let mut substitution = HashMap::new();
    unify(
        &target.receiver,
        receiver,
        &target.generic_params,
        &mut substitution,
    )
    .ok()?;
    let field = keys
        .and_then(|keys| {
            indexed_union(keys.selections().map(|key| {
                let Some(key) = key else {
                    return indexed_record_value(&record, None, types, 16);
                };
                if rule.static_keys.contains(key) {
                    let registry = crate::support::js_binding_registry::registry().ok()?;
                    let raw = registry.raw_fixed_key_result(&target.module, &target.function, key);
                    if explicit.is_some() && !raw {
                        return None;
                    }
                    let literal = serde_json::to_string(key).ok()?;
                    let projection = fixed_key_target(target, &literal, 2, targets)?;
                    let result = substitute(
                        projection.result.as_ref()?,
                        &projection.generic_params,
                        &substitution,
                    );
                    return Some(if raw {
                        indexed_static_result(&record, key, result, types)
                    } else {
                        result
                    });
                }
                indexed_record_value(&record, Some(key), types, 16)
            }))
        })
        .or_else(|| explicit.cloned())?;
    substitution.insert(result.clone(), field);
    target
        .generic_params
        .iter()
        .map(|parameter| substitution.remove(parameter))
        .collect()
}

fn indexed_receiver_record(
    target: &ReceiverTarget,
    receiver: &CoreType,
    types: &NominalTypes,
) -> Option<(&'static IndexedReceiverLookup, CoreType)> {
    let registry = crate::support::js_binding_registry::registry().ok()?;
    receiver_application(receiver.clone(), types, |owner, args| {
        let rule = registry.indexed_receiver_fallback(&target.module, &target.function, owner)?;
        Some((rule, args.get(rule.record_parameter)?.clone()))
    })
}

fn indexed_static_result(
    record: &CoreType,
    key: &str,
    fixed: CoreType,
    types: &NominalTypes,
) -> CoreType {
    let undefined = CoreType::Named("std.js.Undefined.Undefined".into());
    overlapping_property_types(
        record,
        key,
        &fixed,
        &undefined,
        projection_type,
        |record, key| indexed_projection_field(record, Some(key), types),
        |fixed, declared| CoreType::Apply {
            constructor: "std.js.Intersection.Intersection".into(),
            args: vec![fixed.clone(), declared.clone()],
        },
    )
    .map(|values| indexed_union(values.into_iter().map(Some)).unwrap_or(CoreType::Never))
    .unwrap_or(fixed)
}

pub(super) fn indexed_receiver_refines_literal(
    target: &ReceiverTarget,
    receiver: &CoreType,
    literal: &str,
    types: &NominalTypes,
) -> bool {
    let Some((rule, record)) = indexed_receiver_record(target, receiver, types) else {
        return false;
    };
    let Ok(key) = serde_json::from_str::<String>(literal) else {
        return false;
    };
    rule.static_keys.contains(&key)
        && crate::support::js_binding_registry::registry().is_ok_and(|registry| {
            registry.raw_fixed_key_result(&target.module, &target.function, &key)
        })
        && has_named_property(&record, &key, projection_type, |record, key| {
            indexed_projection_field(record, Some(key), types)
        })
}

/// Uses the broad host adapter with the result proved by an exact key type.
pub(super) fn literal_result_receiver_intrinsic(
    target: &ReceiverTarget,
    receiver: &CoreType,
    arguments: &[CoreExpr],
    types: &NominalTypes,
    targets: &ReceiverTargets,
    infer_key_type: impl FnOnce(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreIntrinsicCall> {
    let [key] = arguments else {
        return None;
    };
    let registry = crate::support::js_binding_registry::registry().ok()?;
    if !registry.modules.contains_key(&target.module) || matches!(key, CoreExpr::Binary(_)) {
        return None;
    }
    let RecordKeys::Finite(keys) = receiver_string_keys(key, types, infer_key_type)? else {
        return None;
    };
    if keys.len() != 1 {
        return None;
    }
    let method = registry.literal_result_method(&target.module, &target.function, keys.first()?)?;
    let projection = projected_key_target(target, method, 2, targets)?;
    let mut substitution = HashMap::new();
    unify(
        &projection.receiver,
        receiver,
        &projection.generic_params,
        &mut substitution,
    )
    .ok()?;
    let return_type = substitute(
        projection.result.as_ref()?,
        &projection.generic_params,
        &substitution,
    );
    Some(CoreIntrinsicCall {
        id: CoreIntrinsicId::NativeOperation {
            operation: format!("{}.{}", target.module, target.function),
            parameter_types: vec![receiver.clone(), CoreType::String],
        },
        args: Vec::new(),
        return_type,
        effects: CoreEffectSet {
            effects: vec!["js-host".into()],
        },
        span: crate::terlan_syntax::span::Span::new(0, 0),
    })
}

fn receiver_string_keys(
    key: &CoreExpr,
    types: &NominalTypes,
    infer_key_type: impl FnOnce(&CoreExpr) -> Option<CoreType>,
) -> Option<RecordKeys> {
    if let CoreExpr::Binary(literal) = key {
        return Some(RecordKeys::Finite(
            [serde_json::from_str::<String>(literal).ok()?].into(),
        ));
    }
    runtime_string_keys(&infer_key_type(key)?, types, 16)
}

/// Lowers a constrained lookup only after determining its concrete result.
pub(super) fn constrained_receiver_intrinsic(
    method: &str,
    receiver: &CoreType,
    args: &[CoreExpr],
    types: &NominalTypes,
    infer_key_type: impl FnOnce(&CoreExpr) -> Option<CoreType>,
) -> Option<CoreIntrinsicCall> {
    let [key] = args else {
        return None;
    };
    let keys = receiver_string_keys(key, types, infer_key_type)?;
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let mut selected_rule = None;
    let selected = indexed_union(keys.selections().map(|key| {
        let (field, rule) = receiver_application(receiver.clone(), types, |owner, args| {
            let rule = registry.constrained_receiver_lookup(owner, method, key)?;
            let record = args.get(rule.record_parameter)?;
            let field = indexed_record_value(record, key, types, 16)?;
            Some((field, rule))
        })?;
        if selected_rule.is_some_and(|previous| previous != rule) {
            return None;
        }
        selected_rule = Some(rule);
        Some(field)
    }))?;
    let rule = selected_rule?;
    let return_type = if rule.has_conditional_result() {
        conditional_receiver_case(&selected, rule, types, 16).or_else(|| {
            let result = crate::commands::bind::type_projection::evaluate_core_indexed_result(
                rule, &selected,
            )?;
            declared_value_type(&result)
        })?
    } else {
        selected
    };
    Some(CoreIntrinsicCall {
        id: CoreIntrinsicId::NativeOperation {
            operation: rule.native_operation(method),
            parameter_types: vec![receiver.clone(), CoreType::String],
        },
        args: Vec::new(),
        return_type,
        effects: CoreEffectSet {
            effects: vec!["js-host".into()],
        },
        span: crate::terlan_syntax::span::Span::new(0, 0),
    })
}

fn runtime_string_keys(
    ty: &CoreType,
    types: &NominalTypes,
    remaining: usize,
) -> Option<RecordKeys> {
    let remaining = remaining.checked_sub(1)?;
    if let Some(literal) = ty.js_string_literal() {
        return Some(RecordKeys::Finite([literal.to_owned()].into()));
    }
    let (owner, args) = match ty {
        CoreType::Union(arms) => {
            let mut keys = RecordKeys::Finite(Default::default());
            for arm in arms {
                keys.union(runtime_string_keys(arm, types, remaining)?);
            }
            return Some(keys);
        }
        CoreType::String => return Some(RecordKeys::All),
        CoreType::Named(owner) => (owner, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    if args.is_empty() {
        if let Some(keys) = crate::support::js_binding_registry::string_literal_domain(owner) {
            return Some(RecordKeys::Finite(keys.iter().cloned().collect()));
        }
    }
    runtime_string_keys(&receiver_alias_body(owner, args, types)?, types, remaining)
}

fn indexed_record_value(
    ty: &CoreType,
    key: Option<&str>,
    types: &NominalTypes,
    remaining: usize,
) -> Option<CoreType> {
    let remaining = remaining.checked_sub(1)?;
    if let CoreType::Union(arms) = ty {
        return indexed_union(
            arms.iter()
                .map(|arm| indexed_record_value(arm, key, types, remaining)),
        );
    }
    let key_type = key.map_or(CoreType::String, |key| CoreType::AtomLiteral(key.into()));
    if let Some(value) = record_index_key_with(ty, &key_type, |record, key| {
        indexed_projection_field(record, key, types)
    }) {
        return Some(value);
    }
    let (owner, args) = match ty {
        CoreType::Named(owner) => (owner, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    indexed_record_value(
        &receiver_alias_body(owner, args, types)?,
        key,
        types,
        remaining,
    )
}

fn indexed_projection_field(
    record: &CoreType,
    key: Option<&str>,
    types: &NominalTypes,
) -> Option<ProjectionField<CoreType>> {
    projection_field(record, key).or_else(|| {
        let value = nominal_field_type(record, key?, types, Some(RecordFieldBound::Required))?;
        Some(ProjectionField::Named {
            value,
            required: true,
        })
    })
}

fn conditional_receiver_case(
    field: &CoreType,
    rule: &IndexedReceiverLookup,
    types: &NominalTypes,
    remaining: usize,
) -> Option<CoreType> {
    let remaining = remaining.checked_sub(1)?;
    let (input, args) = match field {
        CoreType::Union(arms) if rule.distributive_result => {
            return indexed_union(
                arms.iter()
                    .map(|arm| conditional_receiver_case(arm, rule, types, remaining)),
            );
        }
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        CoreType::Named(name) => (name, &[][..]),
        _ => return None,
    };
    let Some(case) = rule.result_case(input, args.len()) else {
        let expanded = receiver_alias_body(input, args, types)?;
        return conditional_receiver_case(&expanded, rule, types, remaining);
    };
    let arguments = case
        .output_arguments
        .iter()
        .map(|position| args.get(*position).cloned())
        .collect::<Option<Vec<_>>>()?;
    let local_name = case.output.rsplit('.').next()?;
    let output = format!("{}.{local_name}", case.output);
    Some(if arguments.is_empty() {
        CoreType::Named(output)
    } else {
        CoreType::Apply {
            constructor: output,
            args: arguments,
        }
    })
}

fn receiver_application<T>(
    mut current: CoreType,
    types: &NominalTypes,
    lookup: impl Fn(&str, &[CoreType]) -> Option<T>,
) -> Option<T> {
    for _ in 0..16 {
        let (owner, args) = match &current {
            CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
            CoreType::Named(name) => (name, &[][..]),
            _ => return None,
        };
        if let Some(result) = lookup(owner, args) {
            return Some(result);
        }
        current = receiver_alias_body(owner, args, types)?;
    }
    None
}

fn receiver_alias_body(owner: &str, args: &[CoreType], types: &NominalTypes) -> Option<CoreType> {
    let alias = types.get(owner)?;
    if alias.opaque || alias.params.len() != args.len() {
        return None;
    }
    let substitution = alias
        .params
        .iter()
        .cloned()
        .zip(args.iter().cloned())
        .collect();
    Some(substitute(&alias.body, &alias.params, &substitution))
}

/// Specializes a receiver method's result from its concrete receiver.
struct TypeInferenceContext<'a> {
    variables: &'a HashMap<String, CoreType>,
    functions: &'a FunctionResults<'a>,
    targets: &'a ReceiverTargets,
    types: &'a NominalTypes,
    module: &'a str,
}

fn specialized_call_result(
    function: &str,
    args: &[CoreExpr],
    type_args: &[CoreType],
    context: &TypeInferenceContext<'_>,
) -> Option<CoreType> {
    let receiver = infer_core_type(
        args.first()?,
        context.variables,
        context.functions,
        context.targets,
        context.types,
        context.module,
    )?;
    let method = function.rsplit('.').next()?;
    let target = receiver_target(
        method,
        args.len(),
        &receiver,
        context.module,
        context.targets,
    )?;
    if callable_identity(target, context.module) != function {
        return None;
    }
    let result = target.result.as_ref()?;
    if target.generic_params.is_empty() {
        return Some(result.clone());
    }
    if target.generic_params.len() == type_args.len() {
        let substitution = target
            .generic_params
            .iter()
            .cloned()
            .zip(type_args.iter().cloned())
            .collect();
        return Some(substitute(result, &target.generic_params, &substitution));
    }
    let mut substitution = HashMap::new();
    unify(
        &target.receiver,
        &receiver,
        &target.generic_params,
        &mut substitution,
    )
    .ok()?;
    for (index, name) in &target.field_key_parameters {
        let arg = args.get(*index)?;
        let key = record_key_literal(arg).or_else(|| {
            infer_core_type(
                arg,
                context.variables,
                context.functions,
                context.targets,
                context.types,
                context.module,
            )
        })?;
        substitution.insert(name.clone(), key);
    }
    for bound in &target.field_type_bounds {
        refine_record_field_bound(
            bound,
            &target.generic_params,
            &mut substitution,
            |shape, key, kind| {
                declared_record_field_type(shape, key, kind)
                    .or_else(|| nominal_field_type(shape, key, context.types, Some(kind)))
            },
        );
    }
    // A callee binder is not a nominal type in the caller. If this
    // partial inference cannot close the result, let specialization bind
    // the remaining parameters before resolving downstream receivers.
    if target.generic_params.iter().any(|name| {
        !substitution.contains_key(name)
            && contains_generic_parameter(result, std::slice::from_ref(name))
    }) {
        return None;
    }
    Some(substitute(result, &target.generic_params, &substitution))
}

fn common_branch_type(types: impl Iterator<Item = Option<CoreType>>) -> Option<CoreType> {
    let mut types = types;
    let mut common = types.next()??;
    for candidate in types {
        let candidate = candidate?;
        if crate::compiler::native_ir::structured_case::control_type_covers(&common, &candidate) {
            continue;
        }
        if crate::compiler::native_ir::structured_case::control_type_covers(&candidate, &common) {
            common = candidate;
            continue;
        }
        return None;
    }
    Some(common)
}

#[test]
fn receiver_results_share_checked_and_parsed_types_per_pass() {
    let checked = CoreType::List(Box::new(CoreType::String));
    let generic = CoreType::Named("T".into());
    let params = ["T".to_string()];
    let index = ResultIndex {
        declarations: vec![
            Signature {
                module: "app.Api",
                name: "read",
                arity: 1,
                checked: Some(&checked),
                spelling: "Bool",
                parameters: &[],
                concrete: Default::default(),
                parsed: Default::default(),
            },
            Signature {
                module: "app.Api",
                name: "read",
                arity: 2,
                checked: None,
                spelling: "Bool",
                parameters: &[],
                concrete: Default::default(),
                parsed: Default::default(),
            },
            Signature {
                module: "app.Other",
                name: "read",
                arity: 1,
                checked: Some(&generic),
                spelling: "String",
                parameters: &params,
                concrete: Default::default(),
                parsed: Default::default(),
            },
        ],
        ..Default::default()
    };
    let results = FunctionResults {
        index: &index,
        local: HashMap::from([(("read", 1), 0), (("read", 2), 1)]),
    };
    assert!(results.contains("read", 1));
    assert!(!results.contains("missing", 1));
    assert!(index.qualified.get().is_none());
    assert!(index
        .declarations
        .iter()
        .all(|entry| entry.concrete.get().is_none() && entry.parsed.get().is_none()));
    assert!(std::ptr::eq(results.get("read", 1).unwrap(), &checked));
    assert!(index.qualified.get().is_none());
    assert!(std::ptr::eq(
        results.get("app.Api.read", 1).unwrap(),
        &checked
    ));
    let parsed = results.get("read", 2).unwrap();
    assert_eq!(parsed, &CoreType::Bool);
    assert!(std::ptr::eq(
        results.get("app.Api.read", 2).unwrap(),
        parsed
    ));
    assert!(!results.contains("app.Api.read", 3));
    let shadow = FunctionResults {
        index: &index,
        local: HashMap::from([(("app.Api.read", 1), 2)]),
    };
    assert!(shadow.contains("app.Api.read", 1));
    assert!(shadow.get("app.Api.read", 1).is_none());
    assert!(matches!(index.declarations[2].concrete.get(), Some(false)));
}
