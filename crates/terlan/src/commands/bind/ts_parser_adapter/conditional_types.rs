//! Specializes type-level conditionals when the declaration graph proves the test.

use super::super::declarations::mentions_type_parameter;
use super::super::types::tuple_parameters;
use super::graph_types::{join, substitute, transform_member};
use super::{
    TsCallKind, TsCheckedMethodQuery, TsDeclaration, TsInterfaceAlias, TsInterfaceDeclaration,
    TsInterfaceMember, TsMethodApplication, TsMethodDeclaration, TsPropertyDeclaration,
    TsTypeAliasDeclaration, TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{
    host_intersection_operands, map_ts_type_to_terlan, TsConditionalType, TsConstructorType,
    TsConstructorUtility, TsPrimitiveType, TsRecordField, TsTupleElement,
};
use crate::support::js_binding_registry::RecordKeys;
use crate::terlan_hir::source_name_to_terlan_identifier;
use std::collections::{BTreeMap, BTreeSet};

#[path = "finite_record_properties.rs"]
mod finite_record_properties;
#[path = "inferred_types.rs"]
mod inferred_types;
#[path = "mapped_objects.rs"]
mod mapped_objects;
#[path = "method_queries.rs"]
mod method_queries;
#[path = "query_records.rs"]
mod query_records;
#[path = "read_views.rs"]
mod read_views;
#[path = "structural_types.rs"]
mod structural_types;
pub(in crate::commands::bind) use structural_types::union;
#[path = "template_types.rs"]
mod template_types;
use template_types::{match_template, TemplateMatch};

#[path = "guarded_callables.rs"]
mod guarded_callables;
#[path = "indexed_results.rs"]
mod indexed_results;
#[path = "key_paths.rs"]
mod key_paths;
#[path = "type_programs.rs"]
mod type_programs;
pub(in crate::commands::bind) use type_programs::literal_method_program_name;
pub(super) use type_programs::ProgramInventory;
pub(in crate::commands::bind) use type_programs::{MethodProgram, TypeProgram};

#[derive(Default)]
struct ActiveAliases {
    aliases: BTreeMap<String, AliasFrame>,
    scalar_bounds: BTreeMap<String, TsPrimitiveType>,
    upper_bounds: BTreeMap<String, TsTypeRef>,
    record_depth: usize,
    index_depth: usize,
    methods: BTreeSet<(String, String)>,
    variadic_signatures: BTreeSet<String>,
    scalar_constraint_checks: BTreeSet<String>,
    preserve_object_bounds: bool,
}

const MAX_TYPE_RECURSION_DEPTH: usize = 64;

#[derive(Clone, Copy)]
struct AliasFrame {
    measure: Option<(InputKind, usize)>,
    depth: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    String,
    Tuple,
    Record,
}

fn recursive_input(ty: &TsTypeRef) -> Option<(InputKind, usize)> {
    use TsTypeRef::*;
    match ty {
        StringLiteral(value) => Some((InputKind::String, value.len())),
        Tuple(elements) | ReadonlyTuple(elements)
            if elements
                .iter()
                .all(|element| !element.rest && !element.optional) =>
        {
            Some((InputKind::Tuple, elements.len()))
        }
        Record(_) | ProjectedRecord(_) => Some((InputKind::Record, shape_size(ty))),
        _ => None,
    }
}

fn shape_size(ty: &TsTypeRef) -> usize {
    use TsTypeRef::*;
    let children = match ty {
        Record(fields) | ProjectedRecord(fields) => {
            fields.iter().map(|field| shape_size(&field.ty)).sum()
        }
        Tuple(elements) | ReadonlyTuple(elements) => {
            elements.iter().map(|element| shape_size(&element.ty)).sum()
        }
        Array(item) | ReadonlyArray(item) => shape_size(item),
        _ => 0,
    };
    1 + children
}

pub(super) fn normalize_declarations(
    declarations: &mut Vec<TsDeclaration>,
    explicit_aliases: &BTreeSet<String>,
    values: &mut [TsTypeRef],
    ambient: &[TsDeclaration],
    indexed_lookups: &mut Vec<crate::support::js_binding_registry::IndexedReceiverLookup>,
    mut programs: Option<&mut ProgramInventory>,
) -> Vec<TsMethodApplication> {
    let aliases: BTreeMap<_, _> = ambient
        .iter()
        .chain(declarations.iter())
        .filter_map(|declaration| {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                return None;
            };
            (!alias.imported).then(|| {
                (
                    join(&alias.namespace, &terlan_type_name(&alias.name)),
                    alias.as_ref().clone(),
                )
            })
        })
        .collect();
    let direct_host_records: BTreeSet<_> = aliases
        .iter()
        .filter(|(_, alias)| alias.type_params.is_empty() && is_host_record(&alias.ty))
        .map(|(name, _)| name.clone())
        .collect();
    let mut host_records = direct_host_records.clone();
    loop {
        let forwarded = aliases
            .iter()
            .filter_map(|(name, alias)| {
                let TsTypeRef::Named(target) = &alias.ty else {
                    return None;
                };
                (alias.type_params.is_empty()
                    && host_records.contains(target)
                    && !host_records.contains(name))
                .then(|| name.clone())
            })
            .collect::<Vec<_>>();
        if forwarded.is_empty() {
            break;
        }
        host_records.extend(forwarded);
    }
    // A method-shaped callback with declared type bounds can cross the
    // JavaScript boundary after those bounds have been proved.
    let mut bounded_method_callbacks = aliases
        .iter()
        .filter(|(_, alias)| {
            matches!(alias.ty, TsTypeRef::MethodCallback { .. })
                && alias.type_constraints.iter().any(Option::is_some)
        })
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    let mut computed = bounded_method_callbacks.clone();
    loop {
        let before = computed.len();
        let forwarded: Vec<_> = aliases
            .iter()
            .filter(|(_, alias)| has_computation(&alias.ty, &computed))
            .map(|(name, _)| name.clone())
            .collect();
        computed.extend(forwarded);
        if computed.len() == before {
            break;
        }
    }
    let signatures = declarations
        .iter()
        .filter_map(|declaration| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            let [TsInterfaceMember::Method(method)] = interface.members.as_slice() else {
                return None;
            };
            if !interface.parents.is_empty() || !method.type_params.is_empty() {
                return None;
            }
            let signature = match (method.call_kind, method.params.as_slice()) {
                (TsCallKind::Construct, _) => TsTypeRef::Constructor(Box::new(TsConstructorType {
                    is_abstract: false,
                    params: tuple_parameters(method.params.clone()),
                    instance: method.return_type.clone(),
                })),
                (TsCallKind::Call, [rest]) if rest.rest => TsTypeRef::RestCallback {
                    rest: Box::new(rest.ty.clone()),
                    return_type: Box::new(method.return_type.clone()),
                    bivariant: false,
                },
                (TsCallKind::Call, params)
                    if !params.iter().any(|param| param.rest || param.optional) =>
                {
                    TsTypeRef::Callback {
                        params: params.iter().map(|param| param.ty.clone()).collect(),
                        return_type: Box::new(method.return_type.clone()),
                    }
                }
                (TsCallKind::Call, params) if params.iter().all(|param| !param.rest) => {
                    TsTypeRef::RestCallback {
                        rest: Box::new(TsTypeRef::Tuple(tuple_parameters(params.to_vec()))),
                        return_type: Box::new(method.return_type.clone()),
                        bivariant: false,
                    }
                }
                _ => return None,
            };
            Some((
                join(&interface.namespace, &terlan_type_name(&interface.name)),
                (interface.type_params.clone(), signature),
            ))
        })
        .collect();
    let computed_properties = declarations
        .iter()
        .filter_map(|declaration| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            if interface.type_params.is_empty() {
                return None;
            }
            let properties = interface
                .members
                .iter()
                .filter_map(|member| {
                    let TsInterfaceMember::Property(property) = member else {
                        return None;
                    };
                    has_computation(&property.ty, &computed).then_some(property.clone())
                })
                .collect::<Vec<_>>();
            (!properties.is_empty()).then(|| {
                (
                    join(&interface.namespace, &terlan_type_name(&interface.name)),
                    ComputedProperties {
                        parameters: interface.type_params.clone(),
                        constraints: interface.type_constraints.clone(),
                        properties,
                    },
                )
            })
        })
        .collect();
    let open_computed = computed
        .iter()
        .filter(|name| !aliases[*name].type_params.is_empty())
        .cloned()
        .collect();
    let mut evaluator = Evaluator {
        remapped_aliases: aliases
            .iter()
            .filter(|(_, alias)| mapped_objects::has_remap(&mut alias.ty.clone()))
            .map(|(name, _)| name.clone())
            .collect(),
        aliases,
        computed,
        open_computed,
        computed_properties,
        host_records,
        signatures,
        records: structural_types::record_inventory(ambient.iter().chain(declarations.iter())),
        methods: method_queries::method_inventory(declarations),
        replayed_required_methods: BTreeMap::new(),
        interfaces: declarations
            .iter()
            .filter_map(|declaration| match declaration {
                TsDeclaration::Interface(interface) => Some(join(
                    &interface.namespace,
                    &terlan_type_name(&interface.name),
                )),
                _ => None,
            })
            .collect(),
    };
    if let Some(programs) = programs.as_deref_mut() {
        let type_programs = &mut programs.aliases;
        for (root, program) in type_programs.iter_mut() {
            *program = evaluator.type_program(root);
        }
        for (path, alias) in &evaluator.aliases {
            if alias.type_params.is_empty()
                && type_programs::contains_record_tuple(&mut alias.ty.clone())
            {
                if let Some(program) = evaluator.type_program(path) {
                    if serde_json::to_value(&program).is_ok() {
                        type_programs.entry(path.clone()).or_insert(Some(program));
                    }
                }
            }
        }
        type_programs.extend(
            evaluator
                .literal_method_result_programs()
                .into_iter()
                .filter(|(_, program)| serde_json::to_value(program).is_ok())
                .map(|(name, program)| (name, Some(program))),
        );
        programs.methods = evaluator.value_method_programs();
    }
    let ambient_records = ambient
        .iter()
        .filter_map(|declaration| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            (interface.type_params.is_empty() && interface.parents.is_empty()).then(|| {
                (
                    join(&interface.namespace, &terlan_type_name(&interface.name)),
                    interface.as_ref(),
                )
            })
        })
        .collect();
    let mut ambient_projections = evaluator
        .aliases
        .iter()
        .filter_map(|(path, alias)| {
            let interface = evaluator.project_ambient_selection(alias, &ambient_records)?;
            Some((path.clone(), interface))
        })
        .collect::<BTreeMap<_, _>>();
    evaluator
        .host_records
        .extend(ambient_projections.keys().cloned());
    for value in values {
        let mut active = ActiveAliases::default();
        *value = evaluator.operand(value, &mut active);
        evaluator.project_js_references(value, &mut active);
    }
    let normalize = |ty: &mut TsTypeRef| {
        let mut active = ActiveAliases::default();
        evaluator.normalize(ty, &mut active);
        evaluator.project_js_references(ty, &mut active);
    };
    let keyed_programs = evaluator.project_dependent_key_methods(declarations);
    let conditional_lookups =
        indexed_results::project(declarations, &evaluator, programs.is_some());
    if let Some(programs) = programs {
        programs.methods.extend(keyed_programs);
        evaluator.project_argument_methods(declarations, programs);
        for name in conditional_lookups
            .iter()
            .filter_map(|rule| rule.result_program.as_ref())
        {
            programs
                .aliases
                .insert(name.clone(), evaluator.indexed_result_program(name));
        }
    }
    indexed_lookups.extend(conditional_lookups);
    let mut finite_records = finite_record_properties::Records::new(declarations);
    let mut bounded_callback_receivers = BTreeSet::new();
    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::TypeAlias(alias) => {
                if let Some(projected) = ambient_projections
                    .remove(&join(&alias.namespace, &terlan_type_name(&alias.name)))
                {
                    *declaration = TsDeclaration::Interface(Box::new(projected));
                    continue;
                }
                let explicit_string_record = matches!(alias.ty, TsTypeRef::StringRecord(_));
                if let Some(mut call) = guarded_callables::project(alias, &evaluator) {
                    for param in &mut call.params {
                        normalize(&mut param.ty);
                    }
                    alias.indexed_methods.push(call);
                }
                alias.open_exclusive_record =
                    !alias.type_params.is_empty() && is_projected_exclusive_record(&alias.ty);
                alias.dependent_record = evaluator.is_open_dependent_record(alias)
                    || is_conditional_mapped_dictionary(&alias.ty)
                    || alias.open_exclusive_record;
                alias.host_record = direct_host_records
                    .contains(&join(&alias.namespace, &terlan_type_name(&alias.name)));
                if let TsTypeRef::MethodQuery {
                    receiver,
                    member,
                    args,
                } = &alias.ty
                {
                    if alias.type_params.is_empty() {
                        let mut active = ActiveAliases::default();
                        if let Some(mut query) = evaluator.signature_query(
                            receiver,
                            member.as_deref(),
                            args,
                            &mut active,
                        ) {
                            evaluator.project_method_query(&mut query, &mut active);
                            alias.ty = query.callback_type();
                            alias.method_query = Some(query);
                        }
                    }
                } else if let Some(union) = (!alias.imported && alias.type_params.is_empty())
                    .then(|| evaluator.dependent_record_union(&alias.ty))
                    .flatten()
                {
                    alias.closed_record_union = Some(union);
                } else if let Some(fields) = (!alias.imported && alias.type_params.is_empty())
                    .then(|| evaluator.dependent_record_fields(&alias.ty))
                    .flatten()
                {
                    alias.dependent_record = true;
                    alias.specialized_record_fields = Some(fields);
                } else if !evaluator.project_scalar_bounded_record_union(alias) {
                    normalize(&mut alias.ty);
                    if alias.open_exclusive_record {
                        let mut active =
                            with_upper_bounds(&alias.type_params, &alias.type_constraints);
                        if evaluator.project_record_callback_results(&mut alias.ty, &mut active) {
                            bounded_callback_receivers
                                .insert(join(&alias.namespace, &terlan_type_name(&alias.name)));
                        }
                    }
                    preserve_readonly_union_nullish(&mut alias.ty);
                    if alias.type_params.is_empty() && matches!(alias.ty, TsTypeRef::Generic { .. })
                    {
                        let mut active = ActiveAliases::default();
                        let mut resolved = evaluator
                            .materialize_record_union(&alias.ty, &mut active)
                            .unwrap_or_else(|| evaluator.operand(&alias.ty, &mut active));
                        if super::host_record_properties::has_private_keys(&resolved)
                            || super::host_record_properties::has_optional_method_record_union(
                                &resolved,
                            )
                        {
                            evaluator.project_js_references(&mut resolved, &mut active);
                            alias.ty = resolved;
                        }
                    }
                }
                if alias.type_params.is_empty() && matches!(alias.ty, TsTypeRef::KeyOf(_)) {
                    if let Some(keys) =
                        evaluator.finite_string_keys(&alias.ty, &mut ActiveAliases::default())
                    {
                        alias.ty = keys;
                    }
                }
                if alias.type_params.is_empty()
                    && evaluator.closed_literal_application_valid(&alias.ty) == Some(false)
                {
                    alias.ty = TsTypeRef::Deferred {
                        reason: "ts_bindgen.unsupported_generic_constraint",
                        detail: "literal type arguments must satisfy the declared alias bounds"
                            .into(),
                    };
                }
                let string_record_value = match &alias.ty {
                    TsTypeRef::Generic { name, args }
                        if explicit_string_record && name == "std.js.Record" =>
                    {
                        args.first()
                    }
                    _ => None,
                };
                if let Some(value) = string_record_value {
                    alias.indexed_methods.push(TsMethodDeclaration::index(
                        "[string]".into(),
                        TsTypeRef::Primitive(TsPrimitiveType::String),
                        value.clone(),
                        false,
                        None,
                    ));
                }
                for method in &mut alias.indexed_methods {
                    normalize(&mut method.return_type);
                }
                if !alias.imported && alias.type_params.is_empty() {
                    alias.projected_properties = evaluator.project_alias_properties(&alias.ty);
                    let name = join(&alias.namespace, &terlan_type_name(&alias.name));
                    if explicit_aliases.contains(&name)
                        && matches!(alias.ty, TsTypeRef::Generic { .. })
                    {
                        // Check key domains before replacing TypeScript dictionaries
                        // with their projected JavaScript container type.
                        let source = evaluator
                            .aliases
                            .get(&name)
                            .map_or(&alias.ty, |declaration| &declaration.ty);
                        let receiver = evaluator.operand(source, &mut ActiveAliases::default());
                        let receiver = if matches!(receiver, TsTypeRef::Generic { .. }) {
                            &receiver
                        } else {
                            &alias.ty
                        };
                        alias
                            .indexed_methods
                            .extend(evaluator.project_string_keyed_methods(receiver));
                        alias
                            .indexed_methods
                            .extend(evaluator.project_closed_computed_methods(receiver));
                    }
                    if alias.specialized_record_fields.is_none() {
                        if let Some(fields) = evaluator.dependent_record_fields(&alias.ty) {
                            alias.dependent_record = true;
                            alias.specialized_record_fields = Some(fields);
                        } else {
                            alias.specialized_record_fields =
                                evaluator.specialize_record_constructor(&alias.ty);
                        }
                    }
                } else if !alias.imported && alias.dependent_record {
                    alias.projected_properties = evaluator.project_intersection_properties(alias);
                }
                for constraint in alias.type_constraints.iter_mut().flatten() {
                    if evaluator.proves_callable_domain(constraint) {
                        *constraint = TsTypeRef::CallableBound;
                    }
                }
            }
            TsDeclaration::Interface(interface) => {
                for parent in &mut interface.parents {
                    let TsTypeRef::Generic { name, args } = parent else {
                        continue;
                    };
                    if name == "Promise" && args.len() == 1 {
                        if let Some(value) = evaluator.callback_nullish_type(&args[0]) {
                            args[0] = value;
                        }
                        evaluator.project_js_references(parent, &mut ActiveAliases::default());
                    }
                }
                let mut default_factories = Vec::new();
                let mut property_aliases =
                    with_upper_bounds(&interface.type_params, &interface.type_constraints);
                let mut bounded_callback_receiver = false;
                for (index, member) in interface.members.iter_mut().enumerate() {
                    if let TsInterfaceMember::Property(property) = member {
                        finite_records.project(
                            &evaluator,
                            &interface.namespace,
                            &interface.name,
                            &interface.type_params,
                            property,
                        );
                    }
                    if let TsInterfaceMember::Method(method) = member {
                        if let Some(parameter) = method.params.first_mut() {
                            if let Some(paths) =
                                key_paths::project(&parameter.ty, &evaluator.aliases)
                            {
                                parameter.ty = paths;
                            }
                        }
                        if let Some(projected) = record_method_default(method, normalize) {
                            default_factories.push((index, projected));
                        } else if let Some(projected) = evaluator.default_factory_method(method) {
                            default_factories.push((index, projected));
                        }
                        let uses_dependent_record = evaluator
                            .uses_dependent_record(&method.return_type)
                            || method
                                .params
                                .iter()
                                .any(|param| evaluator.uses_dependent_record(&param.ty));
                        for constraint in method.type_constraints.iter_mut().flatten() {
                            let resolved =
                                evaluator.operand(constraint, &mut ActiveAliases::default());
                            match &resolved {
                                TsTypeRef::Object => *constraint = TsTypeRef::ObjectBound,
                                TsTypeRef::StringRecord(value) if **value == TsTypeRef::Unknown => {
                                    *constraint = resolved
                                }
                                TsTypeRef::Named(_) if uses_dependent_record => {
                                    if let Some(fields) = evaluator.nominal_record_fields(&resolved)
                                    {
                                        if !fields.is_empty()
                                            && fields.iter().all(is_raw_record_key)
                                        {
                                            *constraint = TsTypeRef::Record(fields);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        if matches!(method.call_kind, TsCallKind::Call | TsCallKind::Construct) {
                            if let Some(rest) = method.params.last_mut().filter(|param| param.rest)
                            {
                                if let Some(element @ (TsTypeRef::Any | TsTypeRef::Unknown)) =
                                    evaluator.rest_element(&rest.ty, &mut ActiveAliases::default())
                                {
                                    rest.ty = TsTypeRef::Array(Box::new(element));
                                }
                            }
                        }
                    }
                    transform_member(member, &interface.type_params, |_, ty| normalize(ty));
                    if let TsInterfaceMember::Property(property) = member {
                        bounded_callback_receiver |= evaluator.project_bounded_callback_result(
                            &mut property.ty,
                            &mut property_aliases,
                        );
                    }
                    if let TsInterfaceMember::Method(method) = member {
                        for parameter in &mut method.params {
                            evaluator.project_relaxed_record_inputs(&mut parameter.ty);
                        }
                        if matches!(method.call_kind, TsCallKind::Index { .. }) {
                            if let Some(raw) = evaluator.callback_nullish_type(&method.return_type)
                            {
                                method.return_type = raw;
                            }
                        }
                        if matches!(method.call_kind, TsCallKind::Predicate { .. }) {
                            method.return_type =
                                evaluator.raw_host_value(&method.return_type, &mut BTreeSet::new());
                        }
                        if matches!(method.call_kind, TsCallKind::Method | TsCallKind::Call) {
                            if let Some(result) =
                                evaluator.void_callback_result(&method.return_type)
                            {
                                method.return_type = result;
                            }
                        }
                    }
                }
                if bounded_callback_receiver {
                    bounded_callback_receivers.insert(join(
                        &interface.namespace,
                        &terlan_type_name(&interface.name),
                    ));
                }
                for (index, method) in default_factories.into_iter().rev() {
                    interface
                        .members
                        .insert(index, TsInterfaceMember::Method(method));
                }
                if let Some(TsInterfaceAlias::Callable {
                    optional_callback, ..
                }) = &mut interface.alias
                {
                    if let [TsInterfaceMember::Method(method)] = interface.members.as_mut_slice() {
                        *optional_callback = evaluator.optional_callback(method);
                        if let Some(TsTypeRef::Callback { return_type, .. }) = optional_callback {
                            // The native call adapts a top-level optional return. Nested
                            // values of a synchronous-or-asynchronous union stay raw.
                            if matches!(method.return_type, TsTypeRef::Union(_))
                                && evaluator
                                    .callback_nullish_type(&method.return_type)
                                    .is_none()
                            {
                                method.return_type = return_type.as_ref().clone();
                            }
                        }
                    }
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(finite_records.declarations);
    let default_views = evaluator.default_receiver_views(declarations, explicit_aliases);
    declarations.extend(default_views);
    // Indexed method declarations may only become callbacks during normalization.
    bounded_method_callbacks.extend(declarations.iter().filter_map(|entry| {
        let TsDeclaration::TypeAlias(alias) = entry else {
            return None;
        };
        (matches!(alias.ty, TsTypeRef::MethodCallback { .. })
            && alias.type_constraints.iter().any(Option::is_some))
        .then(|| join(&alias.namespace, &terlan_type_name(&alias.name)))
    }));
    bounded_callback_receivers.extend(bounded_method_callbacks.iter().cloned());
    evaluator.check_callback_applications(
        declarations,
        &bounded_method_callbacks,
        &bounded_callback_receivers,
    );
    let applications = evaluator.method_applications(declarations, explicit_aliases);
    evaluator.project_query_records(declarations);
    read_views::project(declarations, &evaluator);
    project_named_string_literals(declarations);
    evaluator.project_mapped_objects(declarations);
    super::partial_objects::project(declarations);
    super::readonly_objects::project(declarations, |value| {
        evaluator.raw_host_value(value, &mut BTreeSet::new())
    });
    evaluator.project_closed_query_arguments(declarations);
    applications
}

/// At the binding boundary, identical finite string types use the same host
/// representation. Run after TypeScript operations have consumed their literals.
fn project_named_string_literals(declarations: &mut [TsDeclaration]) {
    let named = super::string_literal_properties::known_types(declarations);
    if named.is_empty() {
        return;
    }
    fn replace(ty: &mut TsTypeRef, owner: Option<&str>, named: &BTreeMap<Vec<String>, String>) {
        // Keep inline singleton discriminants available for exact record and tuple
        // constructors, which supply that raw string themselves.
        if owner.is_none() && matches!(ty, TsTypeRef::StringLiteral(_)) {
            return;
        }
        if let Some(literals) = ty.string_literals() {
            let key = literals.into_iter().map(str::to_owned).collect::<Vec<_>>();
            if let Some(name) = named.get(&key).filter(|name| Some(name.as_str()) != owner) {
                *ty = TsTypeRef::Named(name.clone());
            }
            return;
        }
        ty.for_each_child_mut(|child| replace(child, None, named));
    }
    let replace_nested = |ty: &mut TsTypeRef| replace(ty, None, &named);
    for declaration in declarations {
        match declaration {
            TsDeclaration::TypeAlias(alias) => {
                let owner = join(&alias.namespace, &terlan_type_name(&alias.name));
                replace(&mut alias.ty, Some(&owner), &named);
                for property in &mut alias.projected_properties {
                    replace_nested(&mut property.ty);
                }
                for field in alias.specialized_record_fields.iter_mut().flatten() {
                    replace_nested(&mut field.ty);
                }
                for method in &mut alias.indexed_methods {
                    replace_nested(&mut method.return_type);
                    for parameter in &mut method.params {
                        replace_nested(&mut parameter.ty);
                    }
                }
                if let Some(query) = &mut alias.method_query {
                    replace_nested(&mut query.receiver);
                    replace_nested(&mut query.method.return_type);
                    for parameter in &mut query.method.params {
                        replace_nested(&mut parameter.ty);
                    }
                    alias.ty = query.callback_type();
                }
            }
            TsDeclaration::Interface(interface) => {
                if let Some(TsInterfaceAlias::Callable {
                    optional_callback: Some(callback),
                    ..
                }) = &mut interface.alias
                {
                    replace_nested(callback);
                }
                for member in &mut interface.members {
                    transform_member(member, &interface.type_params, |_, ty| replace_nested(ty));
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
}

fn is_host_record(ty: &TsTypeRef) -> bool {
    if let TsTypeRef::Record(fields) = ty {
        // Keep optional dictionary fields as absent JavaScript properties at
        // rest, using Option only at the generated constructor and getters.
        return !fields.is_empty()
            && fields
                .iter()
                .all(|field| matches!(field.ty, TsTypeRef::StringRecord(_)));
    }
    let TsTypeRef::Intersection(parts) = ty else {
        return false;
    };
    parts.contains(&TsTypeRef::Object)
        && parts
            .iter()
            .any(|part| matches!(part, TsTypeRef::Record(_)))
        && parts
            .iter()
            .all(|part| matches!(part, TsTypeRef::Object | TsTypeRef::Record(_)))
}

fn is_conditional_mapped_dictionary(ty: &TsTypeRef) -> bool {
    let TsTypeRef::Conditional(condition) = ty else {
        return false;
    };
    matches!(
        (&condition.then_type, &condition.else_type),
        (TsTypeRef::StringRecord(_), TsTypeRef::MappedRecord { .. })
            | (TsTypeRef::MappedRecord { .. }, TsTypeRef::StringRecord(_))
    )
}

fn is_projected_exclusive_record(ty: &TsTypeRef) -> bool {
    let TsTypeRef::Intersection(parts) = ty else {
        return false;
    };
    parts
        .iter()
        .any(|part| matches!(part, TsTypeRef::Pick { .. } | TsTypeRef::Omit { .. }))
        && parts
            .iter()
            .any(|part| part.exclusive_record_cases().is_some())
}

fn with_upper_bounds(params: &[String], constraints: &[Option<TsTypeRef>]) -> ActiveAliases {
    ActiveAliases {
        upper_bounds: params
            .iter()
            .zip(constraints)
            .filter_map(|(param, constraint)| Some((param.clone(), constraint.as_ref()?.clone())))
            .collect(),
        ..ActiveAliases::default()
    }
}

/// The declaration's exact bound is a checked default instantiation. Keep the
/// general generic signature as a coverage gap when it cannot be expressed.
fn record_method_default(
    method: &TsMethodDeclaration,
    normalize: impl Fn(&mut TsTypeRef),
) -> Option<TsMethodDeclaration> {
    if method.call_kind != TsCallKind::Method
        || !method
            .type_constraints
            .iter()
            .flatten()
            .any(|constraint| matches!(constraint, TsTypeRef::Named(_) | TsTypeRef::Generic { .. }))
    {
        return None;
    }
    let mut arguments = BTreeMap::new();
    for ((name, constraint), default) in method
        .type_params
        .iter()
        .zip(&method.type_constraints)
        .zip(&method.type_defaults)
    {
        let mut default = default.clone()?;
        substitute(&mut default, &arguments);
        if let Some(constraint) = constraint {
            let mut constraint = constraint.clone();
            substitute(&mut constraint, &arguments);
            if default != constraint {
                return None;
            }
        }
        arguments.insert(name.clone(), default);
    }
    let mut projected = method.clone();
    for ty in projected
        .params
        .iter_mut()
        .map(|parameter| &mut parameter.ty)
        .chain(std::iter::once(&mut projected.return_type))
    {
        substitute(ty, &arguments);
        normalize(ty);
    }
    if !projected
        .params
        .iter()
        .any(|parameter| parameter.ty.is_record_union())
    {
        return None;
    }
    projected.partial = true;
    projected.type_params.clear();
    projected.type_constraints.clear();
    projected.type_defaults.clear();
    Some(projected)
}

struct Evaluator {
    remapped_aliases: BTreeSet<String>,
    aliases: BTreeMap<String, TsTypeAliasDeclaration>,
    computed: BTreeSet<String>,
    open_computed: BTreeSet<String>,
    computed_properties: BTreeMap<String, ComputedProperties>,
    host_records: BTreeSet<String>,
    signatures: BTreeMap<String, (Vec<String>, TsTypeRef)>,
    records: structural_types::Records,
    methods: method_queries::Methods,
    replayed_required_methods: BTreeMap<String, BTreeSet<String>>,
    interfaces: BTreeSet<String>,
}

struct ComputedProperties {
    parameters: Vec<String>,
    constraints: Vec<Option<TsTypeRef>>,
    properties: Vec<TsPropertyDeclaration>,
}

impl Evaluator {
    fn project_record_callback_results(
        &self,
        ty: &mut TsTypeRef,
        active: &mut ActiveAliases,
    ) -> bool {
        let mut changed = false;
        if let TsTypeRef::Union(arms) = ty {
            for arm in arms {
                changed |= self.project_record_callback_results(arm, active);
            }
        } else if let TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields) = ty {
            for field in fields {
                changed |= self.project_bounded_callback_result(&mut field.ty, active);
            }
        }
        changed
    }

    // The receiver already fixes these type arguments. Project a callback
    // only when its own alias bounds follow from the receiver's bounds.
    fn project_bounded_callback_result(
        &self,
        ty: &mut TsTypeRef,
        active: &mut ActiveAliases,
    ) -> bool {
        if active.upper_bounds.is_empty() {
            return false;
        }
        if let TsTypeRef::Union(arms) = ty {
            let mut changed = false;
            for arm in arms.iter_mut() {
                changed |= self.project_bounded_callback_result(arm, active);
            }
            if changed {
                *ty = union(std::mem::take(arms));
            }
            return changed;
        }
        let TsTypeRef::Generic { name, args } = ty else {
            return false;
        };
        if !self
            .aliases
            .get(name)
            .is_some_and(|alias| alias.type_constraints.iter().any(Option::is_some))
            || !active.upper_bounds.keys().any(|parameter| {
                args.iter()
                    .any(|arg| mentions_type_parameter(arg, parameter))
            })
        {
            return false;
        }
        let Some(mut result) = self.expand(ty, active, false) else {
            return false;
        };
        self.project_js_references(&mut result, active);
        if matches!(result, TsTypeRef::MethodCallback { .. })
            || (contains_variadic_factory(&result)
                && map_ts_type_to_terlan(&result).terlan_type.is_some())
        {
            *ty = result;
            true
        } else {
            false
        }
    }

    // An alias can inherit the host getter only if its receiver
    // application supplies the same facts that justified the open getter.
    fn unchecked_callback_receiver(
        &self,
        ty: &TsTypeRef,
        receivers: &BTreeSet<String>,
        active: &mut ActiveAliases,
    ) -> bool {
        let mut target = std::borrow::Cow::Borrowed(ty);
        let mut seen = BTreeSet::new();
        while let Some((name, args)) = reference(&target) {
            if receivers.contains(name) {
                let Some((params, constraints)) = self
                    .computed_properties
                    .get(name)
                    .map(|record| (&record.parameters, &record.constraints))
                    .or_else(|| {
                        self.aliases
                            .get(name)
                            .map(|alias| (&alias.type_params, &alias.type_constraints))
                    })
                else {
                    return true;
                };
                let replacements = params.iter().cloned().zip(args.iter().cloned()).collect();
                return params.len() != args.len()
                    || !self.satisfies_bounds(params, constraints, &replacements, active);
            }
            let Some(alias) = self.aliases.get(name) else {
                break;
            };
            if alias.type_params.len() != args.len() || !seen.insert(name.to_owned()) {
                break;
            }
            let mut next = alias.ty.clone();
            substitute(
                &mut next,
                &alias
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect(),
            );
            target = std::borrow::Cow::Owned(next);
        }
        false
    }

    fn check_callback_applications(
        &self,
        declarations: &mut [TsDeclaration],
        callbacks: &BTreeSet<String>,
        receivers: &BTreeSet<String>,
    ) {
        for declaration in declarations {
            match declaration {
                TsDeclaration::Interface(interface) => {
                    for member in &mut interface.members {
                        let mut active =
                            with_upper_bounds(&interface.type_params, &interface.type_constraints);
                        if let TsInterfaceMember::Method(method) = member {
                            for name in &method.type_params {
                                active.upper_bounds.remove(name);
                            }
                            active.upper_bounds.extend(
                                with_upper_bounds(&method.type_params, &method.type_constraints)
                                    .upper_bounds,
                            );
                        }
                        transform_member(member, &interface.type_params, |_, ty| {
                            self.reject_unchecked_callback_application(ty, callbacks, &mut active);
                        });
                    }
                }
                TsDeclaration::TypeAlias(alias) => {
                    let mut active = with_upper_bounds(&alias.type_params, &alias.type_constraints);
                    self.reject_unchecked_callback_application(
                        &mut alias.ty,
                        receivers,
                        &mut active,
                    );
                }
                TsDeclaration::Unsupported(_) => {}
            }
        }
    }

    fn reject_unchecked_callback_application(
        &self,
        ty: &mut TsTypeRef,
        receivers: &BTreeSet<String>,
        active: &mut ActiveAliases,
    ) {
        if self.unchecked_callback_receiver(ty, receivers, active) {
            *ty = TsTypeRef::Deferred {
                reason: "ts_bindgen.unsupported_generic_constraint",
                detail: "type arguments must satisfy the callback's declared bounds".into(),
            };
        } else {
            ty.for_each_child_mut(|child| {
                self.reject_unchecked_callback_application(child, receivers, active);
            });
        }
    }
    /// Materializes operations and callable types at their declared defaults.
    fn default_receiver_views(
        &self,
        declarations: &[TsDeclaration],
        explicit_aliases: &BTreeSet<String>,
    ) -> Vec<TsDeclaration> {
        let mut occupied: BTreeSet<_> = declarations
            .iter()
            .filter_map(|declaration| match declaration {
                TsDeclaration::Interface(value) => Some((&value.namespace, &value.name)),
                TsDeclaration::TypeAlias(value) => Some((&value.namespace, &value.name)),
                TsDeclaration::Unsupported(_) => None,
            })
            .map(|(namespace, name)| join(namespace, &terlan_type_name(name)))
            .collect();
        declarations
            .iter()
            .filter_map(|declaration| {
                let TsDeclaration::TypeAlias(alias) = declaration else {
                    return None;
                };
                let owner = terlan_type_name(&alias.name);
                if alias.imported
                    || alias.type_params.is_empty()
                    || !explicit_aliases.contains(&join(&alias.namespace, &owner))
                {
                    return None;
                }
                let mut replacements = BTreeMap::new();
                let mut arguments = Vec::new();
                for (parameter, default) in alias.type_params.iter().zip(&alias.type_defaults) {
                    let mut default = default.clone()?;
                    substitute(&mut default, &replacements);
                    replacements.insert(parameter.clone(), default.clone());
                    arguments.push(default);
                }
                let mut active = ActiveAliases::default();
                let applied = self.instantiate_alias(alias, &arguments, &mut active)?;
                let mut receiver = self.operand(&applied, &mut active);
                let methods = self.project_closed_computed_methods(&receiver);
                let properties = self.project_alias_properties(&receiver);
                if methods.is_empty()
                    && properties.is_empty()
                    && receiver.exclusive_record_cases().is_none()
                    && !matches!(receiver, TsTypeRef::MethodCallback { .. })
                {
                    return None;
                }
                self.project_js_references(&mut receiver, &mut active);
                let name =
                    super::host_record_properties::fresh_name(&format!("{owner}Default"), |name| {
                        occupied.contains(&join(&alias.namespace, name))
                    });
                occupied.extend([
                    join(&alias.namespace, &name),
                    join(&alias.namespace, &format!("{name}Test")),
                ]);
                Some(TsDeclaration::TypeAlias(Box::new(TsTypeAliasDeclaration {
                    dependent_record: false,
                    query_record_constructor: false,
                    specialized_record_fields: None,
                    closed_record_union: None,
                    open_exclusive_record: false,
                    record_selection: false,
                    record_fields: Vec::new(),
                    record_getters: Vec::new(),
                    imported: false,
                    host_record: false,
                    method_query: None,
                    indexed_methods: methods,
                    projected_properties: properties,
                    type_constraints: Vec::new(),
                    namespace: alias.namespace.clone(),
                    name,
                    doc: Some("Operations for the declared default type arguments.".into()),
                    record_field_docs: Default::default(),
                    type_params: Vec::new(),
                    type_defaults: Vec::new(),
                    ty: receiver,
                })))
            })
            .collect()
    }

    /// Checks literal arguments before they become nominal JavaScript values.
    fn closed_literal_application_valid(&self, ty: &TsTypeRef) -> Option<bool> {
        let TsTypeRef::Generic { name, args } = ty else {
            return None;
        };
        if !args.iter().any(|arg| arg.string_literals().is_some()) {
            return None;
        }
        let target = self.aliases.get(name)?;
        if target.type_params.len() != args.len() {
            return Some(false);
        }
        let replacements = target
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        Some(self.satisfies_bounds(
            &target.type_params,
            &target.type_constraints,
            &replacements,
            &mut ActiveAliases::default(),
        ))
    }

    /// Resolves a named cleanup callback for the host result adapter.
    fn void_callback_result(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let TsTypeRef::Named(name) = ty else {
            return None;
        };
        self.aliases.get(name)?;
        let resolved = self.operand(ty, &mut ActiveAliases::default());
        matches!(&resolved,
            TsTypeRef::Callback { params, return_type }
                | TsTypeRef::MethodCallback { params, return_type }
                if params.is_empty() && **return_type == TsTypeRef::Primitive(TsPrimitiveType::Void)
        )
        .then_some(resolved)
    }

    /// Preserves computed object arguments when their fields already have the
    /// required JavaScript representation.
    fn project_closed_query_arguments(&self, declarations: &mut [TsDeclaration]) {
        let sources = declarations.to_vec();
        let inventory = sources
            .iter()
            .filter_map(|declaration| {
                let (namespace, name) = match declaration {
                    TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                    TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                    TsDeclaration::Unsupported(_) => return None,
                };
                Some((join(namespace, &terlan_type_name(name)), declaration))
            })
            .collect::<BTreeMap<_, _>>();
        for declaration in declarations {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if alias.type_params.is_empty() {
                self.project_closed_record_arguments(&mut alias.ty, &inventory);
                if let Some(union) = &mut alias.closed_record_union {
                    self.project_closed_record_arguments(union, &inventory);
                }
                for property in &mut alias.projected_properties {
                    self.project_closed_record_arguments(&mut property.ty, &inventory);
                }
                for method in &mut alias.indexed_methods {
                    self.project_closed_record_arguments(&mut method.return_type, &inventory);
                    for parameter in &mut method.params {
                        self.project_closed_record_arguments(&mut parameter.ty, &inventory);
                    }
                }
            }
            if let Some(query) = &mut alias.method_query {
                self.project_closed_record_arguments(&mut query.receiver, &inventory);
                for parameter in &mut query.method.params {
                    self.project_closed_record_arguments(&mut parameter.ty, &inventory);
                }
                self.project_closed_record_arguments(&mut query.method.return_type, &inventory);
            }
        }
    }

    fn project_closed_record_arguments(
        &self,
        ty: &mut TsTypeRef,
        inventory: &BTreeMap<String, &TsDeclaration>,
    ) {
        use crate::commands::bind::ts_dom_module_mapping::is_raw_host_value;
        ty.for_each_child_mut(|child| self.project_closed_record_arguments(child, inventory));
        let TsTypeRef::Generic { name, args } = ty else {
            return;
        };
        if name == "Readonly" {
            return;
        }
        for argument in args {
            let TsTypeRef::ProjectedRecord(fields) = argument else {
                continue;
            };
            if !fields.is_empty()
                && fields.iter().all(|field| {
                    is_raw_record_key(field)
                        && (self.is_host_record_value(&field.ty)
                            || is_raw_host_value(&field.ty, inventory))
                })
            {
                *argument = TsTypeRef::HostRecord(std::mem::take(fields));
            }
        }
    }

    fn scalar_record_bounds(
        &self,
        alias: &TsTypeAliasDeclaration,
        active: &mut ActiveAliases,
    ) -> Option<Vec<TsPrimitiveType>> {
        let TsTypeRef::Intersection(parts) = &alias.ty else {
            return None;
        };
        if alias.type_params.is_empty()
            || !parts.iter().any(|part| {
                matches!(
                    part,
                    TsTypeRef::Union(arms) if arms.iter().all(|arm| arm.record_fields().is_some())
                )
            })
        {
            return None;
        }
        alias
            .type_constraints
            .iter()
            .map(|bound| match self.operand(bound.as_ref()?, active) {
                TsTypeRef::Primitive(kind) if kind != TsPrimitiveType::Void => Some(kind),
                _ => None,
            })
            .collect()
    }

    /// Keep scalar type parameters in readable result fields while checking their bounds.
    fn project_scalar_bounded_record_union(&self, alias: &mut TsTypeAliasDeclaration) -> bool {
        let mut active = ActiveAliases::default();
        let Some(bounds) = self.scalar_record_bounds(alias, &mut active) else {
            return false;
        };
        active.scalar_bounds = alias.type_params.iter().cloned().zip(bounds).collect();
        let mut resolved = alias.ty.clone();
        self.normalize(&mut resolved, &mut active);
        if resolved.record_discriminant().is_none() {
            return false;
        }
        self.project_js_references(&mut resolved, &mut active);
        alias.ty = resolved;
        alias.dependent_record = true;
        true
    }

    fn project_ambient_selection(
        &self,
        alias: &TsTypeAliasDeclaration,
        ambient_records: &BTreeMap<String, &TsInterfaceDeclaration>,
    ) -> Option<TsInterfaceDeclaration> {
        let (TsTypeRef::Pick { object, .. } | TsTypeRef::Omit { object, .. }) = &alias.ty else {
            return None;
        };
        if !alias.type_params.is_empty() {
            return None;
        }
        let mut active = ActiveAliases::default();
        let source = self.operand(object, &mut active);
        let (name, _) = reference(&source)?;
        let original = ambient_records.get(name)?;
        let projected = self.record_operation(&alias.ty, &mut active)?;
        let fields = projected.record_fields()?;
        if fields.is_empty() {
            return None;
        }
        let members = fields
            .iter()
            .map(|field| {
                let name = field.string_name()?;
                let property = original.members.iter().find_map(|member| match member {
                    TsInterfaceMember::Property(property)
                        if property.name == name && property.computed_key.is_none() =>
                    {
                        Some(property)
                    }
                    _ => None,
                })?;
                let arms = match &field.ty {
                    TsTypeRef::Union(arms) => arms.as_slice(),
                    ty => std::slice::from_ref(ty),
                };
                let mut ty = union(
                    arms.iter()
                        .map(|arm| self.type_set_operand(arm, &mut active))
                        .collect(),
                );
                self.project_js_references(&mut ty, &mut active);
                Some(TsInterfaceMember::Property(TsPropertyDeclaration {
                    ty,
                    ..property.clone()
                }))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(TsInterfaceDeclaration {
            parents: Vec::new(),
            plain_record: false,
            implicit_index_signatures: false,
            structural_record: true,
            partial_projection: None,
            constructor_object_bounds: Vec::new(),
            type_constraints: Vec::new(),
            raw_record_constructor: true,
            alias: None,
            namespace: alias.namespace.clone(),
            name: alias.name.clone(),
            doc: alias.doc.clone(),
            type_params: Vec::new(),
            type_defaults: Vec::new(),
            members,
        })
    }

    /// Allows a checked value of the original type when the declared input
    /// only makes some of its fields optional.
    fn project_relaxed_record_inputs(&self, ty: &mut TsTypeRef) {
        if let TsTypeRef::Union(arms) = ty {
            let bases = arms
                .iter()
                .filter_map(|arm| self.relaxed_record_input_alternative(arm))
                .collect::<Vec<_>>();
            for base in bases {
                if !arms.contains(&base) {
                    arms.push(base);
                }
            }
        } else if let Some(base) = self.relaxed_record_input_alternative(ty) {
            *ty = TsTypeRef::Union(vec![ty.clone(), base]);
        }
    }

    fn relaxed_record_input_alternative(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        match ty {
            TsTypeRef::Callback {
                params,
                return_type,
            } => Some(TsTypeRef::Callback {
                params: params.clone(),
                return_type: Box::new(self.relaxed_record_base(return_type)?),
            }),
            TsTypeRef::Generic { name, args }
                if args.len() == 1
                    && self
                        .aliases
                        .get(name)
                        .is_some_and(has_trailing_tuple_argument) =>
            {
                // A trailing tuple item forwards the factory's return value
                // unchanged. Arbitrary generic parameters may be invariant.
                let arg = self.relaxed_record_input_alternative(&args[0])?;
                Some(TsTypeRef::Generic {
                    name: name.clone(),
                    args: vec![arg],
                })
            }
            _ => self.relaxed_record_base(ty),
        }
    }

    fn relaxed_record_base(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let TsTypeRef::Generic { name, args } = ty else {
            return None;
        };
        let alias = self.aliases.get(name)?;
        let TsTypeRef::Intersection(parts) = &alias.ty else {
            return None;
        };
        let [TsTypeRef::Omit { object, keys }, TsTypeRef::Record(replacements)] = parts.as_slice()
        else {
            return None;
        };
        let TsTypeRef::Generic {
            name,
            args: base_args,
        } = object.as_ref()
        else {
            return None;
        };
        let base = self.aliases.get(name)?;
        if args.len() != alias.type_params.len()
            || base_args.len() != base.type_params.len()
            || base_args.len() != alias.type_params.len()
            || !base_args
                .iter()
                .zip(&alias.type_params)
                .all(|(arg, param)| matches!(arg, TsTypeRef::Named(name) if name == param))
            || !self.is_open_dependent_record(base)
            || !self.is_open_dependent_record(alias)
        {
            return None;
        }
        let rename = base
            .type_params
            .iter()
            .cloned()
            .zip(base_args.iter().cloned())
            .collect();
        for (from, to) in base.type_constraints.iter().zip(&alias.type_constraints) {
            let mut from = from.clone();
            if let Some(from) = &mut from {
                substitute(from, &rename);
            }
            if &from != to {
                return None;
            }
        }
        let keys = self.record_keys(keys, &mut ActiveAliases::default())?;
        let replaced_keys = replacements
            .iter()
            .filter_map(TsRecordField::string_name)
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        if keys.is_empty() || keys != replaced_keys || keys.len() != replacements.len() {
            return None;
        }
        let mut body = base.ty.clone();
        substitute(&mut body, &rename);
        fn declares_same_value(ty: &TsTypeRef, replacement: &TsRecordField) -> bool {
            match ty {
                TsTypeRef::Record(fields) => fields.iter().any(|field| {
                    field.string_name() == replacement.string_name() && field.ty == replacement.ty
                }),
                TsTypeRef::Intersection(parts) => parts
                    .iter()
                    .any(|part| declares_same_value(part, replacement)),
                _ => false,
            }
        }
        replacements
            .iter()
            .all(|field| field.optional && declares_same_value(&body, field))
            .then(|| TsTypeRef::Generic {
                name: name.clone(),
                args: args.clone(),
            })
    }

    fn is_open_dependent_record(&self, alias: &TsTypeAliasDeclaration) -> bool {
        fn object_result(ty: &TsTypeRef) -> bool {
            match ty {
                TsTypeRef::Record(_)
                | TsTypeRef::HostRecord(_)
                | TsTypeRef::ProjectedRecord(_)
                | TsTypeRef::MappedRecord { .. }
                | TsTypeRef::Pick { .. }
                | TsTypeRef::Omit { .. } => true,
                TsTypeRef::Intersection(arms) => arms.iter().any(object_result),
                TsTypeRef::Conditional(condition) => {
                    match (&condition.then_type, &condition.else_type) {
                        (TsTypeRef::Never, other) | (other, TsTypeRef::Never) => {
                            object_result(other)
                        }
                        (then, otherwise) => object_result(then) && object_result(otherwise),
                    }
                }
                _ => false,
            }
        }
        alias.type_constraints.iter().flatten().any(|bound| {
            matches!(
                bound,
                TsTypeRef::Object
                    | TsTypeRef::Record(_)
                    | TsTypeRef::StringRecord(_)
                    | TsTypeRef::Named(_)
                    | TsTypeRef::Generic { .. }
            )
        }) && has_computation(&alias.ty, &self.computed)
            && object_result(&alias.ty)
    }

    fn dependent_record_union(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        let TsTypeRef::Generic { name, .. } = ty else {
            return None;
        };
        let alias = self.aliases.get(name)?;
        if !self.is_open_dependent_record(alias) && !is_projected_exclusive_record(&alias.ty) {
            return None;
        }
        let mut active = ActiveAliases::default();
        let mut union = self.operand(ty, &mut active);
        if union.record_presence_discriminant().is_none()
            && union.exclusive_record_cases().is_none()
        {
            return None;
        }
        self.project_js_references(&mut union, &mut active);
        Some(union)
    }

    fn uses_dependent_record(&self, ty: &TsTypeRef) -> bool {
        match ty {
            TsTypeRef::Generic { name, args } => {
                self.aliases
                    .get(name)
                    .is_some_and(|alias| self.is_open_dependent_record(alias))
                    || args.iter().any(|arg| self.uses_dependent_record(arg))
            }
            TsTypeRef::Union(arms) => arms.iter().any(|arm| self.uses_dependent_record(arm)),
            TsTypeRef::Callback { return_type, .. } => self.uses_dependent_record(return_type),
            _ => false,
        }
    }

    fn dependent_record_fields(&self, ty: &TsTypeRef) -> Option<Vec<TsRecordField>> {
        let TsTypeRef::Generic { name, .. } = ty else {
            return None;
        };
        let alias = self.aliases.get(name)?;
        let mapped_dictionary = is_conditional_mapped_dictionary(&alias.ty);
        if !self.is_open_dependent_record(alias) && !mapped_dictionary {
            return None;
        }
        let mut active = ActiveAliases::default();
        let resolved = self.operand(ty, &mut active);
        let mut fields = resolved.record_fields()?.to_vec();
        if fields
            .iter()
            .any(|field| field.private_symbol && !field.optional)
        {
            return None;
        }
        fields.retain(|field| !field.private_symbol);
        for field in &mut fields {
            self.materialize_computed_input(&mut field.ty, &mut active, &mut BTreeSet::new());
            if mapped_dictionary {
                let resolved = self.operand(&field.ty, &mut active);
                if resolved.string_templates().is_some() {
                    field.ty = resolved;
                }
            }
            self.project_js_references(&mut field.ty, &mut active);
        }
        (!fields.is_empty()).then_some(fields)
    }

    fn materialize_computed_input(
        &self,
        ty: &mut TsTypeRef,
        active: &mut ActiveAliases,
        ancestors: &mut BTreeSet<String>,
    ) {
        if let TsTypeRef::Generic { name, args } = &*ty {
            if let Some(source) = self.computed_properties.get(name) {
                if source.parameters.len() == args.len() {
                    // Preserve interfaces that already have a checked
                    // constructor for their specialized union fields.
                    if self.specialize_record_constructor(ty).is_some() {
                        return;
                    }
                    let parent = name.clone();
                    if ancestors.insert(parent.clone()) {
                        let replacements = source
                            .parameters
                            .iter()
                            .cloned()
                            .zip(args.iter().cloned())
                            .collect();
                        if self.satisfies_bounds(
                            &source.parameters,
                            &source.constraints,
                            &replacements,
                            active,
                        ) {
                            if let Some(mut fields) = self.record_fields(ty) {
                                for field in &mut fields {
                                    field.ty = self.operand(&field.ty, active);
                                    self.materialize_computed_input(
                                        &mut field.ty,
                                        active,
                                        ancestors,
                                    );
                                }
                                *ty = TsTypeRef::ProjectedRecord(fields);
                            }
                        }
                        ancestors.remove(&parent);
                    }
                    return;
                }
            }
        }
        if let Some(fields) = match ty {
            TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields) => Some(fields),
            _ => None,
        } {
            for field in fields {
                self.materialize_computed_input(&mut field.ty, active, ancestors);
            }
        } else if let TsTypeRef::Union(arms) = ty {
            for arm in arms {
                self.materialize_computed_input(arm, active, ancestors);
            }
        } else if let TsTypeRef::StringRecord(value) = ty {
            self.materialize_computed_input(value, active, ancestors);
        } else if matches!(ty, TsTypeRef::Generic { name, .. }
        if self.aliases.get(name).is_some_and(|alias| matches!(
            alias.ty, TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
        ))) {
            let resolved = self.operand(ty, active);
            if matches!(
                resolved,
                TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
            ) {
                *ty = resolved;
            }
        }
    }

    fn specialize_record_constructor(&self, ty: &TsTypeRef) -> Option<Vec<TsRecordField>> {
        let TsTypeRef::Generic { name, args } = ty else {
            return None;
        };
        let source = self.computed_properties.get(name)?;
        let mut fields = self.nominal_record_fields(ty)?;
        let mut active = ActiveAliases::default();
        let replacements = source
            .parameters
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        if args.len() != source.parameters.len()
            || !self.satisfies_bounds(
                &source.parameters,
                &source.constraints,
                &replacements,
                &mut active,
            )
        {
            return None;
        }
        for field in &mut fields {
            self.normalize(&mut field.ty, &mut active);
            if let Some(resolved) = self.materialize_record_union(&field.ty, &mut active) {
                field.ty = resolved;
            }
        }
        if !fields
            .iter()
            .any(|field| super::host_record_properties::has_optional_method_record_union(&field.ty))
        {
            return None;
        }
        for field in &mut fields {
            let mut resolved = self.operand(&field.ty, &mut active);
            if let TsTypeRef::Callback { return_type, .. }
            | TsTypeRef::MethodCallback { return_type, .. } = &mut resolved
            {
                **return_type = self.operand(return_type, &mut active);
                field.ty = resolved;
            }
            self.project_js_references(&mut field.ty, &mut active);
        }
        Some(fields)
    }

    fn materialize_record_union(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let TsTypeRef::Generic { name, args } = ty else {
            return None;
        };
        let alias = self.aliases.get(name)?;
        if alias.type_params.len() != args.len()
            || !super::host_record_properties::has_optional_method_record_union(&alias.ty)
        {
            return None;
        }
        let replacements = alias
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        if !self.satisfies_bounds(
            &alias.type_params,
            &alias.type_constraints,
            &replacements,
            active,
        ) {
            return None;
        }
        let mut body = alias.ty.clone();
        substitute(&mut body, &replacements);
        self.normalize(&mut body, active);
        Some(body)
    }

    fn project_alias_properties(&self, ty: &TsTypeRef) -> Vec<TsPropertyDeclaration> {
        let TsTypeRef::Generic { name, args } = ty else {
            return Vec::new();
        };
        let Some(source) = self.computed_properties.get(name) else {
            return Vec::new();
        };
        if args.len() != source.parameters.len() {
            return Vec::new();
        }
        let replacements = source
            .parameters
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        let mut active = ActiveAliases::default();
        if !self.satisfies_bounds(
            &source.parameters,
            &source.constraints,
            &replacements,
            &mut active,
        ) {
            return Vec::new();
        }
        source
            .properties
            .iter()
            .filter_map(|original| {
                let mut property = original.clone();
                substitute(&mut property.ty, &replacements);
                self.normalize(&mut property.ty, &mut active);
                self.project_js_references(&mut property.ty, &mut active);
                // A resolved property can name a closed type whose own binding
                // represents a computed declaration.
                if has_computation(&property.ty, &self.open_computed) {
                    return None;
                }
                if let TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields) = &property.ty
                {
                    let record = TsTypeRef::Record(fields.clone());
                    property.ty =
                        self.variadic_function_result(record.clone(), &record, &mut active)?;
                }
                Some(property)
            })
            .collect()
    }

    fn project_intersection_properties(
        &self,
        alias: &TsTypeAliasDeclaration,
    ) -> Vec<TsPropertyDeclaration> {
        let mut active = with_upper_bounds(&alias.type_params, &alias.type_constraints);
        self.intersection_properties(&alias.ty, &mut active)
            .unwrap_or_default()
            .into_iter()
            .map(|mut field| {
                self.normalize(&mut field.ty, &mut active);
                self.project_js_references(&mut field.ty, &mut active);
                TsPropertyDeclaration {
                    name: field.name,
                    computed_key: None,
                    doc: None,
                    readonly: true,
                    optional: field.optional,
                    ty: field.ty,
                }
            })
            .collect()
    }

    // Keep a checked default application when an open computed factory type
    // cannot be represented. The original overload still contributes diagnostics.
    fn default_factory_method(&self, method: &TsMethodDeclaration) -> Option<TsMethodDeclaration> {
        if method.call_kind != TsCallKind::Method
            || method.type_params.is_empty()
            || method.type_defaults.iter().any(Option::is_none)
            || !method
                .params
                .iter()
                .any(|parameter| has_computation(&parameter.ty, &self.computed))
        {
            return None;
        }
        let mut active = ActiveAliases::default();
        let mut projected =
            self.instantiate_method(method, &[], &mut BTreeMap::new(), &mut active)?;
        let mut resolved_factory = false;
        for (original, parameter) in method.params.iter().zip(&mut projected.params) {
            if has_computation(&original.ty, &self.computed) {
                let mut open = self.operand(&original.ty, &mut active);
                self.project_js_references(&mut open, &mut active);
                if map_ts_type_to_terlan(&open).terlan_type.is_none() {
                    let mut resolved = self.operand(&parameter.ty, &mut active);
                    self.project_js_references(&mut resolved, &mut active);
                    if contains_variadic_factory(&resolved)
                        && map_ts_type_to_terlan(&resolved).terlan_type.is_some()
                    {
                        parameter.ty = resolved;
                        resolved_factory = true;
                    }
                }
            }
            self.project_js_references(&mut parameter.ty, &mut active);
        }
        self.project_js_references(&mut projected.return_type, &mut active);
        projected.partial = true;
        resolved_factory.then_some(projected)
    }

    fn project_method_query(&self, query: &mut TsCheckedMethodQuery, active: &mut ActiveAliases) {
        self.project_js_references(&mut query.receiver, active);
        for parameter in &mut query.method.params {
            self.project_js_references(&mut parameter.ty, active);
        }
        self.project_js_references(&mut query.method.return_type, active);
    }

    fn alias_input_measure<'a>(&'a self, mut input: &'a TsTypeRef) -> Option<(InputKind, usize)> {
        let mut seen = BTreeSet::new();
        while let TsTypeRef::Named(name) = input {
            let alias = self.aliases.get(name)?;
            if !alias.type_params.is_empty() || !seen.insert(name) {
                return None;
            }
            input = &alias.ty;
        }
        recursive_input(input)
    }

    fn proves_callable_domain(&self, ty: &TsTypeRef) -> bool {
        let mut active = ActiveAliases::default();
        let TsTypeRef::RestCallback {
            rest, return_type, ..
        } = self.operand(ty, &mut active)
        else {
            return false;
        };
        self.unrestricted_signature(&rest, &return_type, &mut active)
    }

    fn unrestricted_signature(
        &self,
        rest: &TsTypeRef,
        return_type: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> bool {
        self.rest_domain(rest, active).is_some()
            && matches!(
                self.operand(return_type, active),
                TsTypeRef::Any | TsTypeRef::Unknown
            )
    }

    fn rest_domain(&self, rest: &TsTypeRef, active: &mut ActiveAliases) -> Option<&'static str> {
        match self.rest_element(rest, active)? {
            TsTypeRef::Any => Some("std.js.Callable.AnyArguments"),
            TsTypeRef::Never => Some("std.js.Callable.NeverArguments"),
            _ => None,
        }
    }

    fn rest_element(&self, rest: &TsTypeRef, active: &mut ActiveAliases) -> Option<TsTypeRef> {
        let array = self.operand(rest, active);
        let array = match array {
            TsTypeRef::Tuple(tuple) | TsTypeRef::ReadonlyTuple(tuple) => {
                let [TsTupleElement { rest: true, ty, .. }] = tuple.as_slice() else {
                    return None;
                };
                self.operand(ty, active)
            }
            other => other,
        };
        let element = match &array {
            TsTypeRef::Array(element) | TsTypeRef::ReadonlyArray(element) => element.as_ref(),
            TsTypeRef::Generic { name, args }
                if (name == "Array" || name == "ReadonlyArray") && args.len() == 1 =>
            {
                &args[0]
            }
            _ => return None,
        };
        Some(self.operand(element, active))
    }

    fn project_js_references(&self, ty: &mut TsTypeRef, active: &mut ActiveAliases) {
        // Keep type-level operands intact until their conditions and utilities have resolved.
        if matches!(
            ty,
            TsTypeRef::Conditional(_)
                | TsTypeRef::MappedRecord { .. }
                | TsTypeRef::ConstructorUtility(..)
        ) {
            return;
        }
        if matches!(ty, TsTypeRef::Object) {
            *ty = TsTypeRef::Named("std.js.Object".into());
            return;
        }
        if matches!(ty, TsTypeRef::Unknown) {
            *ty = TsTypeRef::Named("std.js.Unknown".into());
            return;
        }
        if let TsTypeRef::Generic { args, .. } = ty {
            for argument in args {
                if let Some(raw) = raw_callback_nullish(argument) {
                    *argument = raw;
                }
            }
        }
        if let TsTypeRef::StringRecord(value) = ty {
            let mut stored = self
                .callback_nullish_type(value)
                .unwrap_or_else(|| value.as_ref().clone());
            let mut raw = self.operand(&stored, active);
            self.project_container_callables(&mut raw, active);
            let host_record =
                matches!(&stored, TsTypeRef::Named(name) if self.host_records.contains(name));
            if host_record || is_string_record_value(&raw) {
                self.project_js_references(&mut stored, active);
                *ty = TsTypeRef::Generic {
                    name: "std.js.Record".into(),
                    args: vec![stored],
                };
            } else if matches!(stored, TsTypeRef::Record(_) | TsTypeRef::HostRecord(_))
                || matches!(&stored, TsTypeRef::Union(arms)
                    if arms.iter().any(|arm| arm.record_fields().is_some()))
            {
                self.project_js_references(&mut stored, active);
                **value = stored;
            }
            return;
        }
        if let TsTypeRef::ReadonlyArray(value) = ty {
            let mut element = self
                .callback_nullish_type(value)
                .unwrap_or_else(|| value.as_ref().clone());
            let mut raw = self.operand(&element, active);
            self.project_container_callables(&mut raw, active);
            let recursive = matches!(value.as_ref(), TsTypeRef::Named(name)
                if self.aliases.get(name).is_some_and(|alias| alias.ty.is_recursive_union(name)));
            let raw_union = matches!(&raw, TsTypeRef::Union(arms)
            if arms.iter().all(|arm| match arm {
                TsTypeRef::StringRecord(item) => is_string_record_value(item),
                arm => is_string_record_value(arm),
            }));
            if is_string_record_value(&raw) || recursive || raw_union {
                self.project_js_references(&mut element, active);
                *ty = TsTypeRef::Generic {
                    name: "std.js.ReadonlyArray".into(),
                    args: vec![element],
                };
            }
            return;
        }
        if let Some(callback) = fixed_tuple_callback(ty) {
            *ty = callback;
        }
        if let TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } = ty
        {
            for param in params {
                if let Some(raw) = self.callback_nullish_type(param) {
                    *param = raw;
                } else if matches!(param, TsTypeRef::Named(_)) {
                    let mut resolved = self.operand(param, active);
                    if let TsTypeRef::StringRecord(value) = &resolved {
                        if !is_opaque_container_value(&self.operand(value, active)) {
                            continue;
                        }
                        self.project_js_references(&mut resolved, active);
                        *param = resolved;
                    }
                }
            }
            **return_type = self.callback_result_type(return_type);
        }
        if matches!(
            ty,
            TsTypeRef::Constructor(_) | TsTypeRef::RestCallback { .. }
        ) || reference(ty).is_some_and(|(name, _)| self.signatures.contains_key(name))
        {
            if let Some(projected) = self.variadic_reference(ty, active) {
                *ty = projected;
            }
        }
        ty.for_each_child_mut(|child| self.project_js_references(child, active));
        if let TsTypeRef::Union(arms) = ty {
            // All-record unions have their own constructor projection, which
            // retains optional fields and literal discriminants.
            if arms.iter().any(|arm| arm.record_fields().is_none()) {
                for arm in arms {
                    if let TsTypeRef::Record(fields) = arm {
                        if !fields.is_empty()
                            && fields.iter().all(|field| {
                                is_raw_record_key(field) && self.is_host_record_value(&field.ty)
                            })
                        {
                            *arm = TsTypeRef::HostRecord(std::mem::take(fields));
                        }
                    }
                }
            }
        }
    }

    fn project_container_callables(&self, value: &mut TsTypeRef, active: &mut ActiveAliases) {
        match value {
            TsTypeRef::Union(arms) => {
                for arm in arms {
                    self.project_container_callables(arm, active);
                }
            }
            TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements) => {
                for element in elements {
                    self.project_container_callables(&mut element.ty, active);
                }
            }
            TsTypeRef::Array(item) | TsTypeRef::ReadonlyArray(item) => {
                self.project_container_callables(item, active);
            }
            TsTypeRef::RestCallback { .. }
            | TsTypeRef::Constructor(_)
            | TsTypeRef::Named(_)
            | TsTypeRef::Generic { .. } => {
                if let Some(projected) = self.variadic_reference(value, active) {
                    *value = projected;
                }
            }
            _ => {}
        }
    }

    fn is_host_record_value(&self, ty: &TsTypeRef) -> bool {
        match ty {
            TsTypeRef::Primitive(primitive) => *primitive != TsPrimitiveType::Void,
            TsTypeRef::BrandedPrimitive { .. } | TsTypeRef::HostRecord(_) => true,
            TsTypeRef::Array(value) => self.is_host_record_value(value),
            TsTypeRef::Union(arms) => arms.iter().all(|arm| self.is_host_record_value(arm)),
            TsTypeRef::Callback { params, return_type }
            | TsTypeRef::MethodCallback { params, return_type } => {
                params.iter().all(|param| self.is_host_record_value(param))
                    && (**return_type == TsTypeRef::Primitive(TsPrimitiveType::Void)
                        || self.is_host_record_value(return_type))
            }
            _ => reference(ty).is_some_and(|(name, args)| {
                (name.starts_with("std.js.")
                    || self.interfaces.contains(name)
                    || self.host_records.contains(name)
                    || self.aliases.get(name).is_some_and(|alias| {
                        matches!(&alias.ty, TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements)
                            if elements.iter().any(|element| element.rest))
                    })) && args.iter().all(|arg| self.is_host_record_value(arg))
            }),
        }
    }

    /// A named callback has a direct function representation when its optional
    /// parameters can carry raw JavaScript undefined values.
    fn optional_callback(&self, method: &TsMethodDeclaration) -> Option<TsTypeRef> {
        if method.call_kind != TsCallKind::Call
            || !method.type_params.is_empty()
            || method.params.iter().any(|param| param.rest)
            || !method.params.iter().any(|param| param.optional)
        {
            return None;
        }
        let params = method
            .params
            .iter()
            .map(|param| {
                let ty = self
                    .callback_nullish_type(&param.ty)
                    .unwrap_or_else(|| param.ty.clone());
                if param.optional {
                    let mut arms = match ty {
                        TsTypeRef::Union(arms) => arms,
                        other => vec![other],
                    };
                    arms.push(TsTypeRef::Named("std.js.Undefined".into()));
                    union(arms)
                } else {
                    ty
                }
            })
            .collect();
        let return_type = self.callback_result_type(&method.return_type);
        Some(TsTypeRef::Callback {
            params,
            return_type: Box::new(return_type),
        })
    }

    fn raw_host_value(&self, value: &TsTypeRef, seen: &mut BTreeSet<String>) -> TsTypeRef {
        if let Some((name, args)) = reference(value) {
            if let Some(alias) = self.aliases.get(name) {
                if alias.type_params.len() == args.len()
                    && alias.type_constraints.iter().all(Option::is_none)
                    && !self.host_records.contains(name)
                    && alias.ty.string_literals().is_none()
                    && !alias.ty.is_recursive_union(name)
                    && seen.insert(name.into())
                {
                    let mut body = alias.ty.clone();
                    substitute(
                        &mut body,
                        &alias
                            .type_params
                            .iter()
                            .cloned()
                            .zip(args.iter().cloned())
                            .collect(),
                    );
                    let raw = self.raw_host_value(&body, seen);
                    seen.remove(name);
                    return if raw == body { value.clone() } else { raw };
                }
            }
        }
        match value {
            TsTypeRef::Null => TsTypeRef::Named("std.js.Null".into()),
            TsTypeRef::Undefined => TsTypeRef::Named("std.js.Undefined".into()),
            TsTypeRef::Unknown => TsTypeRef::Named("std.js.Unknown".into()),
            TsTypeRef::Object => TsTypeRef::Named("std.js.Object".into()),
            TsTypeRef::Union(arms) => union(
                arms.iter()
                    .map(|arm| self.raw_host_value(arm, seen))
                    .collect(),
            ),
            TsTypeRef::Callback { .. }
            | TsTypeRef::MethodCallback { .. }
            | TsTypeRef::Array(_)
            | TsTypeRef::ReadonlyArray(_)
            | TsTypeRef::Generic { .. } => {
                let mut raw = value.clone();
                raw.for_each_child_mut(|child| *child = self.raw_host_value(child, seen));
                raw
            }
            _ => value.clone(),
        }
    }

    fn callback_nullish_type(&self, ty: &TsTypeRef) -> Option<TsTypeRef> {
        // Follow plain aliases without re-evaluating computed types or expanding
        // recursive callback signatures during representation projection.
        let mut ty = std::borrow::Cow::Borrowed(ty);
        let mut seen = BTreeSet::new();
        loop {
            if let Some(raw) = raw_callback_nullish(&ty) {
                return Some(raw);
            }
            let (name, args) = reference(&ty)?;
            let alias = self.aliases.get(name)?;
            if alias.type_params.len() != args.len()
                || alias.type_constraints.iter().any(Option::is_some)
                || !seen.insert(name.to_owned())
            {
                return None;
            }
            let mut body = alias.ty.clone();
            substitute(
                &mut body,
                &alias
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect(),
            );
            // Recursive unions with callback arms can already have a checked
            // opaque host representation. Only unfold ordinary Option aliases.
            if matches!(body, TsTypeRef::Union(_))
                && !map_ts_type_to_terlan(&body)
                    .terlan_type
                    .is_some_and(|mapped| mapped.starts_with("Option["))
            {
                return None;
            }
            ty = std::borrow::Cow::Owned(body);
        }
    }

    fn callback_result_type(&self, ty: &TsTypeRef) -> TsTypeRef {
        if let Some(raw) = self.callback_nullish_type(ty) {
            return raw;
        }
        match ty {
            TsTypeRef::Union(arms) => union(
                arms.iter()
                    .map(|arm| self.callback_result_type(arm))
                    .collect(),
            ),
            TsTypeRef::Generic { name, args } if name == "Promise" && args.len() == 1 => {
                TsTypeRef::Generic {
                    name: name.clone(),
                    args: vec![self.callback_result_type(&args[0])],
                }
            }
            _ => ty.clone(),
        }
    }

    fn variadic_reference(&self, ty: &TsTypeRef, active: &mut ActiveAliases) -> Option<TsTypeRef> {
        let Some((name, _)) = reference(ty) else {
            return self.project_variadic_signature(ty, active);
        };
        if !active.variadic_signatures.insert(name.into()) {
            return None;
        }
        let projected = self.project_variadic_signature(ty, active);
        active.variadic_signatures.remove(name);
        projected
    }

    fn project_variadic_signature(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let (name, typed_name, rest, result) = match self.operand(ty, active) {
            TsTypeRef::RestCallback {
                rest, return_type, ..
            } => (
                "std.js.Callable.VariadicCallable",
                "std.js.Callable.VariadicFunction",
                *rest,
                *return_type,
            ),
            TsTypeRef::Constructor(constructor) if !constructor.is_abstract => {
                let [TsTupleElement {
                    rest: true,
                    ty: rest,
                    ..
                }] = constructor.params.as_slice()
                else {
                    return None;
                };
                (
                    "std.js.Callable.VariadicConstructor",
                    "std.js.Callable.VariadicConstructorOf",
                    rest.clone(),
                    constructor.instance,
                )
            }
            _ => return None,
        };
        let domain = self.rest_domain(&rest, active).or_else(|| {
            (self.rest_element(&rest, active) == Some(TsTypeRef::Unknown))
                .then_some("std.js.Callable.UnknownArguments")
        })?;
        let arguments = TsTypeRef::Named(domain.into());
        let resolved_result = self.operand(&result, active);
        let (name, args) = if matches!(resolved_result, TsTypeRef::Unknown) {
            (name, vec![arguments])
        } else {
            let result = if typed_name == "std.js.Callable.VariadicFunction" {
                self.variadic_function_result(result, &resolved_result, active)?
            } else {
                self.is_direct_variadic_result(&result, &resolved_result)
                    .then_some(result)?
            };
            (typed_name, vec![arguments, result])
        };
        Some(TsTypeRef::Generic {
            name: name.into(),
            args,
        })
    }

    fn is_direct_variadic_result(&self, result: &TsTypeRef, resolved: &TsTypeRef) -> bool {
        matches!(result, TsTypeRef::Named(name) if self.host_records.contains(name))
            || reference(resolved).is_some_and(|(name, _)| self.interfaces.contains(name))
            || (reference(result).is_some() && resolved.record_discriminant().is_some())
            || (is_variadic_result(result) && is_variadic_result(resolved))
    }

    fn variadic_function_result(
        &self,
        result: TsTypeRef,
        resolved: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        if self.is_direct_variadic_result(&result, resolved) {
            return Some(result);
        }
        let callback = match resolved {
            TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. } => Some(resolved.clone()),
            _ => fixed_tuple_callback(resolved),
        };
        if let Some(mut callback) = callback {
            self.project_js_references(&mut callback, active);
            return Some(callback);
        }
        if matches!(resolved, TsTypeRef::RestCallback { .. }) {
            return self.variadic_reference(&result, active);
        }
        if let TsTypeRef::Record(fields) = resolved {
            if !fields.is_empty() && fields.iter().all(is_raw_record_key) {
                let mut fields = fields.clone();
                for field in &mut fields {
                    let value = self.operand(&field.ty, active);
                    if matches!(
                        value,
                        TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
                    ) {
                        field.ty = value;
                    }
                    self.project_js_references(&mut field.ty, active);
                    if !self.is_host_record_value(&field.ty) {
                        return None;
                    }
                }
                return Some(TsTypeRef::HostRecord(fields));
            }
        }
        if let TsTypeRef::Union(members) = &result {
            if let [TsTypeRef::Undefined, present] | [present, TsTypeRef::Undefined] =
                members.as_slice()
            {
                if self.is_direct_variadic_result(present, &self.operand(present, active)) {
                    return Some(TsTypeRef::Generic {
                        name: "std.js.Callable.UndefinedOr".into(),
                        args: vec![present.clone()],
                    });
                }
            }
        }
        let TsTypeRef::Union(arms) = resolved else {
            return None;
        };
        // The union crosses the JavaScript boundary as-is. A single arm that
        // requires conversion makes the whole signature unavailable.
        let arms = arms
            .iter()
            .map(|arm| match arm {
                TsTypeRef::Null => Some(TsTypeRef::Named("std.js.Null".into())),
                TsTypeRef::Undefined => Some(TsTypeRef::Named("std.js.Undefined".into())),
                _ => self.variadic_function_result(arm.clone(), arm, active),
            })
            .collect::<Option<Vec<_>>>()?;
        Some(union(arms))
    }

    fn normalize(&self, ty: &mut TsTypeRef, active: &mut ActiveAliases) {
        if let TsTypeRef::Conditional(conditional) = ty {
            // Evaluate only the selected branch. The other one can use a type
            // operator outside the binding language.
            if let Some(mut selected) = self.select(conditional, active) {
                self.normalize(&mut selected, active);
                *ty = selected;
            }
            return;
        }
        if matches!(ty, TsTypeRef::MappedRecord { .. }) {
            if let Some(record) = self.record_operation(ty, active) {
                *ty = record;
            }
            return;
        }
        if let TsTypeRef::Intersection(parts) = ty {
            if let Some(record) = self.complementary_projections(parts, active) {
                *ty = record;
                return;
            }
        }
        let preserves_key_fields =
            matches!(ty, TsTypeRef::Record(fields) if string_key_record(fields));
        ty.for_each_child_mut(|child| self.normalize(child, active));
        if let TsTypeRef::Record(fields) = ty {
            if preserves_key_fields
                && fields
                    .iter()
                    .all(|field| field.ty == TsTypeRef::Primitive(TsPrimitiveType::String))
            {
                *ty = TsTypeRef::HostRecord(std::mem::take(fields));
                return;
            }
        }
        if let TsTypeRef::UnionFilter {
            members,
            constraint,
            keep_matches,
        } = ty
        {
            if let Some(result) = self.filter_union(members, constraint, *keep_matches, active) {
                *ty = result;
            }
            return;
        }
        if let TsTypeRef::Intersection(parts) = ty {
            if parts.contains(&TsTypeRef::Never) {
                *ty = TsTypeRef::Never;
                return;
            }
            parts.retain(|part| *part != TsTypeRef::Unknown);
            if parts.is_empty() {
                *ty = TsTypeRef::Unknown;
                return;
            }
            if let Some((first, rest)) = parts.split_first() {
                if rest.iter().all(|part| part == first) {
                    *ty = first.clone();
                    return;
                }
            }
            if let Some(callback) = self.callable_empty_intersection(parts, active) {
                *ty = callback;
                return;
            }
            if let Some(member) = self.proven_intersection_member(parts, active) {
                *ty = member;
                return;
            }
        }
        if let TsTypeRef::MethodQuery {
            receiver,
            member,
            args,
        } = ty
        {
            if let Some(specialized) =
                self.signature_query(receiver, member.as_deref(), args, active)
            {
                *ty = specialized.callback_type();
            }
            return;
        }
        if let TsTypeRef::ReturnType(value) = ty {
            if let TsTypeRef::Callback { return_type, .. }
            | TsTypeRef::MethodCallback { return_type, .. }
            | TsTypeRef::RestCallback { return_type, .. } = self.operand(value, active)
            {
                *ty = *return_type;
            }
            return;
        }
        if let TsTypeRef::TemplateLiteral { strings, holes } = ty {
            if let Some(expanded) = self.expand_template(strings, holes, active) {
                *ty = expanded;
            }
            return;
        }
        if let TsTypeRef::NoInfer(value) = ty {
            // A substituted concrete type no longer has an inference site.
            if concrete_no_infer_operand(value) {
                *ty = value.as_ref().clone();
            }
            return;
        }
        if matches!(ty, TsTypeRef::Indexed { .. }) {
            if active.index_depth >= MAX_TYPE_RECURSION_DEPTH {
                return;
            }
            active.index_depth += 1;
            if let Some(mut selected) = self.record_operation(ty, active) {
                if selected != *ty {
                    if has_indexed_access(&mut selected) {
                        self.normalize(&mut selected, active);
                    }
                    *ty = selected;
                }
            }
            active.index_depth -= 1;
            return;
        }
        if let Some(projected) = self.record_operation(ty, active) {
            *ty = projected;
            return;
        }
        if let TsTypeRef::Awaited(value) = ty {
            if let Some(result) = self.awaited_type(value, active) {
                *ty = result;
            }
            return;
        }
        if let TsTypeRef::ConstructorUtility(utility, arg) = ty {
            if let TsTypeRef::Constructor(constructor) = self.operand(arg, active) {
                *ty =
                    match utility {
                        TsConstructorUtility::Instance => constructor.instance,
                        TsConstructorUtility::Parameters => TsTypeRef::Tuple(
                            constructor
                                .params
                                .into_iter()
                                .flat_map(|parameter| match parameter {
                                    TsTupleElement {
                                        rest: true,
                                        ty:
                                            TsTypeRef::Tuple(elements)
                                            | TsTypeRef::ReadonlyTuple(elements),
                                        ..
                                    } => elements,
                                    parameter => vec![parameter],
                                })
                                .collect(),
                        ),
                    };
            }
            return;
        }
        if let TsTypeRef::RestCallback {
            rest,
            return_type,
            bivariant,
        } = ty
        {
            if let TsTypeRef::Tuple(parameters) | TsTypeRef::ReadonlyTuple(parameters) =
                rest.as_ref()
            {
                if parameters
                    .iter()
                    .all(|parameter| !parameter.optional && !parameter.rest)
                {
                    let params = parameters
                        .iter()
                        .map(|parameter| parameter.ty.clone())
                        .collect();
                    let return_type = return_type.clone();
                    *ty = if *bivariant {
                        TsTypeRef::MethodCallback {
                            params,
                            return_type,
                        }
                    } else {
                        TsTypeRef::Callback {
                            params,
                            return_type,
                        }
                    };
                    return;
                }
            }
        }
        if let Some((name, args)) = reference(ty) {
            if !args.is_empty() {
                if let Some(detail) = self
                    .incompatible_scalar_record_argument(name, args, active)
                    .or_else(|| self.incompatible_scalar_type_argument(name, args, active))
                {
                    *ty = TsTypeRef::Deferred {
                        reason: "ts_bindgen.unsupported_generic_constraint",
                        detail,
                    };
                    return;
                }
            }
            if self.computed.contains(name) && !self.host_records.contains(name) {
                if let Some(resolved) = self.expand(ty, active, false) {
                    if !(resolved.record_discriminant().is_some()
                        || super::host_record_properties::has_private_keys(&resolved)
                        || super::readonly_objects::object(&resolved).is_some()
                        || self.remapped_aliases.contains(name)
                        || has_computation_with(&resolved, &BTreeSet::new(), true)
                        || args.is_empty() && resolved.exclusive_record_cases().is_some())
                    {
                        *ty = resolved;
                    }
                }
            }
        }
        if let TsTypeRef::Union(members) = ty {
            let mut flat = Vec::new();
            for member in std::mem::take(members) {
                match member {
                    TsTypeRef::Union(nested) => flat.extend(nested),
                    other => flat.push(other),
                }
            }
            flat.retain(|member| *member != TsTypeRef::Never);
            *ty = match flat.len() {
                0 => TsTypeRef::Never,
                1 => flat.pop().unwrap(),
                _ => TsTypeRef::Union(flat),
            };
        }
    }

    fn callable_empty_intersection(
        &self,
        parts: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let mut substantive = parts.iter().filter(|part| {
            !self
                .record_fields(part)
                .is_some_and(|fields| fields.is_empty())
        });
        let callback = substantive.next()?;
        if substantive.next().is_some() {
            return None;
        }
        let callback = self.operand(callback, active);
        matches!(
            callback,
            TsTypeRef::Callback { .. }
                | TsTypeRef::MethodCallback { .. }
                | TsTypeRef::RestCallback { .. }
        )
        .then_some(callback)
    }

    fn proven_intersection_member(
        &self,
        parts: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let mixed = parts.iter().any(|part| {
            let TsTypeRef::Union(arms) = part else {
                return false;
            };
            arms.iter().any(|arm| {
                matches!(
                    arm,
                    TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
                )
            })
        });
        let is_value = |ty: &TsTypeRef| {
            matches!(
                ty,
                TsTypeRef::Callback { .. }
                    | TsTypeRef::MethodCallback { .. }
                    | TsTypeRef::StringLiteral(_)
                    | TsTypeRef::NumberLiteral(_)
                    | TsTypeRef::BooleanLiteral(_)
            ) || (mixed && matches!(ty, TsTypeRef::Record(_)))
        };
        let is_candidate = |ty: &TsTypeRef| {
            is_value(ty)
                || matches!(ty, TsTypeRef::Union(arms) if mixed && arms.iter().all(is_value))
        };
        let candidate = parts.iter().find(|part| {
            let has_candidate_shape =
                |ty: &TsTypeRef| is_value(ty) || (mixed && matches!(ty, TsTypeRef::Union(_)));
            has_candidate_shape(part)
                || reference(part).is_some_and(|(name, _)| {
                    self.aliases
                        .get(name)
                        .is_some_and(|alias| has_candidate_shape(&alias.ty))
                })
        })?;
        let value = self.operand(candidate, active);
        if !is_candidate(&value) {
            return None;
        }
        for part in parts.iter().filter(|part| *part != candidate) {
            let constraint = self.operand(part, active);
            if value != constraint && self.extends(&value, &constraint, active) != Some(true) {
                return None;
            }
        }
        Some(value)
    }

    pub(super) fn select(
        &self,
        conditional: &TsConditionalType,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let check = self.type_set_operand(&conditional.check, active);
        if conditional.distribute_over.is_some() {
            match &check {
                TsTypeRef::Never => return Some(TsTypeRef::Never),
                TsTypeRef::Union(_) | TsTypeRef::Deferred { .. } => return None,
                TsTypeRef::Named(name) if !name.contains('.') => return None,
                _ => {}
            }
            if reference(&check).is_some_and(|(name, _)| self.computed.contains(name)) {
                return None;
            }
        }
        let constraint = self.operand(&conditional.constraint, active);
        let inferred_names = conditional.inferred_names();
        if !inferred_names.is_empty() {
            let mut bindings = BTreeMap::new();
            if !self.match_pattern(&check, &constraint, active, &mut bindings)? {
                return Some(conditional.else_type.clone());
            }
            // An absent optional member supplies no inference candidate.
            // Unconstrained variables fall back to unknown after matching.
            if let (Some(pattern), Some(actual)) =
                (constraint.record_fields(), self.record_fields(&check))
            {
                for field in pattern.iter().filter(|field| field.optional) {
                    if let TsTypeRef::Infer { name, bound: None } = &field.ty {
                        if !actual.iter().any(|source| source.same_key(field)) {
                            bindings.entry(name.clone()).or_insert(TsTypeRef::Unknown);
                        }
                    }
                }
            }
            if !inferred_names
                .iter()
                .all(|name| bindings.contains_key(name))
            {
                return None;
            }
            let mut selected = conditional.then_type.clone();
            substitute(&mut selected, &bindings);
            return Some(selected);
        }
        let passes = if check.record_fields().is_some()
            && check.record_fields() == constraint.record_fields()
        {
            true
        } else {
            self.extends(&check, &constraint, active)?
        };
        Some(if passes {
            conditional.then_type.clone()
        } else {
            conditional.else_type.clone()
        })
    }

    /// Materializes a finite set of string keys for an operation on its members.
    fn finite_string_keys(&self, ty: &TsTypeRef, active: &mut ActiveAliases) -> Option<TsTypeRef> {
        if !matches!(
            ty,
            TsTypeRef::KeyOf(_) | TsTypeRef::StringKeys(_) | TsTypeRef::Intersection(_)
        ) {
            return None;
        }
        let keys = self.record_keys(ty, active)?;
        Some(structural_types::union(
            keys.into_iter().map(TsTypeRef::StringLiteral).collect(),
        ))
    }

    fn type_set_operand(&self, ty: &TsTypeRef, active: &mut ActiveAliases) -> TsTypeRef {
        let result = self.constraint_operand(ty, active);
        self.finite_string_keys(&result, active).unwrap_or(result)
    }

    fn filter_union(
        &self,
        members: &TsTypeRef,
        constraint: &TsTypeRef,
        keep_matches: bool,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let members = self.type_set_operand(members, active);
        let constraint = self.type_set_operand(constraint, active);
        if keep_matches
            && constraint == TsTypeRef::Primitive(TsPrimitiveType::String)
            && matches!(
                members,
                TsTypeRef::KeyOf(_) | TsTypeRef::StringKeys(_) | TsTypeRef::Intersection(_)
            )
        {
            if let Some(domain) = self.string_key_domain(&members, active) {
                return Some(match domain {
                    RecordKeys::All => constraint,
                    RecordKeys::Finite(keys) => {
                        union(keys.into_iter().map(TsTypeRef::StringLiteral).collect())
                    }
                });
            }
        }
        let members = match &members {
            TsTypeRef::Never => return Some(TsTypeRef::Never),
            TsTypeRef::Union(members) => members.as_slice(),
            _ => std::slice::from_ref(&members),
        };
        let mut retained = Vec::new();
        for member in members {
            // Conditional types with an `any` source can select both branches.
            if *member == TsTypeRef::Any {
                return None;
            }
            let matches = *member == constraint || self.extends(member, &constraint, active)?;
            if matches == keep_matches {
                retained.push(member.clone());
            }
        }
        Some(structural_types::union(retained))
    }

    fn constructor_extends(
        &self,
        check: &TsConstructorType,
        constraint: &TsConstructorType,
        active: &mut ActiveAliases,
    ) -> Option<bool> {
        if check.is_abstract && !constraint.is_abstract {
            return Some(false);
        }
        let [rest] = constraint.params.as_slice() else {
            return None;
        };
        (rest.rest && self.unrestricted_signature(&rest.ty, &constraint.instance, active))
            .then_some(true)
    }

    fn extends(
        &self,
        check: &TsTypeRef,
        constraint: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<bool> {
        use TsTypeRef::*;
        match (check, constraint) {
            (Never, _) => Some(true),
            (KeyOf(object) | StringKeys(object), Never) => {
                let object = self.operand(object, active);
                if matches!(object, StringRecord(_)) {
                    Some(false)
                } else if matches!(check, KeyOf(_)) {
                    self.record_fields(&object)
                        .map(|fields| fields.is_empty())
                        .or_else(|| self.record_keys(check, active).map(|keys| keys.is_empty()))
                } else {
                    self.record_keys(check, active).map(|keys| keys.is_empty())
                }
            }
            (
                Primitive(_)
                | BrandedPrimitive { .. }
                | StringLiteral(_)
                | NumberLiteral(_)
                | BooleanLiteral(_)
                | Null
                | Undefined
                | Array(_)
                | ReadonlyArray(_)
                | Tuple(_)
                | ReadonlyTuple(_)
                | Record(_)
                | ProjectedRecord(_)
                | Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. }
                | Constructor(_)
                | ConstructorType,
                Never,
            ) => Some(false),
            (Deferred { .. } | UnresolvedGenericArguments(_), Unknown) => None,
            (value, Unknown)
                if reference(value).is_some_and(|(name, _)| name.contains(".unresolved.")) =>
            {
                None
            }
            (_, Unknown) => Some(true),
            (
                Primitive(_) | StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_) | Null
                | Undefined,
                Object
                | CallableBound
                | Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | Constructor(_)
                | ConstructorType,
            ) => Some(false),
            (
                Array(_) | ReadonlyArray(_) | Tuple(_) | ReadonlyTuple(_) | Record(_)
                | ProjectedRecord(_) | StringRecord(_),
                Object,
            ) => Some(true),
            (Named(name) | Generic { name, .. }, Object) if self.interfaces.contains(name) => {
                Some(true)
            }
            (
                Named(name) | Generic { name, .. },
                Primitive(
                    TsPrimitiveType::String
                    | TsPrimitiveType::Number
                    | TsPrimitiveType::Boolean
                    | TsPrimitiveType::BigInt,
                )
                | StringLiteral(_)
                | NumberLiteral(_)
                | BooleanLiteral(_),
            ) if self.interfaces.contains(name) && !self.aliases.contains_key(name) => Some(false),
            (Union(items), _) => combine(
                items
                    .iter()
                    .map(|item| self.extends(item, constraint, active)),
                true,
            ),
            (_, Union(items)) => combine(
                items.iter().map(|item| self.extends(check, item, active)),
                false,
            ),
            (_, Intersection(parts)) => {
                if active.record_depth >= MAX_TYPE_RECURSION_DEPTH {
                    return None;
                }
                active.record_depth += 1;
                let object_bound = active.preserve_object_bounds && parts.contains(&Object);
                let matched = combine(
                    parts.iter().map(|part| {
                        let part = self.operand(part, active);
                        if object_bound {
                            if let Some(fields) = part.record_fields() {
                                return self.match_record_fields(
                                    check,
                                    fields,
                                    active,
                                    &mut BTreeMap::new(),
                                    false,
                                );
                            }
                        }
                        self.extends(check, &part, active)
                    }),
                    true,
                );
                active.record_depth -= 1;
                matched
            }
            (Intersection(parts), _) => {
                if active.preserve_object_bounds && parts.contains(&Object) {
                    if let Some(fields) = constraint.record_fields() {
                        if self.record_fields(check).is_some() {
                            return self.match_record(check, fields, active, &mut BTreeMap::new());
                        }
                    }
                }
                if active.record_depth >= MAX_TYPE_RECURSION_DEPTH {
                    return None;
                }
                active.record_depth += 1;
                // Each conjunct is an upper bound of the value. A single
                // conjunct can prove the bound, while several distinct fields
                // might be needed to prove a structural bound.
                let proven = parts.iter().any(|part| {
                    let part = self.operand(part, active);
                    part == *constraint || self.extends(&part, constraint, active) == Some(true)
                });
                active.record_depth -= 1;
                proven.then_some(true)
            }
            (
                _,
                Array(_) | ReadonlyArray(_) | Tuple(_) | ReadonlyTuple(_) | Record(_)
                | ProjectedRecord(_),
            ) => self.match_pattern(check, constraint, active, &mut BTreeMap::new()),
            (Record(fields) | ProjectedRecord(fields), StringRecord(value)) => {
                self.match_index_signature(fields, value, active)
            }
            (Unknown, StringRecord(_)) => Some(false),
            (StringRecord(actual), StringRecord(expected)) => {
                let actual = self.operand(actual, active);
                let expected = self.operand(expected, active);
                if actual == expected {
                    Some(true)
                } else {
                    self.extends(&actual, &expected, active)
                }
            }
            (Record(_) | ProjectedRecord(_), Named(_) | Generic { .. }) => {
                if active.record_depth >= MAX_TYPE_RECURSION_DEPTH {
                    return None;
                }
                let fields = self.structural_record_fields(constraint)?;
                active.record_depth += 1;
                let matched = self.match_record(check, &fields, active, &mut BTreeMap::new());
                active.record_depth -= 1;
                matched
            }
            (
                StringLiteral(_) | Primitive(TsPrimitiveType::String),
                KeyOf(object) | StringKeys(object),
            ) => {
                if matches!(self.operand(object, active), StringRecord(_)) {
                    return Some(true);
                }
                match check {
                    StringLiteral(key) => self
                        .record_keys(&StringKeys(object.clone()), active)
                        .map(|keys| keys.contains(key)),
                    _ => self.record_keys(constraint, active).map(|_| false),
                }
            }
            (StringLiteral(value), TemplateLiteral { .. }) => {
                match match_template(value, constraint) {
                    TemplateMatch::Matched(_) => Some(true),
                    TemplateMatch::Rejected => Some(false),
                    TemplateMatch::Unknown => None,
                }
            }
            (Primitive(TsPrimitiveType::String), TemplateLiteral { strings, .. })
                if strings.iter().any(|part| !part.is_empty()) =>
            {
                Some(false)
            }
            (Constructor(check), Constructor(constraint)) => {
                self.constructor_extends(check, constraint, active)
            }
            (Named(actual), Named(bound)) if super::browser_heritage::extends(actual, bound) => {
                Some(true)
            }
            (Named(actual), Named(bound))
                if actual == bound
                    && (self.interfaces.contains(actual)
                        || self.record_fields(check).is_some()) =>
            {
                Some(true)
            }
            (Named(_) | Generic { .. }, Named(_) | Generic { .. }) => {
                if active.record_depth >= MAX_TYPE_RECURSION_DEPTH {
                    return None;
                }
                self.structural_record_fields(check)?;
                let fields = self.structural_record_fields(constraint)?;
                active.record_depth += 1;
                let matched = self.match_record(check, &fields, active, &mut BTreeMap::new());
                active.record_depth -= 1;
                matched
            }
            (
                Named(name),
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
            ) if super::browser_heritage::non_callable(name) => Some(false),
            (
                Array(_) | ReadonlyArray(_) | Tuple(_) | ReadonlyTuple(_),
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
            ) => Some(false),
            (
                Generic { name, .. },
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
            ) if matches!(name.as_str(), "std.js.Array" | "std.js.ReadonlyArray")
                || super::browser_heritage::non_callable(name) =>
            {
                Some(false)
            }
            (
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
                ConstructorType | Constructor(_),
            )
            | (
                ConstructorType | Constructor(_),
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
            ) => Some(false),
            (
                Callback {
                    params,
                    return_type,
                }
                | MethodCallback {
                    params,
                    return_type,
                },
                Callback {
                    params: expected_params,
                    return_type: expected_return,
                }
                | MethodCallback {
                    params: expected_params,
                    return_type: expected_return,
                },
            ) => {
                if params.len() > expected_params.len() {
                    return Some(false);
                }
                let bivariant = matches!(constraint, MethodCallback { .. });
                let arguments = params
                    .iter()
                    .zip(expected_params)
                    .map(|(actual, expected)| {
                        let actual = self.operand(actual, active);
                        let expected = self.operand(expected, active);
                        if actual == expected {
                            return Some(true);
                        }
                        let contravariant = self.extends(&expected, &actual, active);
                        if bivariant && contravariant != Some(true) {
                            combine(
                                [contravariant, self.extends(&actual, &expected, active)]
                                    .into_iter(),
                                false,
                            )
                        } else {
                            contravariant
                        }
                    });
                if !combine(arguments, true)? {
                    return Some(false);
                }
                let actual = self.operand(return_type, active);
                let expected = self.operand(expected_return, active);
                if actual == expected || expected == Primitive(TsPrimitiveType::Void) {
                    Some(true)
                } else {
                    self.extends(&actual, &expected, active)
                }
            }
            (
                Callback {
                    params,
                    return_type,
                }
                | MethodCallback {
                    params,
                    return_type,
                },
                RestCallback {
                    rest,
                    return_type: expected,
                    bivariant,
                },
            ) => {
                let argument = self.rest_element(rest, active)?;
                // A homogeneous rest parameter can supply each fixed slot.
                // Compare arguments contravariantly and the result covariantly.
                if argument != Any
                    && !combine(
                        params.iter().map(|parameter| {
                            let parameter = self.operand(parameter, active);
                            if parameter == argument || parameter == Any {
                                Some(true)
                            } else {
                                let contravariant = self.extends(&argument, &parameter, active);
                                if *bivariant && contravariant != Some(true) {
                                    combine(
                                        [
                                            contravariant,
                                            self.extends(&parameter, &argument, active),
                                        ]
                                        .into_iter(),
                                        false,
                                    )
                                } else {
                                    contravariant
                                }
                            }
                        }),
                        true,
                    )?
                {
                    return Some(false);
                }
                let actual = self.operand(return_type, active);
                let expected = self.operand(expected, active);
                if actual == expected || expected == Any {
                    Some(true)
                } else {
                    self.extends(&actual, &expected, active)
                }
            }
            (
                RestCallback { .. } | PredicateCallback { .. },
                RestCallback {
                    rest, return_type, ..
                },
            ) => self
                .unrestricted_signature(rest, return_type, active)
                .then_some(true),
            (
                Primitive(_)
                | BrandedPrimitive { .. }
                | StringLiteral(_)
                | NumberLiteral(_)
                | BooleanLiteral(_)
                | Null
                | Undefined
                | Record(_)
                | ProjectedRecord(_),
                Callback { .. }
                | MethodCallback { .. }
                | RestCallback { .. }
                | PredicateCallback { .. },
            ) => Some(false),
            _ => scalar_extends(check, constraint),
        }
    }

    fn operand(&self, ty: &TsTypeRef, active: &mut ActiveAliases) -> TsTypeRef {
        if let Some(expanded) = self.expand(ty, active, true) {
            return expanded;
        }
        if let Some((name, args)) = reference(ty) {
            if let Some((params, signature)) = self.signatures.get(name) {
                if params.len() == args.len() {
                    let mut signature = signature.clone();
                    substitute(
                        &mut signature,
                        &params.iter().cloned().zip(args.iter().cloned()).collect(),
                    );
                    return signature;
                }
            }
        }
        let mut result = ty.clone();
        if let TsTypeRef::Union(members) = &mut result {
            for member in members {
                *member = self.operand(member, active);
            }
        }
        self.normalize(&mut result, active);
        result
    }

    fn expand(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
        operand: bool,
    ) -> Option<TsTypeRef> {
        let (name, args) = reference(ty)?;
        let alias = self.aliases.get(name)?;
        if alias.type_params.len() != args.len() {
            return None;
        }
        let measure = args
            .first()
            .and_then(|input| self.alias_input_measure(input));
        // A recursive alias can re-enter on a smaller input of the same kind.
        // Keep a depth limit in addition to proving progress at each call.
        let previous = active.aliases.get(name).copied();
        if let Some(frame) = previous {
            let smaller = matches!((measure, frame.measure),
                (Some((current_kind, current)), Some((previous_kind, previous)))
                    if current_kind == previous_kind && current < previous);
            // `never` is smaller than any of the measured concrete inputs.
            // It carries no measure of its own, so it cannot admit re-entry.
            let bottom = args.first() == Some(&TsTypeRef::Never) && frame.measure.is_some();
            if !(smaller || bottom) || frame.depth >= MAX_TYPE_RECURSION_DEPTH {
                return None;
            }
        }
        active.aliases.insert(
            name.into(),
            AliasFrame {
                measure,
                depth: previous.map_or(0, |frame| frame.depth + 1),
            },
        );
        let result = self.instantiate_alias(alias, args, active).map(|mut body| {
            if operand {
                self.operand(&body, active)
            } else {
                self.normalize(&mut body, active);
                body
            }
        });
        if let Some(previous) = previous {
            active.aliases.insert(name.into(), previous);
        } else {
            active.aliases.remove(name);
        }
        result
    }

    fn instantiate_alias(
        &self,
        alias: &TsTypeAliasDeclaration,
        args: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let forwards_values = !has_computation(&alias.ty, &BTreeSet::new());
        let replacements: BTreeMap<_, _> = alias
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().map(|arg| {
                // Computed aliases still distribute named unions. Plain
                // wrappers can retain the checked identity of a record union.
                let shape = self.operand(arg, active);
                if let Some(keys) = self.finite_string_keys(&shape, active) {
                    return keys;
                }
                match shape {
                    shape @ TsTypeRef::Union(_)
                        if !forwards_values || shape.record_discriminant().is_none() =>
                    {
                        shape
                    }
                    TsTypeRef::Never => shape,
                    _ => arg.clone(),
                }
            }))
            .collect();
        if !self.satisfies_bounds(
            &alias.type_params,
            &alias.type_constraints,
            &replacements,
            active,
        ) {
            return None;
        }
        let mut body = alias.ty.clone();
        substitute(&mut body, &replacements);
        Some(body)
    }

    fn satisfies_bounds(
        &self,
        parameters: &[String],
        constraints: &[Option<TsTypeRef>],
        replacements: &BTreeMap<String, TsTypeRef>,
        active: &mut ActiveAliases,
    ) -> bool {
        for (name, constraint) in parameters.iter().zip(constraints) {
            if let Some(mut constraint) = constraint.clone() {
                substitute(&mut constraint, replacements);
                let bound = self.constraint_operand(&constraint, active);
                let actual = self.constraint_operand(&replacements[name], active);
                let parameter_meets_bound = matches!((&actual, &bound),
                    (TsTypeRef::Named(parameter), TsTypeRef::Primitive(kind))
                        if active.scalar_bounds.get(parameter) == Some(kind));
                if !parameter_meets_bound
                    && actual != bound
                    && self.extends(&actual, &bound, active) != Some(true)
                    && !self.upper_bound_implies(&actual, &bound, active)
                {
                    return false;
                }
            }
        }
        true
    }

    fn upper_bound_implies(
        &self,
        actual: &TsTypeRef,
        bound: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> bool {
        let (parameter, index) = match actual {
            TsTypeRef::Named(parameter) => (parameter, None),
            TsTypeRef::Indexed { object, index } => {
                let TsTypeRef::Named(parameter) = object.as_ref() else {
                    return false;
                };
                (parameter, Some(index))
            }
            _ => return false,
        };
        let Some(upper) = active.upper_bounds.remove(parameter) else {
            return false;
        };
        let projected;
        let proof = if let Some(index) = index {
            projected = TsTypeRef::Indexed {
                object: Box::new(upper.clone()),
                index: index.clone(),
            };
            &projected
        } else {
            &upper
        };
        let resolved = self.constraint_operand(proof, active);
        let implied = resolved == *bound || self.extends(&resolved, bound, active) == Some(true);
        active.upper_bounds.insert(parameter.clone(), upper);
        implied
    }

    fn constraint_operand(&self, ty: &TsTypeRef, active: &mut ActiveAliases) -> TsTypeRef {
        let result = self.operand(ty, active);
        // An indexed projection can select a named type without expanding it.
        if result != *ty && reference(&result).is_some() {
            self.operand(&result, active)
        } else {
            result
        }
    }

    fn incompatible_scalar_record_argument(
        &self,
        name: &str,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<String> {
        let alias = self.aliases.get(name)?;
        let bounds = if super::host_record_properties::open_optional_record_union(alias) {
            alias
                .type_constraints
                .iter()
                .map(|constraint| match constraint {
                    Some(TsTypeRef::Primitive(kind)) => Some(*kind),
                    _ => None,
                })
                .collect::<Vec<_>>()
        } else {
            self.scalar_record_bounds(alias, active)?
                .into_iter()
                .map(Some)
                .collect()
        };
        for ((parameter, bound), argument) in alias.type_params.iter().zip(bounds).zip(arguments) {
            let Some(bound) = bound else {
                continue;
            };
            let actual = self.operand(argument, active);
            let bound = TsTypeRef::Primitive(bound);
            if self.extends(&actual, &bound, active) == Some(false) {
                return Some(format!(
                    "type argument for {parameter} does not satisfy the bound {bound:?}"
                ));
            }
        }
        None
    }

    fn incompatible_scalar_type_argument(
        &self,
        name: &str,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<String> {
        let alias = self.aliases.get(name)?;
        if alias.type_params.len() != arguments.len() {
            return None;
        }
        let scalar_bounds = alias
            .type_params
            .iter()
            .zip(&alias.type_constraints)
            .zip(arguments)
            .filter_map(|((name, bound), argument)| {
                if !matches!(
                    argument,
                    TsTypeRef::Primitive(_)
                        | TsTypeRef::StringLiteral(_)
                        | TsTypeRef::NumberLiteral(_)
                        | TsTypeRef::BooleanLiteral(_)
                        | TsTypeRef::Null
                        | TsTypeRef::Undefined
                ) {
                    return None;
                }
                Some((name, bound.as_ref()?, argument))
            })
            .collect::<Vec<_>>();
        if scalar_bounds.is_empty() || !active.scalar_constraint_checks.insert(name.into()) {
            return None;
        }
        let replacements = alias
            .type_params
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        let error = scalar_bounds
            .into_iter()
            .find_map(|(parameter, bound, argument)| {
                let mut bound = bound.clone();
                substitute(&mut bound, &replacements);
                // The normalized record may omit an explicit object conjunct.
                let excludes_primitives = self.requires_object(&bound, &mut BTreeSet::new());
                (excludes_primitives || {
                    let bound = self.constraint_operand(&bound, active);
                    self.extends(argument, &bound, active) == Some(false)
                })
                .then(|| {
                    format!("type argument for {parameter} does not satisfy its declared bound")
                })
            });
        active.scalar_constraint_checks.remove(name);
        error
    }

    fn requires_object(&self, bound: &TsTypeRef, active: &mut BTreeSet<String>) -> bool {
        match bound {
            TsTypeRef::Object => true,
            TsTypeRef::Intersection(parts) => {
                parts.iter().any(|part| self.requires_object(part, active))
            }
            TsTypeRef::Union(parts) => parts.iter().all(|part| self.requires_object(part, active)),
            other => {
                let Some((name, args)) = reference(other) else {
                    return false;
                };
                let Some(alias) = self.aliases.get(name) else {
                    return false;
                };
                if alias.type_params.len() != args.len() || !active.insert(name.to_owned()) {
                    return false;
                }
                let mut target = alias.ty.clone();
                substitute(
                    &mut target,
                    &alias
                        .type_params
                        .iter()
                        .cloned()
                        .zip(args.iter().cloned())
                        .collect(),
                );
                let required = self.requires_object(&target, active);
                active.remove(name);
                required
            }
        }
    }
}

fn has_trailing_tuple_argument(alias: &TsTypeAliasDeclaration) -> bool {
    let [parameter] = alias.type_params.as_slice() else {
        return false;
    };
    let (TsTypeRef::Tuple(items) | TsTypeRef::ReadonlyTuple(items)) = &alias.ty else {
        return false;
    };
    let Some((last, prefix)) = items.split_last() else {
        return false;
    };
    !last.rest
        && !last.optional
        && last.ty == TsTypeRef::Named(parameter.clone())
        && prefix.iter().all(|item| match &item.ty {
            TsTypeRef::Primitive(TsPrimitiveType::String) => !item.rest,
            TsTypeRef::Array(value) | TsTypeRef::ReadonlyArray(value) => {
                item.rest && **value == TsTypeRef::Primitive(TsPrimitiveType::String)
            }
            _ => false,
        })
}

/// An alias with a projected readonly array arm describes a raw JavaScript
/// value. A caller using that alias has no outer Option adapter.
fn preserve_readonly_union_nullish(ty: &mut TsTypeRef) {
    let TsTypeRef::Union(arms) = ty else {
        return;
    };
    if arms.iter().any(|arm| {
        matches!(arm, TsTypeRef::Generic { name, args }
            if name == "std.js.ReadonlyArray" && matches!(args.as_slice(), [TsTypeRef::Union(_)]))
    }) {
        if let Some(raw) = raw_callback_nullish(ty) {
            *ty = raw;
        }
    }
}

/// A function value crosses the JavaScript boundary directly. Its nullable
/// arguments and result use raw host values instead of Terlan Option tags.
fn raw_callback_nullish(ty: &TsTypeRef) -> Option<TsTypeRef> {
    use TsTypeRef::*;
    match ty {
        Null => Some(Named("std.js.Null".into())),
        Undefined => Some(Named("std.js.Undefined".into())),
        Union(arms) => {
            let mapped = arms.iter().map(raw_callback_nullish).collect::<Vec<_>>();
            if !mapped.iter().any(Option::is_some) {
                return None;
            }
            if arms.contains(&Unknown) && !arms.contains(&Any) {
                return Some(Unknown);
            }
            Some(Union(
                mapped
                    .into_iter()
                    .zip(arms)
                    .map(|(raw, arm)| raw.unwrap_or_else(|| arm.clone()))
                    .collect(),
            ))
        }
        _ => None,
    }
}

fn fixed_tuple_callback(ty: &TsTypeRef) -> Option<TsTypeRef> {
    let TsTypeRef::RestCallback {
        rest,
        return_type,
        bivariant,
    } = ty
    else {
        return None;
    };
    let (TsTypeRef::Tuple(parameters) | TsTypeRef::ReadonlyTuple(parameters)) = rest.as_ref()
    else {
        return None;
    };
    if parameters.iter().any(|parameter| parameter.rest) {
        return None;
    }
    let params = parameters
        .iter()
        .map(|parameter| {
            if parameter.optional {
                union(vec![parameter.ty.clone(), TsTypeRef::Undefined])
            } else {
                parameter.ty.clone()
            }
        })
        .collect();
    let return_type = return_type.clone();
    Some(if *bivariant {
        TsTypeRef::MethodCallback {
            params,
            return_type,
        }
    } else {
        TsTypeRef::Callback {
            params,
            return_type,
        }
    })
}

fn is_variadic_result(result: &TsTypeRef) -> bool {
    match result {
        TsTypeRef::Primitive(
            TsPrimitiveType::String
            | TsPrimitiveType::Number
            | TsPrimitiveType::Boolean
            | TsPrimitiveType::BigInt,
        )
        | TsTypeRef::Named(_)
        | TsTypeRef::BrandedPrimitive { .. } => true,
        TsTypeRef::Generic { args, .. } => args.iter().all(is_variadic_result),
        TsTypeRef::Intersection(parts) => {
            host_intersection_operands(parts) && parts.iter().all(is_variadic_result)
        }
        TsTypeRef::Array(item) => is_variadic_result(item),
        _ => false,
    }
}

fn contains_variadic_factory(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Generic { name, .. } => name == "std.js.Callable.VariadicFunction",
        TsTypeRef::Array(item) => contains_variadic_factory(item),
        TsTypeRef::Union(arms) => arms.iter().any(contains_variadic_factory),
        _ => false,
    }
}

fn is_opaque_container_value(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Unknown | TsTypeRef::Object => true,
        TsTypeRef::Generic { args, .. } => args.iter().all(is_opaque_container_value),
        TsTypeRef::Array(item) | TsTypeRef::ReadonlyArray(item) => is_opaque_container_value(item),
        _ => is_variadic_result(ty),
    }
}

fn is_string_record_value(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => {
            params.iter().all(is_string_record_value)
                && (matches!(
                    return_type.as_ref(),
                    TsTypeRef::Primitive(TsPrimitiveType::Void)
                ) || is_string_record_value(return_type))
        }
        TsTypeRef::ReceiverCallback {
            receiver,
            params,
            rest,
            return_type,
        } => super::receiver_functions::host_type_arguments(
            receiver,
            params,
            rest.as_deref(),
            return_type,
        )
        .is_some(),
        // The projected function is stored directly in JavaScript. Its type
        // arguments describe its signature and require no storage conversion.
        TsTypeRef::Generic { name, .. } if name == "std.js.Callable.VariadicFunction" => true,
        TsTypeRef::Array(item) => match item.as_ref() {
            // A mutable array does not adapt its elements on read or write.
            // A union that would become an Option needs an explicit raw view.
            TsTypeRef::Union(arms) => arms.iter().all(|arm| {
                !matches!(arm, TsTypeRef::Null | TsTypeRef::Undefined)
                    && is_string_record_value(arm)
            }),
            _ => is_opaque_container_value(item),
        },
        TsTypeRef::Null | TsTypeRef::Undefined | TsTypeRef::Never => true,
        TsTypeRef::Union(arms) => arms.iter().all(is_string_record_value),
        TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements) => elements
            .iter()
            .all(|element| !element.optional && is_string_record_value(&element.ty)),
        _ => is_opaque_container_value(ty),
    }
}

pub(super) fn is_raw_record_key(field: &TsRecordField) -> bool {
    let lower_key = field.name.to_ascii_lowercase();
    !field.optional
        && !field.private_symbol
        && field.name.starts_with(|ch: char| ch.is_ascii_lowercase())
        && source_name_to_terlan_identifier(&lower_key) == lower_key
}

fn concrete_no_infer_operand(ty: &TsTypeRef) -> bool {
    use TsTypeRef::*;
    match ty {
        Named(name) => name.contains('.') && !name.contains(".unresolved."),
        Primitive(_) | StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_) | Unknown
        | Never | Null | Undefined => true,
        Union(arms) => arms.iter().all(concrete_no_infer_operand),
        Record(fields) | ProjectedRecord(fields) => fields
            .iter()
            .all(|field| concrete_no_infer_operand(&field.ty)),
        Callback {
            params,
            return_type,
        }
        | MethodCallback {
            params,
            return_type,
        } => params.iter().all(concrete_no_infer_operand) && concrete_no_infer_operand(return_type),
        _ => false,
    }
}

