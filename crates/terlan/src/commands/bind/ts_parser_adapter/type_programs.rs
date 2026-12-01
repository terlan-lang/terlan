//! Packages the declaration closure needed to evaluate a type alias after binding generation.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::commands::bind) struct TypeProgram {
    root: String,
    aliases: BTreeMap<String, ProgramAlias>,
    records: structural_types::Records,
    signatures: BTreeMap<String, (Vec<String>, TsTypeRef)>,
    computed: BTreeSet<String>,
    host_records: BTreeSet<String>,
    remapped_aliases: BTreeSet<String>,
    interfaces: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    required_methods: BTreeMap<String, BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "is_false")]
    const_argument: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    widened_argument_fields: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    runtime_result: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ProgramAlias {
    parameters: Vec<String>,
    constraints: Vec<Option<TsTypeRef>>,
    defaults: Vec<Option<TsTypeRef>>,
    body: TsTypeRef,
}

impl ProgramAlias {
    fn from_declaration(alias: &TsTypeAliasDeclaration) -> Self {
        Self {
            parameters: alias.type_params.clone(),
            constraints: alias.type_constraints.clone(),
            defaults: alias.type_defaults.clone(),
            body: alias.ty.clone(),
        }
    }

    fn into_declaration(self, path: &str) -> TsTypeAliasDeclaration {
        let (namespace, name) = path.rsplit_once('.').unwrap_or(("", path));
        TsTypeAliasDeclaration {
            dependent_record: false,
            open_exclusive_record: false,
            query_record_constructor: false,
            specialized_record_fields: None,
            closed_record_union: None,
            record_selection: false,
            record_fields: Vec::new(),
            record_getters: Vec::new(),
            imported: false,
            host_record: false,
            method_query: None,
            indexed_methods: Vec::new(),
            projected_properties: Vec::new(),
            type_constraints: self.constraints,
            namespace: namespace.into(),
            name: name.into(),
            doc: None,
            record_field_docs: Default::default(),
            type_params: self.parameters,
            type_defaults: self.defaults,
            ty: self.body,
        }
    }
}

fn checked_argument_method(
    method: &TsMethodDeclaration,
    position: usize,
    path: &str,
    receiver_parameters: &[String],
    evaluates_result: bool,
) -> (TsMethodDeclaration, TsTypeAliasDeclaration) {
    let witness = ProgramAlias {
        parameters: Vec::new(),
        constraints: Vec::new(),
        defaults: Vec::new(),
        body: TsTypeRef::Unknown,
    }
    .into_declaration(path);
    let atom = |text: &str| {
        TsTypeRef::Named(format!(
            "Atom[{}]",
            serde_json::to_string(text).expect("type program name is a string"),
        ))
    };
    let argument = TsTypeRef::Named("TArgument".into());
    let args = TsTypeRef::Tuple(
        receiver_parameters
            .iter()
            .cloned()
            .map(TsTypeRef::Named)
            .chain(std::iter::once(argument.clone()))
            .map(|ty| TsTupleElement {
                label: None,
                ty,
                optional: false,
                rest: false,
            })
            .collect(),
    );
    let mut projected = method.clone();
    projected.type_params = vec!["TArgument".into()];
    projected.const_type_params.clear();
    projected.type_defaults = vec![None];
    projected.type_constraints = vec![Some(TsTypeRef::Generic {
        name: crate::support::js_binding_registry::TYPESCRIPT_ARGUMENT.into(),
        args: vec![atom(path), atom("TArgument"), args.clone()],
    })];
    projected.params[position].ty = argument;
    if evaluates_result {
        projected.return_type = TsTypeRef::Generic {
            name: crate::support::js_binding_registry::TYPESCRIPT_EVALUATE.into(),
            args: vec![atom(path), args],
        };
    }
    (projected, witness)
}

impl Evaluator {
    pub(super) fn project_argument_methods(
        &self,
        declarations: &mut Vec<TsDeclaration>,
        programs: &mut ProgramInventory,
    ) {
        let mut witnesses = Vec::new();
        for declaration in declarations.iter_mut() {
            let TsDeclaration::Interface(interface) = declaration else {
                continue;
            };
            let owner = join(&interface.namespace, &terlan_type_name(&interface.name));
            let mut projected = Vec::new();
            let mut callable_numbers = BTreeMap::new();
            for member in &interface.members {
                let TsInterfaceMember::Method(method) = member else {
                    continue;
                };
                let call_number = if matches!(
                    method.call_kind,
                    TsCallKind::Call | TsCallKind::ModuleFunction
                ) {
                    let count = callable_numbers.entry(method.name.as_str()).or_insert(0);
                    *count += 1;
                    *count
                } else {
                    0
                };
                let direct = self
                    .record_argument_method(
                        &owner,
                        &interface.type_params,
                        method,
                        false,
                        call_number,
                    )
                    .or_else(|| {
                        self.const_callable_argument_method(
                            &owner,
                            &interface.type_params,
                            method,
                            call_number,
                        )
                    })
                    .or_else(|| {
                        self.receiver_conditional_argument_method(
                            &owner,
                            &interface.type_params,
                            method,
                        )
                    });
                let factory = direct.as_ref().and_then(|_| {
                    self.record_argument_method(
                        &owner,
                        &interface.type_params,
                        method,
                        true,
                        call_number,
                    )
                });
                for (method, path, program, witness) in direct.into_iter().chain(factory) {
                    if programs.aliases.contains_key(&path)
                        || self.aliases.contains_key(&path)
                        || self.interfaces.contains(&path)
                    {
                        continue;
                    }
                    programs.aliases.insert(path, Some(program));
                    projected.push(TsInterfaceMember::Method(method));
                    witnesses.push(TsDeclaration::TypeAlias(Box::new(witness)));
                }
            }
            interface.members.extend(projected);
        }
        declarations.extend(witnesses);
    }

