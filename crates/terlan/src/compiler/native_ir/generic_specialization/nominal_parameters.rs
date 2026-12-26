//! Nominal declaration parameters inherited by specialized receiver methods.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreFunction, CoreModule, CoreTupleTypeElem, CoreType};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GenericConformance {
    /// The checked impl head before transparent aliases become storage types.
    pub(super) declared: CoreType,
    pub(super) receiver_position: Option<usize>,
    pub(super) instance: CoreType,
    pub(super) generic_params: Vec<String>,
}

#[derive(Clone)]
struct ConformanceAlias {
    params: Vec<String>,
    body: CoreType,
}

pub(super) fn collect_conformances(
    cores: &[CoreModule],
) -> HashMap<String, Vec<GenericConformance>> {
    let aliases = conformance_aliases(cores);
    let mut catalog = HashMap::<String, Vec<GenericConformance>>::new();
    for core in cores {
        let scope = super::super::conformance::Scope::new(core);
        for conformance in &core.trait_conformances {
            let Some(declared) = scope.instance(conformance) else {
                continue;
            };
            let mut blocked: HashSet<_> = conformance.generic_params.iter().cloned().collect();
            let instance = expand_conformance_aliases(&declared, &aliases, &mut blocked);
            let CoreType::Apply { constructor, .. } = &instance else {
                continue;
            };
            let candidate = GenericConformance {
                declared,
                receiver_position: conformance.receiver_position,
                instance: instance.clone(),
                generic_params: conformance.generic_params.clone(),
            };
            for key in [
                constructor.clone(),
                constructor
                    .rsplit('.')
                    .next()
                    .unwrap_or(constructor)
                    .to_string(),
            ] {
                let candidates = catalog.entry(key).or_default();
                if !candidates.contains(&candidate) {
                    candidates.push(candidate.clone());
                }
            }
        }
    }
    catalog
}

/// Collects transparent aliases without expanding nominal struct identity.
fn conformance_aliases(cores: &[CoreModule]) -> HashMap<String, ConformanceAlias> {
    let mut aliases = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            if matches!(body, CoreType::Struct { .. }) {
                continue;
            }
            let alias = ConformanceAlias {
                params: declaration.parameter_names(),
                body: body.clone(),
            };
            aliases.insert(declaration.name.clone(), alias.clone());
            aliases.insert(
                format!("{}.{}", core.module, declaration.name),
                alias.clone(),
            );
            aliases.insert(
                crate::terlan_hir::public_type_path(&core.module, &declaration.name),
                alias,
            );
        }
    }
    aliases
}

/// Expands generic transparent aliases inside a conformance head.
fn expand_conformance_aliases(
    ty: &CoreType,
    aliases: &HashMap<String, ConformanceAlias>,
    blocked: &mut HashSet<String>,
) -> CoreType {
    let (name, args) = match ty {
        CoreType::Named(name) => (Some(name.as_str()), &[][..]),
        CoreType::Apply { constructor, args } => (Some(constructor.as_str()), args.as_slice()),
        _ => (None, &[][..]),
    };
    if let Some(name) = name {
        if let Some(alias) = aliases.get(name) {
            if alias.params.len() == args.len() && blocked.insert(name.to_string()) {
                let values = alias
                    .params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                let body = super::substitute(&alias.body, &alias.params, &values);
                let expanded = expand_conformance_aliases(&body, aliases, blocked);
                blocked.remove(name);
                return expanded;
            }
        }
    }
    match ty {
        CoreType::Apply { constructor, args } => CoreType::Apply {
            constructor: constructor.clone(),
            args: args
                .iter()
                .map(|arg| expand_conformance_aliases(arg, aliases, blocked))
                .collect(),
        },
        CoreType::Union(items) => CoreType::Union(
            items
                .iter()
                .map(|item| expand_conformance_aliases(item, aliases, blocked))
                .collect(),
        ),
        CoreType::Tuple(items) => CoreType::Tuple(
            items
                .iter()
                .map(|item| match item {
                    CoreTupleTypeElem::Type(ty) => {
                        CoreTupleTypeElem::Type(expand_conformance_aliases(ty, aliases, blocked))
                    }
                    CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                        name: name.clone(),
                        ty: expand_conformance_aliases(ty, aliases, blocked),
                    },
                })
                .collect(),
        ),
        CoreType::List(item) => {
            CoreType::List(Box::new(expand_conformance_aliases(item, aliases, blocked)))
        }
        _ => ty.clone(),
    }
}

