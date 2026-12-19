//! Nominal declaration parameters inherited by specialized receiver methods.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreFunction, CoreModule, CoreTupleTypeElem, CoreType};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GenericConformance {
    /// The checked impl head before transparent aliases become storage types.
    pub(super) declared: CoreType,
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
        let local_types = core
            .types
            .iter()
            .map(|declaration| declaration.name.as_str())
            .collect::<HashSet<_>>();
        let local_traits = core
            .trait_types
            .iter()
            .map(|declaration| declaration.trait_name.as_str())
            .collect::<HashSet<_>>();
        for conformance in &core.trait_conformances {
            let Some(mut instance) =
                crate::terlan_typeck::core_type_from_text(&conformance.trait_ref)
            else {
                continue;
            };
            // Implementation binders stay lexical even when another linked
            // module exports an alias with the same leaf name. Block expansion
            // through nested aliases too, after their parameters are replaced.
            let mut blocked: HashSet<_> = conformance.generic_params.iter().cloned().collect();
            instance.visit_names_mut(&mut |name| {
                if !name.contains('.')
                    && !blocked.contains(name)
                    && local_types.contains(name.as_str())
                {
                    *name = format!("{}.{}", core.module, name);
                }
            });
            // Keep equally named traits from different providers in distinct
            // catalogs. Local conformance text retains its source spelling.
            if let CoreType::Apply { constructor, .. } = &mut instance {
                if local_traits.contains(constructor.as_str()) {
                    *constructor = crate::terlan_hir::public_type_path(&core.module, constructor);
                }
            }
            let declared = instance;
            let instance = expand_conformance_aliases(&declared, &aliases, &mut blocked);
            let CoreType::Apply { constructor, .. } = &instance else {
                continue;
            };
            let candidate = GenericConformance {
                declared,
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

/// Canonical declaration order shared by contextual inference and instantiation.
pub(in crate::compiler::native_ir) fn generic_parameters(function: &CoreFunction) -> Vec<String> {
    if !function.generic_params.is_empty() {
        return function.generic_parameter_names();
    }
    let mut names = HashSet::new();
    for ty in function
        .params
        .iter()
        .filter_map(|parameter| parameter.core_ty.as_ref())
        .chain(function.core_return_type.as_ref())
    {
        collect_implicit_generic_params(ty, &mut names);
    }
    let mut names = names.into_iter().collect::<Vec<_>>();
    names.sort();
    names
}

/// Recovers implicit receiver generics inherited from a nominal declaration.
///
/// Interface receiver methods spell these variables in the receiver type but
/// do not repeat a method-level generic parameter list. Long names such as
/// `ModelState` are semantic parameters when they occupy the corresponding
/// slots of `ModelTransition[ModelState, ModelObservation]`; they are not
/// ordinary nominal types and must participate in monomorphization.
pub(in crate::compiler::native_ir) fn generic_parameters_with_nominals(
    function: &CoreFunction,
    nominal_parameters: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut parameters = generic_parameters(function);
    for parameter in inherited_nominal_parameters(function, nominal_parameters) {
        if !parameters.contains(&parameter) {
            parameters.push(parameter);
        }
    }
    parameters
}

pub(in crate::compiler::native_ir) fn inherited_nominal_parameters(
    function: &CoreFunction,
    nominal_parameters: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut inherited = Vec::new();
    for ty in function
        .params
        .iter()
        .filter_map(|parameter| parameter.core_ty.as_ref())
        .chain(function.core_return_type.as_ref())
    {
        collect_nominal_parameters(ty, nominal_parameters, &mut inherited);
    }
    inherited
}

fn collect_nominal_parameters(
    ty: &CoreType,
    nominal_parameters: &HashMap<String, Vec<String>>,
    inherited: &mut Vec<String>,
) {
    match ty {
        CoreType::Apply { constructor, args } => {
            if let Some(parameters) = nominal_parameters.get(constructor) {
                for (parameter, argument) in parameters.iter().zip(args) {
                    if let CoreType::Named(argument) = argument {
                        let receiver_parameter = argument == parameter
                            || (argument.len() == 1 && argument.as_bytes()[0].is_ascii_uppercase());
                        if receiver_parameter && !inherited.contains(argument) {
                            inherited.push(argument.clone());
                        }
                    }
                }
            }
            for argument in args {
                collect_nominal_parameters(argument, nominal_parameters, inherited);
            }
        }
        CoreType::Union(items) => {
            for item in items {
                collect_nominal_parameters(item, nominal_parameters, inherited);
            }
        }
        CoreType::Tuple(elements) => {
            for element in elements {
                let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = element;
                collect_nominal_parameters(ty, nominal_parameters, inherited);
            }
        }
        CoreType::List(element) => {
            collect_nominal_parameters(element, nominal_parameters, inherited)
        }
        CoreType::Struct { fields, .. } => {
            for field in fields.iter() {
                collect_nominal_parameters(&field.ty, nominal_parameters, inherited);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                collect_nominal_parameters(&field.value, nominal_parameters, inherited);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for parameter in params {
                collect_nominal_parameters(parameter, nominal_parameters, inherited);
            }
            collect_nominal_parameters(return_type, nominal_parameters, inherited);
        }
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::Float
        | CoreType::Number
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom
        | CoreType::Bool
        | CoreType::Term
        | CoreType::Deferred
        | CoreType::Dynamic
        | CoreType::Never
        | CoreType::AtomLiteral(_)
        | CoreType::Named(_) => {}
    }
}

pub(in crate::compiler::native_ir) fn collect_implicit_generic_params(
    ty: &CoreType,
    names: &mut HashSet<String>,
) {
    match ty {
        CoreType::Named(name) if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() => {
            names.insert(name.clone());
        }
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            for ty in args {
                collect_implicit_generic_params(ty, names);
            }
        }
        CoreType::Tuple(elements) => {
            for element in elements {
                match element {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                        collect_implicit_generic_params(ty, names)
                    }
                }
            }
        }
        CoreType::List(element) => collect_implicit_generic_params(element, names),
        CoreType::Struct { fields, .. } => {
            for field in fields.iter() {
                collect_implicit_generic_params(&field.ty, names);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                collect_implicit_generic_params(&field.value, names);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            for ty in params {
                collect_implicit_generic_params(ty, names);
            }
            collect_implicit_generic_params(return_type, names);
        }
        _ => {}
    }
}

pub(in crate::compiler::native_ir) fn contains_generic_parameter(
    ty: &CoreType,
    parameters: &[String],
) -> bool {
    match ty {
        CoreType::Named(name) => parameters.contains(name),
        CoreType::Apply { constructor, args } => {
            parameters.contains(constructor)
                || args
                    .iter()
                    .any(|ty| contains_generic_parameter(ty, parameters))
        }
        CoreType::Union(args) => args
            .iter()
            .any(|ty| contains_generic_parameter(ty, parameters)),
        CoreType::List(element) => contains_generic_parameter(element, parameters),
        CoreType::Tuple(elements) => elements.iter().any(|element| match element {
            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                contains_generic_parameter(ty, parameters)
            }
        }),
        CoreType::Struct { fields, .. } => fields
            .iter()
            .any(|field| contains_generic_parameter(&field.ty, parameters)),
        CoreType::Map(fields) => fields
            .iter()
            .any(|field| contains_generic_parameter(&field.value, parameters)),
        CoreType::Arrow {
            params,
            return_type,
        } => {
            params
                .iter()
                .any(|ty| contains_generic_parameter(ty, parameters))
                || contains_generic_parameter(return_type, parameters)
        }
        _ => false,
    }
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
        let mut scoped_parameters = std::borrow::Cow::Borrowed(&nominal_parameters);
        for declaration in &core.types {
            if !declaration.params.is_empty() {
                scoped_parameters
                    .to_mut()
                    .insert(declaration.name.clone(), declaration.parameter_names());
            }
        }
        for function in &mut core.functions {
            function.generic_params =
                generic_parameters_with_nominals(function, &scoped_parameters);
        }
    }
}