    fn const_callable_argument_method(
        &self,
        owner: &str,
        receiver_parameters: &[String],
        method: &TsMethodDeclaration,
        call_number: usize,
    ) -> Option<(
        TsMethodDeclaration,
        String,
        TypeProgram,
        TsTypeAliasDeclaration,
    )> {
        if !matches!(
            method.call_kind,
            TsCallKind::Call | TsCallKind::ModuleFunction
        ) || method.optional
            || method.explicit_this
            || method.fixed_key.is_some()
            || !receiver_parameters.is_empty()
        {
            return None;
        }
        let [parameter] = method.type_params.as_slice() else {
            return None;
        };
        let [input] = method.params.as_slice() else {
            return None;
        };
        let [Some(constraint)] = method.type_constraints.as_slice() else {
            return None;
        };
        if input.optional
            || input.rest
            || method.const_type_params != [parameter.clone()]
            || input.ty != TsTypeRef::Named(parameter.clone())
            || !mentions_type_parameter(&method.return_type, parameter)
            || !has_computation(&method.return_type, &self.computed)
        {
            return None;
        }
        self.record_argument_fields(constraint, &mut BTreeSet::new())?;

        let name = super::super::host_record_properties::field_type_name("Check", &method.name);
        let path = format!("{owner}.{name}{call_number}");
        let argument = "TArgument".to_owned();
        let replacements = [(parameter.clone(), TsTypeRef::Named(argument.clone()))]
            .into_iter()
            .collect();
        let mut constraint = constraint.clone();
        let mut result = method.return_type.clone();
        substitute(&mut constraint, &replacements);
        substitute(&mut result, &replacements);
        let mut program = self.program(
            &path,
            ProgramAlias {
                parameters: vec![argument],
                constraints: vec![Some(constraint)],
                defaults: vec![None],
                body: result,
            },
        );
        program.const_argument = true;
        program.runtime_result = true;
        let (mut projected, witness) = checked_argument_method(method, 0, &path, &[], true);
        projected.partial = true;
        Some((projected, path, program, witness))
    }