/// Declaration parameters keyed by both public and internal nominal identity.
///
/// Source backends use the same catalog as native specialization so an
/// implicit generic export cannot be removed by one phase and retained as an
/// executable root by another.
pub(in crate::compiler::native_ir) fn nominal_parameter_catalog(
    cores: &[CoreModule],
) -> HashMap<String, Vec<String>> {
    cores
        .iter()
        .flat_map(|core| {
            core.types
                .iter()
                .filter(|declaration| !declaration.params.is_empty())
                .flat_map(|declaration| {
                    let parameters = declaration.parameter_names();
                    [
                        (
                            crate::terlan_hir::public_type_path(&core.module, &declaration.name),
                            parameters.clone(),
                        ),
                        (format!("{}.{}", core.module, declaration.name), parameters),
                    ]
                })
        })
        .collect()
}

/// Parameters are discovered in signature order. A valued union's backing
/// representation has no authority to declare a source type variable.
fn any_signature_type(function: &CoreFunction, mut test: impl FnMut(&CoreType) -> bool) -> bool {
    function
        .params
        .iter()
        .filter_map(|p| p.core_ty.as_ref())
        .chain(function.core_return_type.as_ref())
        .any(|ty| any_parameter_node(ty, &mut test))
}

fn any_parameter_node(ty: &CoreType, test: &mut impl FnMut(&CoreType) -> bool) -> bool {
    ty.any_type_within(test, |ty| !matches!(ty, CoreType::ValuedUnion { .. }))
}

fn implicit_name(ty: &CoreType) -> Option<&str> {
    match ty {
        CoreType::Named(name) if matches!(name.as_bytes(), [b'A'..=b'Z']) => Some(name),
        _ => None,
    }
}

/// Overload resolution only needs to know whether to defer this declaration.
pub(in crate::compiler::native_ir) fn has_generic_parameters(function: &CoreFunction) -> bool {
    !function.generic_params.is_empty()
        || any_signature_type(function, |ty| implicit_name(ty).is_some())
}

/// Preserve the distinction between a deferred operand and an implicit
/// binder. A deferred slot anywhere in the physical layout blocks inference.
pub(in crate::compiler::native_ir) fn contains_implicit_generic_type(ty: &CoreType) -> bool {
    any_parameter_node(ty, &mut |node| match node {
        CoreType::Deferred => true,
        CoreType::ValuedUnion { representation, .. } => representation.contains_deferred(),
        _ => implicit_name(node).is_some(),
    })
}

fn collect_implicit_name(ty: &CoreType, names: &mut HashSet<String>) {
    if let Some(name) = implicit_name(ty) {
        names.insert(name.to_owned());
    }
}

pub(in crate::compiler::native_ir) fn collect_implicit_generic_params(
    ty: &CoreType,
    names: &mut HashSet<String>,
) {
    any_parameter_node(ty, &mut |node| {
        collect_implicit_name(node, names);
        false
    });
}

/// Canonical declaration order shared by contextual inference and instantiation.
pub(in crate::compiler::native_ir) fn generic_parameters(function: &CoreFunction) -> Vec<String> {
    if !function.generic_params.is_empty() {
        return function.generic_parameter_names();
    }
    signature_parameters(function, true, |_| None)
}

pub(in crate::compiler::native_ir) fn generic_parameters_with_nominals(
    function: &CoreFunction,
    nominal_parameters: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    signature_parameters(function, true, |name| {
        nominal_parameters.get(name).map(Vec::as_slice)
    })
}

