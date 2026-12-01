//! Resolves explicit type arguments for method and call signatures.

use super::inferred_types::without_optional_undefined;
use super::{
    join, reference, substitute, terlan_type_name, ActiveAliases, Evaluator, TsCallKind,
    TsDeclaration, TsInterfaceMember, TsMethodApplication, TsMethodDeclaration, TsPrimitiveType,
    TsRecordField, TsTypeRef,
};
use crate::commands::bind::ts_parser_adapter::{TsCheckedMethodQuery, TsParameterDeclaration};
use crate::support::js_binding_registry::MethodApplicationArgument::{Type, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Methods = BTreeMap<String, MethodDeclarationSet>;
type ConcreteReceivers = BTreeMap<String, Vec<(TsTypeRef, String)>>;

pub(super) struct MethodDeclarationSet {
    parameters: Vec<String>,
    constraints: Vec<Option<TsTypeRef>>,
    methods: Vec<TsMethodDeclaration>,
    unsupported: BTreeSet<String>,
}

pub(super) fn method_inventory(declarations: &[TsDeclaration]) -> Methods {
    declarations
        .iter()
        .filter_map(|declaration| {
            let TsDeclaration::Interface(interface) = declaration else {
                return None;
            };
            let methods = interface
                .members
                .iter()
                .filter_map(|member| match member {
                    TsInterfaceMember::Method(method)
                        if matches!(method.call_kind, TsCallKind::Method | TsCallKind::Call)
                            && method.fixed_key.is_none() =>
                    {
                        Some(method.clone())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            if methods.is_empty() {
                return None;
            }
            Some((
                join(&interface.namespace, &terlan_type_name(&interface.name)),
                MethodDeclarationSet {
                    parameters: interface.type_params.clone(),
                    constraints: interface.type_constraints.clone(),
                    methods,
                    unsupported: interface
                        .members
                        .iter()
                        .filter_map(|member| match member {
                            TsInterfaceMember::Unsupported(value) => Some(value.source.clone()),
                            _ => None,
                        })
                        .collect(),
                },
            ))
        })
        .collect()
}

impl Evaluator {
    pub(super) fn project_dependent_key_methods(
        &self,
        declarations: &mut [TsDeclaration],
    ) -> BTreeMap<String, super::type_programs::MethodProgram> {
        let mut programs = BTreeMap::new();
        for declaration in declarations {
            let TsDeclaration::Interface(interface) = declaration else {
                continue;
            };
            let members = &interface.members;
            let owner = join(&interface.namespace, &terlan_type_name(&interface.name));
            let projected = members
                .iter()
                .enumerate()
                .filter_map(|(index, member)| {
                    let TsInterfaceMember::Method(method) = member else {
                        return None;
                    };
                    let key_count = method.type_params.len();
                    let keys = method.params.get(..key_count)?;
                    if method.call_kind != TsCallKind::Method
                        || method.optional
                        || method.explicit_this
                        || method.fixed_key.is_some()
                        || key_count < 2
                        || keys
                            .iter()
                            .zip(&method.type_params)
                            .any(|(key, parameter)| {
                                key.optional
                                    || key.rest
                                    || key.ty != TsTypeRef::Named(parameter.clone())
                            })
                        || members
                            .iter()
                            .enumerate()
                            .any(|(position, candidate)| match candidate {
                                TsInterfaceMember::Method(candidate)
                                    if candidate.name == method.name && position != index =>
                                {
                                    position < index
                                        || !candidate.type_constraints.iter().all(Option::is_none)
                                        || !candidate.params.get(..key_count).is_some_and(|keys| {
                                            keys.iter().all(|key| {
                                                !key.optional
                                                    && !key.rest
                                                    && key.ty
                                                        == TsTypeRef::Primitive(
                                                            TsPrimitiveType::String,
                                                        )
                                            })
                                        })
                                }
                                TsInterfaceMember::Unsupported(candidate) => {
                                    candidate.source == method.name
                                }
                                _ => false,
                            })
                    {
                        return None;
                    }
                    let operations = self.dependent_key_operations(method)?;
                    if !operations.is_empty()
                        && method
                            .type_params
                            .iter()
                            .all(|param| !interface.type_params.contains(param))
                    {
                        let (name, program) = self.keyed_method_program(
                            &owner,
                            &interface.type_params,
                            &interface.type_constraints,
                            method,
                        );
                        if serde_json::to_value(&program).is_ok() {
                            programs.insert(name, program);
                        }
                    }
                    Some(operations)
                })
                .flatten()
                .map(TsInterfaceMember::Method)
                .collect::<Vec<_>>();
            interface.members.extend(projected);
        }
        programs
    }

    fn dependent_key_operations(
        &self,
        method: &TsMethodDeclaration,
    ) -> Option<Vec<TsMethodDeclaration>> {
        // Do not expand declaration graphs with large products of key domains.
        const MAX_FIXED_OPERATIONS: usize = 256;
        let mut active = ActiveAliases::default();
        let mut assignments = vec![Vec::<String>::new()];
        for constraint in &method.type_constraints {
            let mut expanded = Vec::new();
            for arguments in assignments {
                let replacements = method
                    .type_params
                    .iter()
                    .cloned()
                    .zip(arguments.iter().cloned().map(TsTypeRef::StringLiteral))
                    .collect();
                let mut bound = constraint.clone()?;
                substitute(&mut bound, &replacements);
                let domain = self.type_set_operand(&bound, &mut active);
                if domain == TsTypeRef::Never {
                    continue;
                }
                let keys = domain.string_literals()?;
                if expanded.len() + keys.len() > MAX_FIXED_OPERATIONS {
                    return None;
                }
                for key in keys {
                    let mut arguments = arguments.clone();
                    arguments.push(key.into());
                    expanded.push(arguments);
                }
            }
            assignments = expanded;
        }

        assignments
            .into_iter()
            .map(|keys| {
                let arguments: Vec<_> =
                    keys.iter().cloned().map(TsTypeRef::StringLiteral).collect();
                let mut operation =
                    self.instantiate_method(method, &arguments, &mut BTreeMap::new(), &mut active)?;
                let (key, prefix) = keys.split_last()?;
                operation.fixed_key = Some(key.clone());
                operation.fixed_key_prefix = prefix.to_vec();
                operation.const_type_params.clear();
                operation.params.drain(..method.type_params.len());
                for parameter in &mut operation.params {
                    if parameter.optional && parameter.ty == TsTypeRef::Undefined {
                        parameter.ty = TsTypeRef::Named("std.js.Undefined".into());
                    }
                }
                Some(operation)
            })
            .collect()
    }

    pub(super) fn value_method_programs(
        &self,
    ) -> BTreeMap<String, super::type_programs::MethodProgram> {
        let mut programs = BTreeMap::new();
        for (owner, declaration) in &self.methods {
            for method in &declaration.methods {
                let TsTypeRef::Generic { name: result, .. } = &method.return_type else {
                    continue;
                };
                if !self.interfaces.contains(result)
                    || declaration.unsupported.contains(&method.name)
                    || declaration
                        .methods
                        .iter()
                        .filter(|item| item.name == method.name)
                        .count()
                        != 1
                {
                    continue;
                }
                if let Some((operation, program)) = self.value_method_program(
                    owner,
                    &declaration.parameters,
                    &declaration.constraints,
                    method,
                ) {
                    programs.insert(operation, program);
                }
            }
        }
        programs
    }

    pub(super) fn literal_method_result_programs(&self) -> BTreeMap<String, super::TypeProgram> {
        let mut programs = BTreeMap::new();
        for (owner, declaration) in &self.methods {
            if declaration.parameters.is_empty() {
                continue;
            }
            for (index, method) in declaration.methods.iter().enumerate() {
                let Some(name) = super::literal_method_program_name(owner, method) else {
                    continue;
                };
                if !super::has_computation(&method.return_type, &self.computed)
                    || declaration.unsupported.contains(&method.name)
                    || declaration.methods[..index].iter().any(|earlier| {
                        earlier.name == method.name
                            && !matches!(earlier.params.as_slice(), [parameter]
                                if matches!(&parameter.ty, TsTypeRef::StringLiteral(_))
                                    && parameter.ty != method.params[0].ty)
                    })
                {
                    continue;
                }
                let program = self.literal_result_program(
                    &name,
                    &declaration.parameters,
                    &declaration.constraints,
                    &method.return_type,
                );
                programs.insert(name, program);
            }
        }
        programs
    }

    /// Materialize computed parameter and result types on a concrete receiver.
    pub(super) fn project_closed_computed_methods(
        &self,
        receiver: &TsTypeRef,
    ) -> Vec<TsMethodDeclaration> {
        let Some((owner, arguments)) = reference(receiver) else {
            return Vec::new();
        };
        let Some(declaration) = self.methods.get(owner) else {
            return Vec::new();
        };
        if declaration.parameters.len() != arguments.len() || arguments.is_empty() {
            return Vec::new();
        }
        let replacements = declaration
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        let mut active = ActiveAliases::default();
        if !self.satisfies_bounds(
            &declaration.parameters,
            &declaration.constraints,
            &replacements,
            &mut active,
        ) {
            return Vec::new();
        }
        declaration
            .methods
            .iter()
            .filter_map(|source| {
                if source.call_kind != TsCallKind::Method
                    || source.optional
                    || source.explicit_this
                    || !source.type_params.is_empty()
                    || source.params.iter().any(|arg| arg.rest)
                    || !self.has_computed_signature(source)
                {
                    return None;
                }
                let mut method =
                    self.instantiate_method(source, &[], &mut replacements.clone(), &mut active)?;
                if self.has_computed_signature(&method) {
                    return None;
                }
                self.project_js_references(&mut method.return_type, &mut active);
                for parameter in &mut method.params {
                    self.project_js_references(&mut parameter.ty, &mut active);
                }
                Some(method)
            })
            .collect()
    }

    fn has_computed_signature(&self, method: &TsMethodDeclaration) -> bool {
        super::has_computation(&method.return_type, &self.computed)
            || method
                .params
                .iter()
                .any(|param| super::has_computation(&param.ty, &self.computed))
    }

    /// A complete record cannot satisfy an interface when a required method is missing.
    pub(super) fn has_missing_required_method(
        &self,
        owner: &str,
        fields: &[TsRecordField],
    ) -> bool {
        self.has_proven_missing_method(owner, |name| {
            !fields
                .iter()
                .any(|field| !field.optional && field.string_name() == Some(name))
        })
    }

    pub(super) fn has_proven_missing_method(
        &self,
        owner: &str,
        is_absent: impl Fn(&str) -> bool,
    ) -> bool {
        self.required_method_names(owner).any(&is_absent)
            || self
                .replayed_required_methods
                .get(owner)
                .is_some_and(|methods| methods.iter().any(|name| is_absent(name)))
    }

    pub(super) fn required_method_names(&self, owner: &str) -> impl Iterator<Item = &str> {
        self.methods.get(owner).into_iter().flat_map(|source| {
            source.methods.iter().filter_map(|method| {
                (method.call_kind == TsCallKind::Method && !method.optional)
                    .then_some(method.name.as_str())
            })
        })
    }

    /// Read an ordinary required method as evidence for a structural pattern.
    pub(super) fn required_method_value(
        &self,
        receiver: &TsTypeRef,
        member: &str,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        let (owner, arguments) = reference(receiver)?;
        let declaration = self.methods.get(owner)?;
        if declaration.parameters.len() != arguments.len()
            || declaration.unsupported.contains(member)
        {
            return None;
        }
        let mut candidates = declaration
            .methods
            .iter()
            .filter(|method| method.name == member && method.call_kind == TsCallKind::Method);
        let method = candidates.next()?;
        if candidates.next().is_some()
            || method.optional
            || method.explicit_this
            || !method.type_params.is_empty()
            || method
                .params
                .iter()
                .any(|param| param.optional || param.rest)
        {
            return None;
        }
        let replacements = declaration
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        if !self.satisfies_bounds(
            &declaration.parameters,
            &declaration.constraints,
            &replacements,
            active,
        ) {
            return None;
        }
        let mut callback = TsTypeRef::MethodCallback {
            params: method
                .params
                .iter()
                .map(|parameter| parameter.ty.clone())
                .collect(),
            return_type: Box::new(method.return_type.clone()),
        };
        substitute(&mut callback, &replacements);
        Some(callback)
    }

    /// Closed domains permit fixed-key calls. String indexes permit a dynamic key.
    pub(super) fn project_string_keyed_methods(
        &self,
        receiver: &TsTypeRef,
    ) -> Vec<TsMethodDeclaration> {
        let Some((owner, arguments)) = reference(receiver) else {
            return Vec::new();
        };
        let Some(declaration) = self.methods.get(owner) else {
            return Vec::new();
        };
        if declaration.parameters.len() != arguments.len() {
            return Vec::new();
        }
        let replacements = declaration
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        let mut projections = Vec::new();
        let mut active = ActiveAliases::default();
        for method in &declaration.methods {
            if method.call_kind != TsCallKind::Method {
                continue;
            }
            let ([parameter], [Some(bound)], [first, ..]) = (
                method.type_params.as_slice(),
                method.type_constraints.as_slice(),
                method.params.as_slice(),
            ) else {
                continue;
            };
            if first.optional
                || first.rest
                || !matches!(&first.ty, TsTypeRef::Named(name) if name == parameter)
            {
                continue;
            }
            let mut bound = bound.clone();
            substitute(&mut bound, &replacements);
            let string = TsTypeRef::Primitive(TsPrimitiveType::String);
            let key_bound = bound.is_key_constraint()
                || reference(&bound)
                    .and_then(|(name, _)| self.aliases.get(name))
                    .is_some_and(|alias| alias.ty.is_key_constraint());
            if key_bound && self.operand(&bound, &mut active) == string {
                if let Some(mut query) =
                    self.method_query(receiver, &method.name, &[string], &mut active)
                {
                    self.project_method_query(&mut query, &mut active);
                    if !projections.contains(&query.method) {
                        projections.push(query.method);
                    }
                }
                continue;
            }
            let Some(keys) = self.record_keys(&bound, &mut active) else {
                continue;
            };
            for key in keys {
                if let Some(mut query) = self.method_query(
                    receiver,
                    &method.name,
                    &[TsTypeRef::StringLiteral(key.clone())],
                    &mut active,
                ) {
                    query.method.params.remove(0);
                    query.method.fixed_key = Some(key);
                    self.project_method_query(&mut query, &mut active);
                    if !projections.contains(&query.method) {
                        projections.push(query.method);
                    }
                }
            }
        }
        projections
    }

    pub(super) fn method_applications(
        &self,
        declarations: &[TsDeclaration],
        explicit_aliases: &BTreeSet<String>,
    ) -> Vec<TsMethodApplication> {
        let mut value_inputs = Vec::new();
        let mut type_inputs = Vec::new();
        let mut concrete_receivers = ConcreteReceivers::new();
        for declaration in declarations {
            let TsDeclaration::TypeAlias(alias) = declaration else {
                continue;
            };
            if alias.imported || !alias.type_params.is_empty() {
                continue;
            }
            let name = join(&alias.namespace, &terlan_type_name(&alias.name));
            if !explicit_aliases.contains(&name) {
                continue;
            }
            if matches!(
                alias.ty,
                TsTypeRef::Record(_) | TsTypeRef::Tuple(_) | TsTypeRef::ReadonlyTuple(_)
            ) {
                value_inputs.push((name.clone(), alias.namespace.as_str()));
            }
            if alias.ty.record_fields().is_some() {
                type_inputs.push((name, alias.namespace.as_str()));
            }
            let ty = alias
                .method_query
                .as_ref()
                .map_or(&alias.ty, |query| &query.method.return_type);
            add_concrete_receiver(&mut concrete_receivers, ty, &alias.namespace);
        }

        let mut applications =
            self.collect_applications(&value_inputs, &type_inputs, &concrete_receivers, false);
        for application in &applications {
            add_concrete_receiver(
                &mut concrete_receivers,
                &application.query.method.return_type,
                &application.result_namespace,
            );
        }
        applications.extend(self.collect_applications(
            &value_inputs,
            &type_inputs,
            &concrete_receivers,
            true,
        ));
        for application in &mut applications {
            self.project_method_query(&mut application.query, &mut ActiveAliases::default());
        }
        applications
    }

    fn collect_applications(
        &self,
        value_inputs: &[(String, &str)],
        type_inputs: &[(String, &str)],
        concrete_receivers: &ConcreteReceivers,
        generic_receivers: bool,
    ) -> Vec<TsMethodApplication> {
        let mut applications = Vec::new();
        for (owner, declaration) in &self.methods {
            if generic_receivers == declaration.parameters.is_empty() {
                continue;
            }
            let direct = [(TsTypeRef::Named(owner.clone()), String::new())];
            let receivers = if generic_receivers {
                concrete_receivers.get(owner).map_or(&[][..], Vec::as_slice)
            } else {
                &direct
            };
            for method in &declaration.methods {
                let Some((_, argument)) = method.application_input() else {
                    continue;
                };
                let TsTypeRef::Generic { name: result, .. } = &method.return_type else {
                    continue;
                };
                if !self.interfaces.contains(result) {
                    continue;
                }
                let inputs = match argument {
                    Value => value_inputs,
                    Type => type_inputs,
                };
                for (receiver, receiver_namespace) in receivers {
                    for (name, namespace) in inputs {
                        let input = TsTypeRef::Named(name.clone());
                        let mut active = ActiveAliases::default();
                        let Some(mut query) = self.method_query(
                            receiver,
                            &method.name,
                            std::slice::from_ref(&input),
                            &mut active,
                        ) else {
                            continue;
                        };
                        match argument {
                            Value => {
                                let [parameter] = query.method.params.as_slice() else {
                                    continue;
                                };
                                // Normalization may inline a computed alias.
                                // Require the same full shape before using the
                                // named input's checked constructor.
                                if parameter.ty != input
                                    && self.operand(&parameter.ty, &mut active)
                                        != self.operand(&input, &mut active)
                                {
                                    continue;
                                }
                            }
                            Type => {
                                // The checked type argument is itself the result's type argument.
                                query.method.return_type = TsTypeRef::Generic {
                                    name: result.clone(),
                                    args: vec![input],
                                };
                            }
                        }
                        let result_namespace =
                            if generic_receivers && query.receiver == query.method.return_type {
                                receiver_namespace.clone()
                            } else {
                                (*namespace).into()
                            };
                        applications.push(TsMethodApplication {
                            argument,
                            input: name.clone(),
                            receiver_namespace: receiver_namespace.clone(),
                            result_namespace,
                            query,
                        });
                    }
                }
            }
        }
        applications
    }

    pub(super) fn method_query(
        &self,
        receiver: &TsTypeRef,
        member: &str,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsCheckedMethodQuery> {
        self.signature_query(receiver, Some(member), arguments, active)
    }

    pub(super) fn signature_query(
        &self,
        receiver: &TsTypeRef,
        member: Option<&str>,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsCheckedMethodQuery> {
        let receiver = self.operand(receiver, active);
        let (owner, owner_arguments) = reference(&receiver)?;
        let declaration = self.methods.get(owner)?;
        let (name, kind) = match member {
            Some(name) => (name, TsCallKind::Method),
            None => ("call_signature", TsCallKind::Call),
        };
        if arguments.is_empty()
            || declaration.parameters.len() != owner_arguments.len()
            || declaration.unsupported.contains(name)
        {
            return None;
        }
        let mut overloads = declaration.methods.iter().filter(|method| {
            method.call_kind == kind
                && method.name == name
                && arguments.len() <= method.type_params.len()
                && method.type_defaults[arguments.len()..]
                    .iter()
                    .all(Option::is_some)
        });
        let method = overloads.next()?;
        if overloads.next().is_some() || method.optional || method.explicit_this {
            return None;
        }
        let key = (owner.into(), name.into());
        if !active.methods.insert(key.clone()) {
            return None;
        }
        let mut replacements = declaration
            .parameters
            .iter()
            .cloned()
            .zip(owner_arguments.iter().cloned())
            .collect();
        let resolved = if self.satisfies_bounds(
            &declaration.parameters,
            &declaration.constraints,
            &replacements,
            active,
        ) {
            self.instantiate_method(method, arguments, &mut replacements, active)
                .and_then(|mut method| {
                    self.expand_method_rest(&mut method, active)?;
                    Some(method)
                })
        } else {
            None
        };
        active.methods.remove(&key);
        resolved.map(|resolved| {
            let mut declared_parameters = method.params.clone();
            for parameter in &mut declared_parameters {
                substitute(&mut parameter.ty, &replacements);
            }
            TsCheckedMethodQuery {
                receiver,
                method: resolved,
                declared_parameters,
            }
        })
    }

    /// A closed tuple at the end of a method describes fixed JavaScript arguments.
    fn expand_method_rest(
        &self,
        method: &mut TsMethodDeclaration,
        active: &mut ActiveAliases,
    ) -> Option<()> {
        let Some(rest) = method.params.last().filter(|parameter| parameter.rest) else {
            return Some(());
        };
        let (TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements)) =
            self.operand(&rest.ty, active)
        else {
            return None;
        };
        if elements.iter().any(|element| element.rest) {
            return None;
        }
        let name = method.params.pop()?.name;
        method
            .params
            .extend(elements.into_iter().enumerate().map(|(index, field)| {
                TsParameterDeclaration {
                    name: field
                        .label
                        .unwrap_or_else(|| format!("{name}_{}", index + 1)),
                    optional: field.optional,
                    rest: false,
                    ty: if field.optional {
                        // The argument's optional wrapper already sends undefined.
                        match self.operand(&field.ty, active) {
                            TsTypeRef::Undefined | TsTypeRef::Never => {
                                TsTypeRef::Named("std.js.Undefined".into())
                            }
                            TsTypeRef::Union(ref arms) if arms.contains(&TsTypeRef::Undefined) => {
                                without_optional_undefined(TsTypeRef::Union(arms.clone()))
                            }
                            _ => field.ty,
                        }
                    } else {
                        field.ty
                    },
                }
            }));
        Some(())
    }

    pub(super) fn instantiate_method(
        &self,
        method: &TsMethodDeclaration,
        arguments: &[TsTypeRef],
        replacements: &mut BTreeMap<String, TsTypeRef>,
        active: &mut ActiveAliases,
    ) -> Option<TsMethodDeclaration> {
        for (index, name) in method.type_params.iter().enumerate() {
            let value = if let Some(value) = arguments.get(index) {
                value.clone()
            } else {
                let mut default = method.type_defaults[index].clone()?;
                substitute(&mut default, replacements);
                default
            };
            replacements.insert(name.clone(), value);
        }
        if !self.satisfies_bounds(
            &method.type_params,
            &method.type_constraints,
            replacements,
            active,
        ) {
            return None;
        }
        let mut specialized = method.clone();
        specialized.type_params.clear();
        specialized.type_defaults.clear();
        specialized.type_constraints.clear();
        for parameter in &mut specialized.params {
            substitute(&mut parameter.ty, replacements);
            self.normalize(&mut parameter.ty, active);
        }
        substitute(&mut specialized.return_type, replacements);
        let named_result = reference(&specialized.return_type)
            .and_then(|(name, _)| self.aliases.get(name))
            .is_some_and(|alias| self.scalar_record_bounds(alias, active).is_some());
        if named_result {
            // The binding for this result retains its named discriminated shape.
            self.normalize(&mut specialized.return_type, active);
        } else {
            specialized.return_type = self.operand(&specialized.return_type, active);
        }
        Some(specialized)
    }
}

fn add_concrete_receiver(receivers: &mut ConcreteReceivers, ty: &TsTypeRef, namespace: &str) {
    if let TsTypeRef::Generic { name, .. } = ty {
        let receivers = receivers.entry(name.clone()).or_default();
        if !receivers
            .iter()
            .any(|(receiver, origin)| receiver == ty && origin == namespace)
        {
            receivers.push((ty.clone(), namespace.into()));
        }
    }
}