    fn record_argument_method(
        &self,
        owner: &str,
        receiver_parameters: &[String],
        method: &TsMethodDeclaration,
        factory: bool,
        call_number: usize,
    ) -> Option<(
        TsMethodDeclaration,
        String,
        TypeProgram,
        TsTypeAliasDeclaration,
    )> {
        let evaluates_result = method.call_kind == TsCallKind::Call;
        let depends_on_inference = method
            .type_params
            .iter()
            .any(|name| mentions_type_parameter(&method.return_type, name));
        if !matches!(method.call_kind, TsCallKind::Method | TsCallKind::Call)
            || method.optional
            || method.explicit_this
            || method.fixed_key.is_some()
            || method.type_params.is_empty()
            || depends_on_inference != evaluates_result
            || (evaluates_result && (factory || !receiver_parameters.is_empty()))
            || method.params.iter().any(|arg| arg.rest || arg.optional)
        {
            return None;
        }
        let mut inputs = method.params.iter().enumerate().filter(|(_, arg)| {
            method
                .type_params
                .iter()
                .any(|name| mentions_type_parameter(&arg.ty, name))
        });
        let (position, input) = inputs.next()?;
        if inputs.next().is_some()
            || (evaluates_result && !matches!(input.ty, TsTypeRef::Intersection(_)))
            || receiver_parameters.iter().any(|name| {
                mentions_type_parameter(&input.ty, name)
                    || method
                        .type_constraints
                        .iter()
                        .flatten()
                        .any(|bound| mentions_type_parameter(bound, name))
                    || method
                        .type_defaults
                        .iter()
                        .flatten()
                        .any(|default| mentions_type_parameter(default, name))
            })
        {
            return None;
        }
        let alternatives = match &input.ty {
            TsTypeRef::Union(alternatives) => alternatives.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut records = alternatives.iter().filter_map(|alternative| {
            let fields = self.record_argument_fields(alternative, &mut BTreeSet::new())?;
            Some((alternative, fields))
        });
        let (expected_type, fields) = records.next()?;
        if records.next().is_some() {
            return None;
        }
        let argument = TsTypeRef::Named("TArgument".into());
        let (expected_type, source, prefix) = if factory {
            let returns_config = |ty: &TsTypeRef| {
                matches!(ty,
                    TsTypeRef::Callback { params, return_type }
                        if params.is_empty() && return_type.as_ref() == expected_type
                )
            };
            let mut factories = alternatives.iter().filter(|alternative| {
                returns_config(alternative)
                    || reference(alternative)
                        .is_some_and(|(_, args)| args.iter().any(returns_config))
            });
            let factory_type = factories.next()?;
            if factories.next().is_some() {
                return None;
            }
            (factory_type, factory_result(&argument), "CheckFactory")
        } else {
            (expected_type, argument.clone(), "Check")
        };
        let (arguments, widened_fields) = Self::infer_record_arguments(&fields, method, &source)?;
        let mut name = super::super::host_record_properties::field_type_name(prefix, &method.name);
        if evaluates_result {
            name.push_str(&call_number.to_string());
        }
        let path = format!("{owner}.{name}");
        let expected = format!("{path}.Expected");
        let result = evaluates_result.then(|| {
            let replacements = method
                .type_params
                .iter()
                .cloned()
                .zip(arguments.iter().cloned())
                .collect();
            let mut result = method.return_type.clone();
            substitute(&mut result, &replacements);
            result
        });
        let mut program = self.program_with_references(
            &expected,
            ProgramAlias {
                parameters: method.type_params.clone(),
                constraints: method.type_constraints.clone(),
                defaults: method.type_defaults.clone(),
                body: expected_type.clone(),
            },
            result.as_slice(),
        );
        program.computed.extend([expected.clone(), path.clone()]);
        program.aliases.insert(
            path.clone(),
            ProgramAlias {
                parameters: vec!["TArgument".into()],
                constraints: vec![Some(TsTypeRef::Generic {
                    name: expected,
                    args: arguments,
                })],
                defaults: vec![None],
                body: result.unwrap_or(argument),
            },
        );
        program.root.clone_from(&path);
        program.const_argument = !method.const_type_params.is_empty();
        program.widened_argument_fields = widened_fields;
        program.runtime_result = evaluates_result;
        let (mut projected, witness) =
            checked_argument_method(method, position, &path, &[], evaluates_result);
        projected.partial = true;
        Some((projected, path, program, witness))
    }

    fn infer_record_arguments(
        fields: &[TsRecordField],
        method: &TsMethodDeclaration,
        argument: &TsTypeRef,
    ) -> Option<(Vec<TsTypeRef>, BTreeSet<String>)> {
        let mut widened_fields = BTreeSet::new();
        let mut const_fields = BTreeSet::new();
        let arguments = method
            .type_params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let naked = TsTypeRef::Named(param.clone());
                let mut matches = fields.iter().filter(|field| {
                    field.ty == naked
                        || matches!(&field.ty, TsTypeRef::Intersection(parts)
                    if parts.iter().any(|part| part == &naked))
                });
                let field = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                let field_name = field.string_name()?;
                if method.const_type_params.contains(param) {
                    const_fields.insert(field_name.to_owned());
                } else if !method.const_type_params.is_empty() {
                    widened_fields.insert(field_name.to_owned());
                }
                let selected = TsTypeRef::Indexed {
                    object: Box::new(argument.clone()),
                    index: Box::new(TsTypeRef::StringLiteral(field_name.into())),
                };
                if !field.optional {
                    return Some(selected);
                }
                let fallback = method
                    .type_defaults
                    .get(index)?
                    .as_ref()
                    .or(method.type_constraints.get(index)?.as_ref())?;
                if method
                    .type_params
                    .iter()
                    .any(|name| mentions_type_parameter(fallback, name))
                {
                    return None;
                }
                Some(TsTypeRef::Conditional(Box::new(TsConditionalType {
                    check: argument.clone(),
                    constraint: TsTypeRef::Record(vec![TsRecordField {
                        optional: false,
                        ty: TsTypeRef::Unknown,
                        ..field.clone()
                    }]),
                    then_type: selected,
                    else_type: fallback.clone(),
                    distribute_over: None,
                })))
            })
            .collect::<Option<Vec<_>>>()?;
        widened_fields
            .is_disjoint(&const_fields)
            .then_some((arguments, widened_fields))
    }

    // Locate fields that can supply generic arguments. The original declaration,
    // including its constraints, is checked after substituting those arguments.
    fn record_argument_fields(
        &self,
        ty: &TsTypeRef,
        active: &mut BTreeSet<String>,
    ) -> Option<Vec<TsRecordField>> {
        match ty {
            TsTypeRef::Intersection(parts) => Some(
                parts
                    .iter()
                    .filter_map(|part| self.record_argument_fields(part, active))
                    .flatten()
                    .collect(),
            ),
            TsTypeRef::Conditional(condition) => {
                let mut common = self.record_argument_fields(&condition.then_type, active)?;
                let other = self.record_argument_fields(&condition.else_type, active)?;
                common.retain_mut(|field| {
                    let Some(other) = other.iter().find(|item| item.same_key(field)) else {
                        return false;
                    };
                    field.optional |= other.optional;
                    field.ty == other.ty
                });
                Some(common)
            }
            TsTypeRef::Pick { object, keys } | TsTypeRef::Omit { object, keys } => {
                let select = matches!(ty, TsTypeRef::Pick { .. });
                let keys = self.record_keys(keys, &mut ActiveAliases::default())?;
                let mut fields = self.record_argument_fields(object, active)?;
                fields.retain(|field| {
                    field
                        .string_name()
                        .is_some_and(|key| keys.contains(key) == select)
                });
                Some(fields)
            }
            _ => {
                if let Some(fields) = self.record_fields(ty) {
                    return Some(fields);
                }
                let (name, args) = reference(ty)?;
                let alias = self.aliases.get(name)?;
                if alias.type_params.len() != args.len() || !active.insert(name.into()) {
                    return None;
                }
                let replacements = alias
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().map(|arg| {
                        self.record_argument_value(arg, active)
                            .unwrap_or_else(|| arg.clone())
                    }))
                    .collect();
                let mut body = alias.ty.clone();
                substitute(&mut body, &replacements);
                let fields = self.record_argument_fields(&body, active);
                active.remove(name);
                fields
            }
        }
    }

    fn record_argument_value(
        &self,
        ty: &TsTypeRef,
        active: &mut BTreeSet<String>,
    ) -> Option<TsTypeRef> {
        let TsTypeRef::Indexed { object, index } = ty else {
            return None;
        };
        let TsTypeRef::StringLiteral(key) = index.as_ref() else {
            return None;
        };
        let fields = self.record_argument_fields(object, active)?;
        let mut matched = fields
            .into_iter()
            .filter(|field| field.string_name() == Some(key));
        let field = matched.next()?;
        (!field.optional && matched.next().is_none()).then_some(field.ty)
    }

    fn receiver_conditional_argument_method(
        &self,
        owner: &str,
        receiver_parameters: &[String],
        method: &TsMethodDeclaration,
    ) -> Option<(
        TsMethodDeclaration,
        String,
        TypeProgram,
        TsTypeAliasDeclaration,
    )> {
        if method.call_kind != TsCallKind::Method
            || method.optional
            || method.explicit_this
            || method.fixed_key.is_some()
            || !method.type_params.is_empty()
            || method.params.iter().any(|argument| argument.rest)
        {
            return None;
        }
        let mut conditional = method
            .params
            .iter()
            .enumerate()
            .filter(|(_, parameter)| matches!(parameter.ty, TsTypeRef::Conditional(_)));
        let (position, parameter) = conditional.next()?;
        if parameter.optional
            || conditional.next().is_some()
            || !receiver_parameters
                .iter()
                .any(|name| mentions_type_parameter(&parameter.ty, name))
            || receiver_parameters.iter().any(|name| name == "TArgument")
        {
            return None;
        }
        let name = super::super::host_record_properties::field_type_name("Check", &method.name);
        let path = format!("{owner}.{name}");
        let mut parameters = receiver_parameters.to_vec();
        parameters.push("TArgument".into());
        let mut constraints = vec![None; receiver_parameters.len()];
        constraints.push(Some(parameter.ty.clone()));
        let program = self.program(
            &path,
            ProgramAlias {
                parameters,
                constraints,
                defaults: vec![None; receiver_parameters.len() + 1],
                body: TsTypeRef::Named("TArgument".into()),
            },
        );
        let (projected, witness) =
            checked_argument_method(method, position, &path, receiver_parameters, false);
        Some((projected, path, program, witness))
    }

    pub(super) fn type_program(&self, root: &str) -> Option<TypeProgram> {
        let alias = ProgramAlias::from_declaration(self.aliases.get(root)?);
        Some(self.program(root, alias))
    }

    pub(super) fn indexed_result_program(&self, root: &str) -> Option<TypeProgram> {
        let mut program = self.type_program(root)?;
        program.required_methods = program
            .interfaces
            .iter()
            .filter_map(|owner| {
                let names: BTreeSet<_> = self
                    .required_method_names(owner)
                    .filter(|name| {
                        crate::commands::bind::type_projection::object_excludes_field(name)
                    })
                    .map(str::to_owned)
                    .collect();
                (!names.is_empty()).then(|| (owner.clone(), names))
            })
            .collect();
        Some(program)
    }

    fn program(&self, root: &str, alias: ProgramAlias) -> TypeProgram {
        self.program_with_references(root, alias, &[])
    }

    fn program_with_references(
        &self,
        root: &str,
        alias: ProgramAlias,
        references: &[TsTypeRef],
    ) -> TypeProgram {
        let mut needed = BTreeSet::new();
        let mut pending = vec![root.to_owned()];
        for mut ty in std::iter::once(alias.body.clone())
            .chain(alias.constraints.iter().flatten().cloned())
            .chain(alias.defaults.iter().flatten().cloned())
            .chain(references.iter().cloned())
        {
            referenced_types(&mut ty, &mut pending);
        }
        while let Some(path) = pending.pop() {
            if !needed.insert(path.clone()) {
                continue;
            }
            if let Some(alias) = self.aliases.get(&path) {
                for mut ty in std::iter::once(alias.ty.clone())
                    .chain(alias.type_constraints.iter().flatten().cloned())
                    .chain(alias.type_defaults.iter().flatten().cloned())
                {
                    referenced_types(&mut ty, &mut pending);
                }
            }
            if let Some(record) = self.records.get(&path) {
                for field in &record.fields {
                    referenced_types(&mut field.ty.clone(), &mut pending);
                }
            }
            if let Some((_, signature)) = self.signatures.get(&path) {
                referenced_types(&mut signature.clone(), &mut pending);
            }
        }
        let mut aliases: BTreeMap<_, _> = subset(&self.aliases, &needed)
            .map(|(path, alias)| (path, ProgramAlias::from_declaration(alias)))
            .collect();
        aliases.insert(root.into(), alias);
        TypeProgram {
            root: root.into(),
            aliases,
            records: subset(&self.records, &needed)
                .map(|(path, record)| (path, record.clone()))
                .collect(),
            signatures: subset(&self.signatures, &needed)
                .map(|(path, signature)| (path, signature.clone()))
                .collect(),
            computed: self.computed.intersection(&needed).cloned().collect(),
            host_records: self.host_records.intersection(&needed).cloned().collect(),
            remapped_aliases: self
                .remapped_aliases
                .intersection(&needed)
                .cloned()
                .collect(),
            interfaces: self.interfaces.intersection(&needed).cloned().collect(),
            required_methods: BTreeMap::new(),
            const_argument: false,
            widened_argument_fields: BTreeSet::new(),
            runtime_result: false,
        }
    }

    pub(super) fn value_method_program(
        &self,
        owner: &str,
        receiver_parameters: &[String],
        receiver_constraints: &[Option<TsTypeRef>],
        method: &TsMethodDeclaration,
    ) -> Option<(String, MethodProgram)> {
        let (input, argument) = method.application_input()?;
        if argument != crate::support::js_binding_registry::MethodApplicationArgument::Value
            || receiver_parameters.contains(input)
        {
            return None;
        }
        let [parameter] = method.params.as_slice() else {
            return None;
        };
        let [Some(bound)] = method.type_constraints.as_slice() else {
            return None;
        };
        let mut requirements = vec![bound.clone()];
        if let TsTypeRef::Intersection(arms) = &parameter.ty {
            requirements.extend(
                arms.iter()
                    .filter(|arm| !matches!(arm, TsTypeRef::Named(name) if name == input))
                    .cloned(),
            );
        }
        let bound = if requirements.len() == 1 {
            requirements.pop()?
        } else {
            TsTypeRef::Intersection(requirements)
        };
        let mut parameters = receiver_parameters.to_vec();
        parameters.push(input.clone());
        let mut constraints = receiver_constraints.to_vec();
        constraints.push(Some(bound));
        let defaults = vec![None; parameters.len()];
        let alias = ProgramAlias {
            parameters,
            constraints,
            defaults,
            body: method.return_type.clone(),
        };
        let operation = format!("{owner}.{}", method.name);
        let program = self.program(&operation, alias);
        Some((
            operation,
            MethodProgram {
                receiver: owner.into(),
                receiver_arity: receiver_parameters.len(),
                const_input: method.const_type_params.contains(input),
                key_arity: 0,
                program,
            },
        ))
    }

    pub(super) fn keyed_method_program(
        &self,
        owner: &str,
        receiver_parameters: &[String],
        receiver_constraints: &[Option<TsTypeRef>],
        method: &TsMethodDeclaration,
    ) -> (String, MethodProgram) {
        let key_arity = method.type_params.len();
        let parameters = receiver_parameters
            .iter()
            .chain(&method.type_params)
            .cloned()
            .collect();
        let constraints = receiver_constraints
            .iter()
            .chain(&method.type_constraints)
            .cloned()
            .collect();
        let defaults = vec![None; receiver_parameters.len() + key_arity];
        let result = TsTupleElement {
            label: None,
            ty: method.return_type.clone(),
            optional: false,
            rest: false,
        };
        let signature = std::iter::once(result)
            .chain(
                method.params[key_arity..]
                    .iter()
                    .map(|parameter| TsTupleElement {
                        label: Some(parameter.name.clone()),
                        ty: parameter.ty.clone(),
                        optional: parameter.optional,
                        rest: parameter.rest,
                    }),
            )
            .collect();
        let operation = format!("{owner}.{}", method.name);
        let program = self.program(
            &operation,
            ProgramAlias {
                parameters,
                constraints,
                defaults,
                body: TsTypeRef::Tuple(signature),
            },
        );
        (
            operation,
            MethodProgram {
                receiver: owner.into(),
                receiver_arity: receiver_parameters.len(),
                const_input: false,
                key_arity,
                program,
            },
        )
    }
}