pub(in crate::compiler::native_ir) fn inherited_nominal_parameters(
    function: &CoreFunction,
    nominal_parameters: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    signature_parameters(function, false, |name| {
        nominal_parameters.get(name).map(Vec::as_slice)
    })
}

/// Collect both kinds of evidence on one walk. Explicit parameters keep
/// declaration order. Otherwise implicit names are sorted. Append inherited
/// names in first-use order, including descriptive receiver parameters.
fn signature_parameters<'a>(
    function: &CoreFunction,
    include_declared: bool,
    lookup: impl Fn(&str) -> Option<&'a [String]>,
) -> Vec<String> {
    let infer = include_declared && function.generic_params.is_empty();
    let mut names = HashSet::new();
    let mut inherited = Vec::new();
    any_signature_type(function, |ty| {
        if infer {
            collect_implicit_name(ty, &mut names);
        }
        if let CoreType::Apply { constructor, args } = ty {
            if let Some(parameters) = lookup(constructor) {
                for (parameter, argument) in parameters.iter().zip(args) {
                    if let CoreType::Named(name) = argument {
                        if (name == parameter || implicit_name(argument).is_some())
                            && !inherited.contains(name)
                        {
                            inherited.push(name.clone());
                        }
                    }
                }
            }
        }
        false
    });
    if !include_declared {
        return inherited;
    }
    let mut parameters = if infer {
        let mut implicit = names.into_iter().collect::<Vec<_>>();
        implicit.sort();
        implicit
    } else {
        function.generic_parameter_names()
    };
    for name in inherited {
        if !parameters.contains(&name) {
            parameters.push(name);
        }
    }
    parameters
}

pub(in crate::compiler::native_ir) fn contains_generic_parameter(
    ty: &CoreType,
    parameters: &[String],
) -> bool {
    any_parameter(ty, parameters, |_| true)
}

/// Only parameters mentioned by this type require a binding. Visit the
/// signature once even when a declaration has several independent binders.
pub(in crate::compiler::native_ir) fn contains_unbound_parameter(
    ty: &CoreType,
    parameters: &[String],
    bindings: &HashMap<String, CoreType>,
) -> bool {
    any_parameter(ty, parameters, |name| !bindings.contains_key(name))
}

fn any_parameter(
    ty: &CoreType,
    parameters: &[String],
    include: impl Fn(&str) -> bool + Copy,
) -> bool {
    !parameters.is_empty()
        && ty.any_type(|ty| match ty {
            CoreType::Named(name)
            | CoreType::Apply {
                constructor: name, ..
            } => parameters.contains(name) && include(name),
            _ => false,
        })
}

/// Persists receiver-owned nominal parameters before transparent aliases erase
/// the receiver's declaration identity.
///
/// A method such as `(keys: Gen[K]) map_of[V](values: Gen[V])` owns `K`
/// through `Gen` and declares `V` directly. Once `Gen[K]` expands to its tuple
/// storage, later specialization can no longer recover that ownership from the
/// parameter type. Materializing both parameters while the nominal receiver is
/// still present keeps receiver and qualified-call inference equivalent.
pub(in crate::compiler::native_ir) fn materialize_nominal_parameters(cores: &mut [CoreModule]) {
    let nominal_parameters = nominal_parameter_catalog(cores);
    for core in cores.iter_mut() {
        // Share the qualified catalog. Local spellings are visible only
        // inside their declaring module and take precedence there.
        let local: HashMap<_, _> = core
            .types
            .iter()
            .filter(|declaration| !declaration.params.is_empty())
            .map(|declaration| (declaration.name.as_str(), declaration.parameter_names()))
            .collect();
        for function in &mut core.functions {
            function.generic_params = signature_parameters(function, true, |name| {
                local
                    .get(name)
                    .or_else(|| nominal_parameters.get(name))
                    .map(Vec::as_slice)
            });
        }
    }
}