fn reference(ty: &TsTypeRef) -> Option<(&str, &[TsTypeRef])> {
    match ty {
        TsTypeRef::Named(name) => Some((name, &[])),
        TsTypeRef::Generic { name, args } => Some((name, args)),
        _ => None,
    }
}

fn has_indexed_access(ty: &mut TsTypeRef) -> bool {
    if matches!(ty, TsTypeRef::Indexed { .. }) {
        return true;
    }
    let mut found = false;
    ty.for_each_child_mut(|child| found = found || has_indexed_access(child));
    found
}

fn string_key_record(fields: &[TsRecordField]) -> bool {
    !fields.is_empty()
        && fields.iter().all(|field| {
            !field.optional
                && !field.private_symbol
                && matches!(field.ty, TsTypeRef::StringKeys(_))
                && field.name.starts_with(|ch: char| ch.is_ascii_lowercase())
                && field
                    .name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
}

fn has_computation(ty: &TsTypeRef, computed: &BTreeSet<String>) -> bool {
    has_computation_with(ty, computed, false)
}

fn has_computation_with(
    ty: &TsTypeRef,
    computed: &BTreeSet<String>,
    allow_host_intersections: bool,
) -> bool {
    let child = |ty| has_computation_with(ty, computed, allow_host_intersections);
    match ty {
        TsTypeRef::Intersection(parts) => {
            !allow_host_intersections
                || !host_intersection_operands(parts)
                || parts.iter().any(child)
        }
        TsTypeRef::Conditional(_)
        | TsTypeRef::TemplateLiteral { .. }
        | TsTypeRef::InferString(_)
        | TsTypeRef::Infer { .. }
        | TsTypeRef::ConstructorUtility(..)
        | TsTypeRef::UnionFilter { .. }
        | TsTypeRef::Indexed { .. }
        | TsTypeRef::Pick { .. }
        | TsTypeRef::Omit { .. }
        | TsTypeRef::MappedRecord { .. }
        | TsTypeRef::KeyedRecord { .. }
        | TsTypeRef::Partial(_)
        | TsTypeRef::Awaited(_)
        | TsTypeRef::NoInfer(_)
        | TsTypeRef::NonNullable(_) => true,
        TsTypeRef::MethodQuery { .. } | TsTypeRef::ReturnType(_) => true,
        TsTypeRef::StringRecord(value)
        | TsTypeRef::Array(value)
        | TsTypeRef::ReadonlyArray(value) => child(value),
        TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements) => {
            elements.iter().any(|element| child(&element.ty))
        }
        TsTypeRef::Named(name) => computed.contains(name),
        TsTypeRef::Generic { name, args } => computed.contains(name) || args.iter().any(child),
        TsTypeRef::Union(items) => items.iter().any(child),
        TsTypeRef::Record(fields) if string_key_record(fields) => true,
        TsTypeRef::Record(fields) | TsTypeRef::ProjectedRecord(fields) => {
            fields.iter().any(|field| child(&field.ty))
        }
        TsTypeRef::RestCallback {
            rest, return_type, ..
        } => child(rest) || child(return_type),
        TsTypeRef::PredicateCallback {
            params,
            rest,
            narrowed,
            ..
        } => params.iter().any(child) || rest.as_deref().is_some_and(child) || child(narrowed),
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => params.iter().any(child) || child(return_type),
        _ => false,
    }
}

fn scalar_extends(check: &TsTypeRef, constraint: &TsTypeRef) -> Option<bool> {
    use TsTypeRef::*;
    match (check, constraint) {
        (BrandedPrimitive { name: left, .. }, BrandedPrimitive { name: right, .. }) => {
            Some(left == right)
        }
        (BrandedPrimitive { primitive, .. }, Primitive(expected))
            if *expected != TsPrimitiveType::Void =>
        {
            Some(primitive == expected)
        }
        (
            Primitive(_) | StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_),
            BrandedPrimitive { .. },
        ) => Some(false),
        (
            Unknown,
            Primitive(_)
            | BrandedPrimitive { .. }
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_),
        ) => Some(false),
        (Null, Null) | (Undefined, Undefined) => Some(true),
        (Null, Undefined) | (Undefined, Null) => Some(false),
        (
            BrandedPrimitive { .. }
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | Object
            | Record(_)
            | ProjectedRecord(_)
            | StringRecord(_)
            | Array(_)
            | ReadonlyArray(_)
            | Tuple(_)
            | ReadonlyTuple(_)
            | Callback { .. }
            | MethodCallback { .. }
            | RestCallback { .. }
            | PredicateCallback { .. }
            | Constructor(_)
            | ConstructorType,
            Null | Undefined,
        ) => Some(false),
        (Primitive(kind), Null | Undefined) if *kind != TsPrimitiveType::Void => Some(false),
        (Null | Undefined, Primitive(kind)) if *kind != TsPrimitiveType::Void => Some(false),
        (
            Null | Undefined,
            StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_) | BrandedPrimitive { .. },
        ) => Some(false),
        (
            Record(_) | ProjectedRecord(_) | HostRecord(_),
            Primitive(
                TsPrimitiveType::String
                | TsPrimitiveType::Number
                | TsPrimitiveType::Boolean
                | TsPrimitiveType::BigInt,
            )
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | BrandedPrimitive { .. },
        ) => Some(false),
        (Primitive(left), Primitive(right))
            if !matches!(left, TsPrimitiveType::Void)
                && !matches!(right, TsPrimitiveType::Void) =>
        {
            Some(left == right)
        }
        (StringLiteral(_), Primitive(right)) => Some(*right == TsPrimitiveType::String),
        (NumberLiteral(_), Primitive(right)) => Some(*right == TsPrimitiveType::Number),
        (BooleanLiteral(_), Primitive(right)) => Some(*right == TsPrimitiveType::Boolean),
        (Primitive(kind), StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_))
            if *kind != TsPrimitiveType::Void =>
        {
            Some(false)
        }
        (StringLiteral(left), StringLiteral(right)) => Some(left == right),
        (NumberLiteral(left), NumberLiteral(right)) => Some(left == right),
        (BooleanLiteral(left), BooleanLiteral(right)) => Some(left == right),
        _ => None,
    }
}

fn combine(items: impl Iterator<Item = Option<bool>>, all: bool) -> Option<bool> {
    let mut resolved = true;
    for result in items {
        match result {
            Some(result) if result != all => return Some(result),
            Some(_) => {}
            None => resolved = false,
        }
    }
    resolved.then_some(all)
}