fn factory_result(argument: &TsTypeRef) -> TsTypeRef {
    let factory = "TArgumentFactory";
    TsTypeRef::Conditional(Box::new(TsConditionalType {
        check: argument.clone(),
        constraint: TsTypeRef::ReadonlyTuple(vec![
            TsTupleElement {
                label: None,
                ty: TsTypeRef::Array(Box::new(TsTypeRef::Unknown)),
                optional: false,
                rest: true,
            },
            TsTupleElement {
                label: None,
                ty: TsTypeRef::Infer {
                    name: factory.into(),
                    bound: None,
                },
                optional: false,
                rest: false,
            },
        ]),
        then_type: TsTypeRef::ReturnType(Box::new(TsTypeRef::Named(factory.into()))),
        else_type: TsTypeRef::ReturnType(Box::new(argument.clone())),
        distribute_over: None,
    }))
}

/// Identifies a single literal overload's return program independently of
/// Terlan wrapper names and TypeScript declaration order.
pub(in crate::commands::bind) fn literal_method_program_name(
    owner: &str,
    method: &TsMethodDeclaration,
) -> Option<String> {
    let [parameter] = method.params.as_slice() else {
        return None;
    };
    let TsTypeRef::StringLiteral(key) = &parameter.ty else {
        return None;
    };
    (method.call_kind == TsCallKind::Method
        && method.type_params.is_empty()
        && !method.optional
        && !method.explicit_this
        && method.fixed_key.is_none()
        && !parameter.rest)
        .then(|| format!("{owner}.{}[{key:?}]", method.name))
}

