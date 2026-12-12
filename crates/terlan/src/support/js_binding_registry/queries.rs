use super::*;

impl Registry {
    pub(crate) fn rest_tuple_pack(&self, module: &str, result: &str) -> Option<&Member> {
        self.modules.get(module)?.iter().find(|member| {
            member.arity == 2
                && member.preserves_tuple_tail(result)
                && matches!(member.parameters.as_slice(), [prefix, tail]
                    if prefix.rest && !prefix.optional && !tail.optional)
        })
    }

    pub(crate) fn equivalent_keyed_runtime<'a>(
        &'a self,
        owner: &str,
        provider: &str,
        method: &str,
        arity: usize,
    ) -> Option<&'a str> {
        let left = self.keyed_runtime_member(owner, method, arity)?;
        let right = self.keyed_runtime_member(provider, method, arity)?;
        (left.type_parameters == right.type_parameters
            && Self::equivalent_method_adapters(left, right))
        .then_some(right.name.as_str())
    }

    fn keyed_runtime_member(&self, owner: &str, method: &str, arity: usize) -> Option<&Member> {
        let mut adapters = self.modules.get(owner)?.iter().filter(|member| {
            (member.name == method || member.receiver_alias_of.as_deref() == Some(method))
                && member.kind == "method"
                && member.arity == arity
                && member.fixed_key.is_none()
                && !member.optional_method
        });
        let adapter = adapters.next()?;
        adapters.next().is_none().then_some(adapter)
    }

    pub(crate) fn dependent_method_program(
        &self,
        module: &str,
        method: &str,
        arity: usize,
    ) -> Option<(String, usize)> {
        let base = self.keyed_runtime_member(module, method, arity)?;
        let operation = format!("{module}.{}", base.js_name);
        let key_arity = self
            .typescript_method_programs
            .get(&operation)?
            .get("key_arity")?
            .as_u64()
            .and_then(|arity| usize::try_from(arity).ok())?;
        let prefix = base.parameters.get(..key_arity)?;
        (key_arity >= 2
            && prefix.iter().all(|parameter| {
                !parameter.optional && !parameter.rest && parameter.ty == "std.js.String.JsString"
            }))
        .then_some((operation, key_arity))
    }

    /// Finds a checked projection of a method whose first argument is a string key.
    pub(crate) fn fixed_key_method(
        &self,
        module: &str,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> Option<&str> {
        self.fixed_key_projection(module, method, literal, arity, "method")
    }

    pub(crate) fn fixed_key_module_function(
        &self,
        module: &str,
        function: &str,
        literal: &str,
        arity: usize,
    ) -> Option<&str> {
        self.fixed_key_projection(module, function, literal, arity, "module_function")
    }

    pub(crate) fn closed_key_module_function(
        &self,
        module: &str,
        function: &str,
        literals: &[&str],
        arity: usize,
    ) -> Option<(&str, usize)> {
        let members = self.modules.get(module)?;
        if members.iter().any(|member| {
            member.kind == "module_function"
                && member.name == function
                && member.arity == arity
                && member.fixed_key.is_none()
        }) {
            return None;
        }
        let mut candidates = members.iter().filter_map(|member| {
            let key = member.fixed_key.as_deref()?;
            let consumed = member.fixed_key_prefix.len() + 1;
            (member.kind == "module_function"
                && member.arity + consumed == arity
                && crate::terlan_hir::source_name_to_terlan_identifier(&member.js_name) == function
                && matches_fixed_literals(
                    member
                        .fixed_key_prefix
                        .iter()
                        .map(String::as_str)
                        .chain(std::iter::once(key)),
                    literals.iter().copied().map(Some),
                ))
            .then_some((member.name.as_str(), consumed))
        });
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }

    fn fixed_key_projection(
        &self,
        module: &str,
        source_name: &str,
        literal: &str,
        arity: usize,
        kind: &str,
    ) -> Option<&str> {
        let key = serde_json::from_str::<String>(literal).ok()?;
        let base = self.string_key_call(module, source_name, arity, kind)?;
        self.fixed_key_projection_member(module, base, &key)
            .map(|projection| projection.name.as_str())
    }

    fn fixed_key_projection_member(
        &self,
        module: &str,
        base: &Member,
        key: &str,
    ) -> Option<&Member> {
        let members = self.modules.get(module)?;
        let mut matches = members.iter().filter(|member| {
            member.kind == base.kind
                && member.arity + 1 == base.arity
                && member.js_name == base.js_name
                && member.js_module == base.js_module
                && member.fixed_key.as_deref() == Some(key)
                && member.fixed_key_prefix.is_empty()
                && !member.optional_method
                && member.parameters == base.parameters[1..]
        });
        let projection = matches.next()?;
        matches.next().is_none().then_some(projection)
    }

    /// A singleton key selects the declared result without changing the host call.
    pub(crate) fn literal_result_method(
        &self,
        module: &str,
        method: &str,
        key: &str,
    ) -> Option<&str> {
        let base = self.string_key_call(module, method, 2, "method")?;
        let projection = self.fixed_key_projection_member(module, base, key)?;
        let program = literal_method_result_program(&projection.return_type)?;
        let broad = &base.return_type;
        (self.typescript_type_programs.contains_key(&program)
            && option_payload(broad).is_none()
            && !is_unit_type(broad)
            && !is_cleanup_callback(broad))
        .then_some(projection.name.as_str())
    }

    /// Reports whether an indexed result can use the same JS value as the
    /// corresponding fixed-key projection, without a return adapter.
    pub(crate) fn raw_fixed_key_result(&self, module: &str, method: &str, key: &str) -> bool {
        self.string_key_call(module, method, 2, "method")
            .and_then(|base| self.fixed_key_projection_member(module, base, key))
            .is_some_and(|member| {
                let result = &member.return_type;
                member.predicate_subject.is_none()
                    && option_payload(result).is_none()
                    && !is_unit_type(result)
                    && !is_cleanup_callback(result)
            })
    }

    fn string_key_call(
        &self,
        module: &str,
        name: &str,
        arity: usize,
        kind: &str,
    ) -> Option<&Member> {
        let members = self.modules.get(module)?;
        let mut base = members.iter().filter(|member| {
            member.name == name
                && member.kind == kind
                && member.arity == arity
                && member.fixed_key.is_none()
                && !member.optional_method
                && matches!(member.parameters.as_slice(), [parameter, ..]
                    if !parameter.optional && !parameter.rest
                        && parameter.ty == "std.js.String.JsString")
        });
        let first = base.next()?;
        base.next().is_none().then_some(first)
    }

    /// Finds the indexed overload that precedes a generic string fallback.
    pub(crate) fn indexed_receiver_fallback(
        &self,
        module: &str,
        method: &str,
        receiver: &str,
    ) -> Option<&IndexedReceiverLookup> {
        let base = self.string_key_call(module, method, 2, "method")?;
        if !matches!(base.type_parameters.as_slice(), [result] if result == &base.return_type) {
            return None;
        }
        let mut rules = self
            .indexed_receiver_rules(receiver)
            .iter()
            .filter(|rule| !rule.constrained_only && rule.js_name == base.js_name);
        let rule = rules.next()?;
        rules.next().is_none().then_some(rule)
    }

    pub(crate) fn constrained_receiver_lookup(
        &self,
        receiver: &str,
        method: &str,
        key: Option<&str>,
    ) -> Option<&IndexedReceiverLookup> {
        let rule = self.constrained_receiver_rule(receiver, method)?;
        let unshadowed = match key {
            Some(key) => !rule.static_keys.contains(key),
            None => rule.static_keys.is_empty(),
        };
        unshadowed.then_some(rule)
    }

    pub(crate) fn constrained_receiver_operation(
        &self,
        receiver: &str,
        operation: &str,
    ) -> Option<&IndexedReceiverLookup> {
        self.constrained_receiver_rule(receiver, operation.strip_prefix(INDEXED_METHOD_PREFIX)?)
    }

    pub(crate) fn projected_receiver_methods(
        &self,
        receiver: &str,
    ) -> impl Iterator<Item = (String, usize)> + '_ {
        let constrained = self
            .constrained_receiver_methods(receiver)
            .map(|name| (name, 1));
        let projected = self
            .modules
            .get(receiver)
            .into_iter()
            .flatten()
            .filter_map(|member| {
                let source = member
                    .receiver_alias_of
                    .clone()
                    .or_else(|| fixed_key_source_name(member))?;
                Some((source, member.arity))
            });
        constrained.chain(projected)
    }

    pub(crate) fn constrained_receiver_methods(
        &self,
        receiver: &str,
    ) -> impl Iterator<Item = String> + '_ {
        self.indexed_receiver_rules(receiver)
            .iter()
            .filter(|rule| rule.constrained_only)
            .map(|rule| crate::terlan_hir::source_name_to_terlan_identifier(&rule.js_name))
    }

    pub(crate) fn constrained_receiver_rule(
        &self,
        receiver: &str,
        method: &str,
    ) -> Option<&IndexedReceiverLookup> {
        let mut rules = self.indexed_receiver_rules(receiver).iter().filter(|rule| {
            rule.constrained_only
                && crate::terlan_hir::source_name_to_terlan_identifier(&rule.js_name) == method
        });
        let rule = rules.next()?;
        rules.next().is_none().then_some(rule)
    }

    fn indexed_receiver_rules(&self, receiver: &str) -> &[IndexedReceiverLookup] {
        self.indexed_receiver_lookups
            .get(primary_type_module(receiver))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn has_indexed_receiver(&self, receiver: &str) -> bool {
        !self.indexed_receiver_rules(receiver).is_empty()
    }

    /// Finds projected operations without an ordinary method under the source name.
    pub(crate) fn closed_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().closed, method, literal, arity)
    }

    pub(crate) fn projected_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().projected, method, literal, arity)
    }

    pub(crate) fn dependent_key_methods(
        &self,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &[FixedKeyOperation] {
        self.key_methods(&self.fixed_key_methods().dependent, method, literal, arity)
    }

    pub(crate) fn has_dependent_key_methods(&self, method: &str) -> bool {
        self.fixed_key_methods().dependent.contains_key(method)
    }

    fn key_methods<'a>(
        &self,
        methods: &'a ClosedKeyMethods,
        method: &str,
        literal: &str,
        arity: usize,
    ) -> &'a [FixedKeyOperation] {
        let Some(method) = methods.get(method) else {
            return &[];
        };
        let Ok(key) = serde_json::from_str::<String>(literal) else {
            return &[];
        };
        method.get(&(key, arity)).map_or(&[], Vec::as_slice)
    }

    fn fixed_key_methods(&self) -> &FixedKeyMethods {
        self.fixed_key_methods.get_or_init(|| {
            let mut methods = FixedKeyMethods::default();
            for (module, members) in &self.modules {
                for projection in members {
                    let Some(key) = &projection.fixed_key else {
                        continue;
                    };
                    let Some(method) = fixed_key_source_name(projection) else {
                        continue;
                    };
                    let mut literals = projection.fixed_key_prefix.clone();
                    literals.push(key.clone());
                    let source_arity = projection.arity + literals.len() - 1;
                    let entry = (literals[0].clone(), source_arity);
                    let operation = FixedKeyOperation {
                        module: module.clone(),
                        name: projection.name.clone(),
                        arity: projection.arity,
                        literals,
                    };
                    if operation.consumed() > 1 {
                        methods
                            .dependent
                            .entry(method.clone())
                            .or_default()
                            .entry(entry.clone())
                            .or_default()
                            .push(operation.clone());
                    }
                    if !members.iter().any(|member| {
                        member.kind == "method"
                            && member.arity == source_arity + 1
                            && member.name == method
                            && member.fixed_key.is_none()
                    }) {
                        methods
                            .closed
                            .entry(method.clone())
                            .or_default()
                            .entry(entry.clone())
                            .or_default()
                            .push(operation.clone());
                    }
                    methods
                        .projected
                        .entry(method)
                        .or_default()
                        .entry(entry)
                        .or_default()
                        .push(operation);
                }
            }
            methods
        })
    }

    pub(crate) fn equivalent_fixed_key_adapters(
        &self,
        left: &FixedKeyOperation,
        right: &FixedKeyOperation,
    ) -> bool {
        let (Some(left), Some(right)) = (
            self.binding_member(&left.module, &left.name, left.arity),
            self.binding_member(&right.module, &right.name, right.arity),
        ) else {
            return false;
        };
        Self::equivalent_method_adapters(left, right)
    }

    pub(super) fn binding_member(&self, module: &str, name: &str, arity: usize) -> Option<&Member> {
        self.modules
            .get(module)?
            .iter()
            .find(|member| member.name == name && member.arity == arity)
    }

    pub(crate) fn call_binding(&self, module: &str, name: &str, arity: usize) -> Option<&Member> {
        self.modules.get(module)?.iter().find(|member| {
            member.arity == arity
                && (member.name == name || member.receiver_alias_of.as_deref() == Some(name))
        })
    }

    pub(crate) fn receiver_method_alias(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<&str> {
        self.binding_member(module, name, arity)?
            .receiver_alias_of
            .as_deref()
    }

    /// A closed method query can use receiver syntax when a generated
    /// nominal argument records which TypeScript specialization was selected.
    pub(crate) fn method_query_receiver(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<&str> {
        if name != "invoke" {
            return None;
        }
        let member = self.binding_member(module, name, arity)?;
        if member.kind != "method"
            || member.receiver_type.is_none()
            || member.fixed_key.is_some()
            || member.optional_method
            || !member.type_parameters.is_empty()
        {
            return None;
        }
        let owns_argument = member.parameters.iter().any(|parameter| {
            !parameter.optional
                && !parameter.rest
                && parameter
                    .ty
                    .strip_prefix(module)
                    .is_some_and(|suffix| suffix.starts_with('.'))
                && self.modules.get(&parameter.ty).is_some_and(|operations| {
                    operations
                        .iter()
                        .any(|operation| operation.kind == "record")
                })
        });
        (owns_argument && !member.js_name.is_empty()).then_some(member.js_name.as_str())
    }

    pub(crate) fn receiver_method_overload(
        &self,
        module: &str,
        name: &str,
        arity: usize,
    ) -> Option<(&str, usize)> {
        let members = self.modules.get(module)?;
        let (position, member) = members
            .iter()
            .enumerate()
            .find(|(_, member)| member.name == name && member.arity == arity)?;
        let original = member.receiver_overload_of.as_deref().or_else(|| {
            let source = member.receiver_alias_of.as_deref()?;
            members
                .iter()
                .find(|member| member.name == source)?
                .receiver_overload_of
                .as_deref()
        })?;
        Some((original, position))
    }

    pub(crate) fn equivalent_receiver_aliases(
        &self,
        left: (&str, &str),
        right: (&str, &str),
        arity: usize,
    ) -> bool {
        let (Some(left), Some(right)) = (
            self.binding_member(left.0, left.1, arity),
            self.binding_member(right.0, right.1, arity),
        ) else {
            return false;
        };
        let same_receiver_adapter = matches!(
            left.kind.as_str(),
            "method"
                | "call"
                | "guarded_call"
                | "union_call"
                | "construct"
                | "primitive_narrow"
                | "array_narrow"
                | "nonconstructible_call"
                | "class_construct"
        );
        left.kind == right.kind
            && left.receiver_alias_of == right.receiver_alias_of
            && (same_receiver_adapter || left.receiver_alias_of.is_some())
            && Self::equivalent_method_adapters(left, right)
    }

    pub(super) fn equivalent_method_adapters(left: &Member, right: &Member) -> bool {
        left.js_name == right.js_name
            && left.fixed_key == right.fixed_key
            && left.fixed_key_prefix == right.fixed_key_prefix
            && left.parameters == right.parameters
            && left.return_type == right.return_type
            && left.optional_method == right.optional_method
            && left.predicate_subject == right.predicate_subject
            && left.undefined_only == right.undefined_only
    }
}