impl Evaluator {
    pub(super) fn literal_result_program(
        &self,
        name: &str,
        parameters: &[String],
        constraints: &[Option<TsTypeRef>],
        result: &TsTypeRef,
    ) -> TypeProgram {
        self.program(
            name,
            ProgramAlias {
                parameters: parameters.to_vec(),
                constraints: constraints.to_vec(),
                defaults: vec![None; parameters.len()],
                body: result.clone(),
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::commands::bind) struct MethodProgram {
    receiver: String,
    receiver_arity: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    const_input: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    key_arity: usize,
    program: TypeProgram,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl MethodProgram {
    pub(in crate::commands::bind) fn key_arity(&self) -> usize {
        self.key_arity
    }

    pub(in crate::commands::bind) fn evaluate(
        self,
        receiver: TsTypeRef,
        input: TsTypeRef,
    ) -> Option<TsTypeRef> {
        (self.key_arity == 0).then_some(())?;
        self.evaluate_inputs(receiver, vec![input])
    }

    pub(in crate::commands::bind) fn evaluate_keyed(
        self,
        receiver: TsTypeRef,
        keys: Vec<TsTypeRef>,
    ) -> Option<TsTypeRef> {
        if self.key_arity < 2
            || self.key_arity != keys.len()
            || keys.iter().any(|key| key.string_literals().is_none())
        {
            return None;
        }
        self.evaluate_inputs(receiver, keys)
    }

    fn evaluate_inputs(self, receiver: TsTypeRef, inputs: Vec<TsTypeRef>) -> Option<TsTypeRef> {
        let (owner, args) = reference(&receiver)?;
        if owner != self.receiver || args.len() != self.receiver_arity {
            return None;
        }
        let mut values = args.to_vec();
        values.extend(inputs);
        self.program.evaluate(values)
    }
}

#[derive(Default)]
pub(in crate::commands::bind) struct ProgramInventory {
    pub(in crate::commands::bind) aliases: BTreeMap<String, Option<TypeProgram>>,
    pub(in crate::commands::bind) methods: BTreeMap<String, MethodProgram>,
}

fn subset<'a, V>(
    map: &'a BTreeMap<String, V>,
    needed: &'a BTreeSet<String>,
) -> impl Iterator<Item = (String, &'a V)> {
    needed
        .iter()
        .filter_map(|path| Some((path.clone(), map.get(path)?)))
}

fn referenced_types(ty: &mut TsTypeRef, names: &mut Vec<String>) {
    if let Some((path, _)) = reference(ty) {
        names.push(path.to_owned());
    }
    ty.for_each_child_mut(|child| referenced_types(child, names));
}

pub(super) fn contains_record_tuple(ty: &mut TsTypeRef) -> bool {
    if matches!(ty, TsTypeRef::Tuple(elements) | TsTypeRef::ReadonlyTuple(elements)
        if elements.iter().any(|element| element.ty.record_fields().is_some()))
    {
        return true;
    }
    let mut found = false;
    ty.for_each_child_mut(|child| found |= contains_record_tuple(child));
    found
}

impl TypeProgram {
    pub(in crate::commands::bind) fn runtime_result(&self) -> bool {
        self.runtime_result
    }

    pub(in crate::commands::bind) fn returns_record(&self) -> bool {
        self.has_record_result(false)
    }

    pub(in crate::commands::bind) fn returns_writable_record(&self) -> bool {
        self.has_record_result(true)
    }

    fn has_record_result(&self, writable: bool) -> bool {
        self.aliases
            .get(&self.root)
            .is_some_and(|alias| self.record_result(&alias.body, writable, &mut BTreeSet::new()))
    }

    fn record_result(&self, ty: &TsTypeRef, writable: bool, active: &mut BTreeSet<String>) -> bool {
        match ty {
            TsTypeRef::Object | TsTypeRef::Never | TsTypeRef::KeyedRecord { .. } => true,
            TsTypeRef::StringRecord(_)
            | TsTypeRef::Record(_)
            | TsTypeRef::HostRecord(_)
            | TsTypeRef::ProjectedRecord(_) => !writable,
            // A homomorphic mapped type can inherit readonly through a key
            // alias. Require a key domain that is known to create fresh fields.
            TsTypeRef::MappedRecord { keys, readonly, .. } => {
                !writable || !readonly.unwrap_or_else(|| !fresh_key_domain(keys))
            }
            TsTypeRef::Generic { name, args } if name == "Readonly" => {
                !writable
                    && matches!(args.as_slice(), [object] if self.record_result(object, false, active))
            }
            TsTypeRef::Generic { name, .. } if name == "std.js.ReadonlyRecord" => !writable,
            TsTypeRef::Conditional(condition) => {
                self.record_result(&condition.then_type, writable, active)
                    && self.record_result(&condition.else_type, writable, active)
            }
            TsTypeRef::Union(parts) | TsTypeRef::Intersection(parts) => parts
                .iter()
                .all(|part| self.record_result(part, writable, active)),
            _ => {
                let Some((name, _)) = reference(ty) else {
                    return false;
                };
                let Some(alias) = self.aliases.get(name) else {
                    return false;
                };
                if !active.insert(name.into()) {
                    return false;
                }
                let result = self.record_result(&alias.body, writable, active);
                active.remove(name);
                result
            }
        }
    }

    pub(in crate::commands::bind) fn evaluate(self, args: Vec<TsTypeRef>) -> Option<TsTypeRef> {
        let runtime_result = self.runtime_result;
        let (mut evaluator, name, args) = self.with_argument_declarations(&args)?.prepare(args)?;
        if runtime_result {
            // Materialize structural generic aliases reached through the inferred
            // result so their fields are available at the call site.
            evaluator.computed.extend(
                evaluator
                    .aliases
                    .iter()
                    .filter(|(_, alias)| {
                        !alias.type_params.is_empty() && matches!(alias.ty, TsTypeRef::Record(_))
                    })
                    .map(|(name, _)| name.clone()),
            );
        }
        let mut active = ActiveAliases {
            preserve_object_bounds: runtime_result,
            ..Default::default()
        };
        let alias = evaluator.aliases.get(&name)?;
        let mut result = if runtime_result && matches!(alias.ty, TsTypeRef::Intersection(_)) {
            // Keep each declared view of the returned JavaScript value.
            let TsTypeRef::Intersection(mut arms) =
                evaluator.instantiate_alias(alias, &args, &mut active)?
            else {
                return None;
            };
            for arm in &mut arms {
                evaluator.normalize(arm, &mut active);
            }
            TsTypeRef::Intersection(arms)
        } else {
            evaluator.expand(&TsTypeRef::Generic { name, args }, &mut active, true)?
        };
        evaluator.project_js_references(&mut result, &mut active);
        Some(result)
    }

    pub(in crate::commands::bind) fn proves_argument(
        self,
        parameter: &str,
        actual: TsTypeRef,
        mut args: Vec<TsTypeRef>,
    ) -> Option<bool> {
        let target = self.aliases.get(&self.root)?;
        let index = target
            .parameters
            .iter()
            .position(|name| name == parameter)?;
        *args.get_mut(index)? = actual;
        let (evaluator, name, args) = self.with_argument_declarations(&args)?.prepare(args)?;
        let target = evaluator.aliases.get(&name)?;
        let bound = target.type_constraints.get(index)?;
        let replacements = target.type_params.iter().cloned().zip(args).collect();
        Some(evaluator.satisfies_bounds(
            &target.type_params[index..=index],
            std::slice::from_ref(bound),
            &replacements,
            &mut ActiveAliases {
                // Keep object intersections intact during assignability checks.
                preserve_object_bounds: true,
                ..Default::default()
            },
        ))
    }

    /// Checks a conditional receiver parameter before the receiver's type arguments are known.
    pub(in crate::commands::bind) fn proves_argument_for_open_receiver(
        self,
        parameter: &str,
        actual: TsTypeRef,
        arity: usize,
    ) -> Option<bool> {
        let target = self.aliases.get(&self.root)?;
        let (argument, receiver_types) = target.parameters.split_last()?;
        let (bound, receiver_bounds) = target.constraints.split_last()?;
        let TsTypeRef::Conditional(conditional) = bound.as_ref()? else {
            return None;
        };
        if argument != parameter
            || target.parameters.len() != arity
            || target.constraints.len() != arity
            || receiver_types.is_empty()
            || receiver_bounds.iter().any(Option::is_some)
            || target.body != TsTypeRef::Named(parameter.into())
            || !conditional.inferred_names().is_empty()
        {
            return None;
        }
        let branches = [&conditional.then_type, &conditional.else_type];
        // Both branches must be provable without substituting the receiver types.
        if branches.iter().any(|branch| {
            target
                .parameters
                .iter()
                .any(|name| mentions_type_parameter(branch, name))
        }) {
            return None;
        }
        let branches = branches.map(TsTypeRef::clone);
        let evaluator = self
            .with_argument_declarations(std::slice::from_ref(&actual))?
            .into_evaluator();
        let mut active = ActiveAliases {
            preserve_object_bounds: true,
            ..Default::default()
        };
        let actual = evaluator.constraint_operand(&actual, &mut active);
        Some(branches.into_iter().all(|branch| {
            let bound = evaluator.constraint_operand(&branch, &mut active);
            actual == bound || evaluator.extends(&actual, &bound, &mut active) == Some(true)
        }))
    }

    fn with_argument_declarations(mut self, args: &[TsTypeRef]) -> Option<Self> {
        let mut names = Vec::new();
        for mut arg in args.iter().cloned() {
            referenced_types(&mut arg, &mut names);
        }
        let mut linked = BTreeSet::new();
        for name in names {
            if !linked.insert(name.clone()) {
                continue;
            }
            let Some(data) = crate::support::js_binding_registry::typescript_type_program(&name)
            else {
                continue;
            };
            let mut other: TypeProgram = serde_json::from_value(data.clone()).ok()?;
            if name != other.root {
                other
                    .aliases
                    .insert(name.clone(), other.aliases.get(&other.root)?.clone());
                other.computed.insert(name);
            }
            merge_declarations(&mut self.aliases, other.aliases)?;
            merge_declarations(&mut self.records, other.records)?;
            merge_declarations(&mut self.signatures, other.signatures)?;
            merge_declarations(&mut self.required_methods, other.required_methods)?;
            self.computed.extend(other.computed);
            self.host_records.extend(other.host_records);
            self.remapped_aliases.extend(other.remapped_aliases);
            self.interfaces.extend(other.interfaces);
        }
        Some(self)
    }

    fn prepare(self, mut args: Vec<TsTypeRef>) -> Option<(Evaluator, String, Vec<TsTypeRef>)> {
        let target = self.aliases.get(&self.root)?;
        if args.len() > target.parameters.len() {
            return None;
        }
        while args.len() < target.parameters.len() {
            let mut default = target.defaults.get(args.len())?.clone()?;
            let parameters = target
                .parameters
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect();
            substitute(&mut default, &parameters);
            args.push(default);
        }
        let root = self.root.clone();
        Some((self.into_evaluator(), root, args))
    }

    fn into_evaluator(self) -> Evaluator {
        let aliases = self
            .aliases
            .into_iter()
            .map(|(name, alias)| {
                let declaration = alias.into_declaration(&name);
                (name, declaration)
            })
            .collect::<BTreeMap<_, _>>();
        Evaluator {
            remapped_aliases: self.remapped_aliases,
            open_computed: self
                .computed
                .iter()
                .filter(|name| {
                    aliases
                        .get(*name)
                        .is_some_and(|alias| !alias.type_params.is_empty())
                })
                .cloned()
                .collect(),
            aliases,
            computed: self.computed,
            computed_properties: BTreeMap::new(),
            host_records: self.host_records,
            signatures: self.signatures,
            records: self.records,
            methods: BTreeMap::new(),
            replayed_required_methods: self.required_methods,
            interfaces: self.interfaces,
        }
    }
}

fn fresh_key_domain(keys: &TsTypeRef) -> bool {
    match keys {
        TsTypeRef::StringKeys(_)
        | TsTypeRef::StringLiteral(_)
        | TsTypeRef::TemplateLiteral { .. }
        | TsTypeRef::Primitive(TsPrimitiveType::String)
        | TsTypeRef::Never => true,
        TsTypeRef::Union(parts) => parts.iter().all(fresh_key_domain),
        _ => false,
    }
}

fn merge_declarations<T: PartialEq>(
    current: &mut BTreeMap<String, T>,
    extra: BTreeMap<String, T>,
) -> Option<()> {
    for (path, declaration) in extra {
        use std::collections::btree_map::Entry;
        match current.entry(path) {
            Entry::Occupied(existing) if existing.get() != &declaration => return None,
            Entry::Occupied(_) => {}
            Entry::Vacant(entry) => {
                entry.insert(declaration);
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialized_alias_keeps_dependencies_defaults_and_bounds() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Root.d.ts");
        std::fs::write(
            &source,
            r#"
            export type Payload<T> = { readonly payload: T };
            export type Select<T extends { name: string }, Key extends string = "label"> =
                { [K in Key]: Payload<T["name"]> };
            export type Unrelated = number;
            "#,
        )
        .unwrap();
        let mut manifest = serde_json::from_value(serde_json::json!({
            "schema": "terlan.std.js.input-manifest.v1",
            "generator": {
                "name": "terlc", "version": env!("CARGO_PKG_VERSION"),
                "profile": "typescript-declarations", "oxc_parser": true
            },
            "target_profile": "js.browser",
            "source_package": {"name": "fixture", "version": "local", "resolution": "Root.d.ts"},
            "inputs": [{
                "path": "Root.d.ts", "sha256": crate::support::sha256sum_file(&source).unwrap(),
                "kind": "typescript-declaration", "namespace": "fixture.sdk"
            }],
            "computed_aliases": [{"source": "fixture.sdk.Select"}]
        }))
        .unwrap();
        let mut file = crate::commands::bind::ts_parser_adapter::load_declaration_graph(
            root.path(),
            &mut manifest,
        )
        .unwrap();
        let program = file.type_programs.remove("fixture.sdk.Select").unwrap();
        assert!(program.aliases.contains_key("fixture.sdk.Payload"));
        assert!(!program.aliases.contains_key("fixture.sdk.Unrelated"));
        let encoded = serde_json::to_value(&program).unwrap();
        let restored: TypeProgram = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, program);
        let input = TsTypeRef::Record(vec![TsRecordField {
            name: "name".into(),
            private_symbol: false,
            optional: false,
            readonly: false,
            ty: TsTypeRef::StringLiteral("example".into()),
        }]);
        assert_eq!(
            restored
                .clone()
                .proves_argument("T", input.clone(), vec![input.clone()]),
            Some(true)
        );
        assert_eq!(
            restored.clone().proves_argument(
                "T",
                TsTypeRef::Primitive(TsPrimitiveType::Boolean),
                vec![input.clone()]
            ),
            Some(false),
        );
        let output = restored.evaluate(vec![input]).unwrap();
        assert_eq!(output.record_fields().unwrap()[0].name, "label");
    }
}
