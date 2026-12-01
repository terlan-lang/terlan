//! Matches concrete TypeScript values against conditional type patterns.

use super::structural_types::union;
use super::{
    match_template, ActiveAliases, Evaluator, TemplateMatch, TsPrimitiveType, TsTupleElement,
    TsTypeRef,
};
use crate::commands::bind::ts_type_mapping::TsRecordField;
use std::collections::{BTreeMap, BTreeSet};

type Bindings = BTreeMap<String, TsTypeRef>;

impl Evaluator {
    pub(super) fn match_pattern(
        &self,
        check: &TsTypeRef,
        pattern: &TsTypeRef,
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        use TsTypeRef::*;
        match pattern {
            Infer { name, bound } => {
                if matches!(check, Any | Deferred { .. } | UnresolvedGenericArguments(_)) {
                    return None;
                }
                if let Some(bound) = bound {
                    let bound = self.operand(bound, active);
                    if *check != bound && !self.extends(check, &bound, active)? {
                        return Some(false);
                    }
                }
                insert_binding(bindings, name, check.clone())?;
                Some(true)
            }
            Callback {
                params,
                return_type,
            }
            | MethodCallback {
                params,
                return_type,
            } => {
                if let ([Infer { name, bound: None }], Primitive(TsPrimitiveType::Void)) =
                    (params.as_slice(), return_type.as_ref())
                {
                    let value = self.infer_callback_parameter(check, active)?;
                    insert_binding(bindings, name, value)?;
                    Some(true)
                } else if !pattern.inferred_names().is_empty() {
                    self.match_fixed_callback(check, params, return_type, active, bindings)
                } else {
                    self.extends(check, pattern, active)
                }
            }
            RestCallback {
                rest, return_type, ..
            } if matches!(return_type.as_ref(), Infer { .. })
                && self.rest_domain(rest, active) == Some("std.js.Callable.NeverArguments") =>
            {
                let mut results = Vec::new();
                if !self.callback_results(check, active, &mut results)? {
                    return Some(false);
                }
                self.match_pattern(&union(results), return_type, active, bindings)
            }
            PredicateCallback { .. } => self.match_predicate(check, pattern, active, bindings),
            _ if *check == Never => Some(true),
            Record(fields) | ProjectedRecord(fields) => {
                self.match_record(check, fields, active, bindings)
            }
            Tuple(elements) | ReadonlyTuple(elements) => self.match_tuple(
                check,
                elements,
                matches!(pattern, ReadonlyTuple(_)),
                active,
                bindings,
            ),
            Array(item) | ReadonlyArray(item) => self.match_array(
                check,
                item,
                matches!(pattern, ReadonlyArray(_)),
                active,
                bindings,
            ),
            StringRecord(item) if !item.inferred_names().is_empty() => {
                let StringRecord(actual) = check else {
                    return None;
                };
                self.match_pattern(&self.operand(actual, active), item, active, bindings)
            }
            Generic { name, args }
                if !args.is_empty()
                    && args
                        .iter()
                        .all(|arg| matches!(arg, Infer { bound: None, .. })) =>
            {
                if matches!(check, Unknown | Undefined | Null)
                    && self.requires_object_pattern(pattern, &mut Default::default())
                {
                    return Some(false);
                }
                if self.aliases.contains_key(name) {
                    return self.match_alias_pattern(check, name, args, active, bindings);
                }
                let Generic {
                    name: actual,
                    args: arguments,
                } = check
                else {
                    if self
                        .record_fields(check)
                        .is_some_and(|fields| self.has_missing_required_method(name, &fields))
                        || self.has_proven_missing_method(name, |member| {
                            explicit_record_member(check, member, false) == Some(None)
                        })
                    {
                        return Some(false);
                    }
                    return None;
                };
                if name != actual
                    || args.len() != arguments.len()
                    || !(self.methods.contains_key(name) || self.interfaces.contains(name))
                {
                    return None;
                }
                for (argument, infer) in arguments.iter().zip(args) {
                    if !self.match_pattern(argument, infer, active, bindings)? {
                        return Some(false);
                    }
                }
                Some(true)
            }
            Union(_) if pattern.inferred_names().is_empty() => self.extends(check, pattern, active),
            Union(alternatives) => self.match_alternatives(check, alternatives, active, bindings),
            TemplateLiteral { .. } if matches!(check, StringLiteral(_)) => {
                let StringLiteral(value) = check else {
                    unreachable!()
                };
                match match_template(value, pattern) {
                    TemplateMatch::Matched(inferred) => {
                        for (name, value) in inferred {
                            insert_binding(bindings, &name, value)?;
                        }
                        Some(true)
                    }
                    TemplateMatch::Rejected => Some(false),
                    TemplateMatch::Unknown => None,
                }
            }
            _ => self.extends(check, pattern, active),
        }
    }

    fn requires_object_pattern(&self, pattern: &TsTypeRef, active: &mut BTreeSet<String>) -> bool {
        match pattern {
            TsTypeRef::Object | TsTypeRef::ObjectBound | TsTypeRef::StringRecord(_) => true,
            TsTypeRef::Record(fields)
            | TsTypeRef::ProjectedRecord(fields)
            | TsTypeRef::HostRecord(fields) => fields.iter().any(|field| !field.optional),
            TsTypeRef::Intersection(parts) => parts
                .iter()
                .any(|part| self.requires_object_pattern(part, active)),
            TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => {
                self.interfaces.contains(name)
                    || self.aliases.get(name).is_some_and(|alias| {
                        if !active.insert(name.clone()) {
                            return false;
                        }
                        let result = self.requires_object_pattern(&alias.ty, active);
                        active.remove(name);
                        result
                    })
            }
            _ => false,
        }
    }

    // Recover inference candidates from unconditional fields, then check the
    // complete instantiated alias, including dependent fields.
    fn match_alias_pattern(
        &self,
        check: &TsTypeRef,
        name: &str,
        arguments: &[TsTypeRef],
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        let alias = self.aliases.get(name)?;
        if alias.type_params.len() != arguments.len() {
            return None;
        }
        let fields = self.record_fields(check);
        let parameters: BTreeMap<_, _> = alias.type_params.iter().zip(arguments).collect();
        let mut candidate = bindings.clone();
        let mut pending = vec![&alias.ty];
        while let Some(part) = pending.pop() {
            if let TsTypeRef::Intersection(parts) = part {
                pending.extend(parts);
            } else if let Some(pattern_fields) = part.record_fields() {
                for field in pattern_fields {
                    if !field.optional
                        && fields.as_ref().is_some_and(|fields| {
                            !fields
                                .iter()
                                .any(|actual| actual.same_key(field) && !actual.optional)
                        })
                        && (field.private_symbol
                            || crate::commands::bind::type_projection::object_excludes_field(
                                &field.name,
                            ))
                    {
                        return Some(false);
                    }
                    let Some(pattern) = self.alias_inference_pattern(&field.ty, &parameters) else {
                        continue;
                    };
                    let selected = match &fields {
                        Some(fields) => fields.iter().find(|actual| actual.same_key(field)),
                        None => explicit_record_member(check, &field.name, field.private_symbol)?,
                    };
                    let Some(actual) = selected else {
                        if !field.optional {
                            return Some(false);
                        }
                        continue;
                    };
                    let actual = if actual.optional {
                        without_optional_undefined(actual.ty.clone())
                    } else {
                        actual.ty.clone()
                    };
                    if !self.match_pattern(&actual, &pattern, active, &mut candidate)? {
                        return Some(false);
                    }
                }
            }
        }
        let mut arguments = arguments.to_vec();
        for (index, argument) in arguments.iter_mut().enumerate() {
            let TsTypeRef::Infer { name, bound: None } = argument else {
                return None;
            };
            if let Some(value) = candidate.get(name) {
                *argument = value.clone();
                continue;
            }
            let mut bound = alias.type_constraints.get(index)?.clone()?;
            if fields.is_none()
                || !self.excludes_alias_inference(
                    &alias.ty,
                    check,
                    &alias.type_params[index],
                    &mut BTreeSet::new(),
                )
                || alias
                    .type_params
                    .iter()
                    .any(|parameter| refers_to(&bound, parameter))
            {
                return None;
            }
            bound = self.operand(&bound, active);
            insert_binding(&mut candidate, name, bound.clone())?;
            *argument = bound;
        }
        let applied = TsTypeRef::Generic {
            name: name.into(),
            args: arguments,
        };
        let expected = self.operand(&applied, active);
        let matched = *check == expected || self.extends(check, &expected, active)?;
        if matched {
            *bindings = candidate;
        }
        Some(matched)
    }

    fn alias_inference_pattern(
        &self,
        field: &TsTypeRef,
        parameters: &BTreeMap<&String, &TsTypeRef>,
    ) -> Option<TsTypeRef> {
        let parameter = |ty: &TsTypeRef| match ty {
            TsTypeRef::Named(name) => parameters.get(name).map(|value| (**value).clone()),
            _ => None,
        };
        if let Some(pattern) = parameter(field) {
            return Some(pattern);
        }
        // A covariant callback result can supply type arguments through an
        // explicit instance of the same interface. Leave other occurrences
        // unresolved until their variance and inference are known.
        let TsTypeRef::Callback {
            params,
            return_type,
        } = field
        else {
            return None;
        };
        let TsTypeRef::Generic { name, args } = return_type.as_ref() else {
            return None;
        };
        if args.is_empty()
            || !self.interfaces.contains(name)
            || params
                .iter()
                .any(|param| parameters.keys().any(|name| refers_to(param, name)))
        {
            return None;
        }
        Some(TsTypeRef::Callback {
            params: params.clone(),
            return_type: Box::new(TsTypeRef::Generic {
                name: name.clone(),
                args: args.iter().map(parameter).collect::<Option<Vec<_>>>()?,
            }),
        })
    }

    /// A constraint is the inference result only when the source supplies no
    /// values from which this parameter could be inferred.
    fn excludes_alias_inference(
        &self,
        pattern: &TsTypeRef,
        actual: &TsTypeRef,
        parameter: &str,
        active: &mut BTreeSet<String>,
    ) -> bool {
        if !refers_to(pattern, parameter) {
            return true;
        }
        if let Some(fields) = pattern.record_fields() {
            return self.record_fields(actual).is_some_and(|actual| {
                fields.iter().all(|pattern| {
                    actual
                        .iter()
                        .find(|field| field.same_key(pattern))
                        .is_none_or(|field| {
                            self.excludes_alias_inference(&pattern.ty, &field.ty, parameter, active)
                        })
                })
            });
        }
        match pattern {
            TsTypeRef::Indexed { .. } => true,
            TsTypeRef::Intersection(parts) | TsTypeRef::Union(parts) => parts
                .iter()
                .all(|part| self.excludes_alias_inference(part, actual, parameter, active)),
            TsTypeRef::Conditional(test) => {
                self.excludes_alias_inference(&test.then_type, actual, parameter, active)
                    && self.excludes_alias_inference(&test.else_type, actual, parameter, active)
            }
            TsTypeRef::MappedRecord {
                keys, remap: None, ..
            } if matches!(keys.as_ref(), TsTypeRef::KeyOf(object) if matches!(object.as_ref(), TsTypeRef::Indexed { .. })) =>
            {
                // A concrete record cannot reverse-infer a type parameter
                // through a mapped key domain of the form keyof T[Key].
                self.record_fields(actual).is_some()
            }
            TsTypeRef::Generic { name, args } => {
                let Some(alias) = self.aliases.get(name) else {
                    return false;
                };
                if alias.type_params.len() != args.len() || !active.insert(name.clone()) {
                    return false;
                }
                let mut body = alias.ty.clone();
                super::substitute(
                    &mut body,
                    &alias
                        .type_params
                        .iter()
                        .cloned()
                        .zip(args.iter().cloned())
                        .collect(),
                );
                let excluded = self.excludes_alias_inference(&body, actual, parameter, active);
                active.remove(name);
                excluded
            }
            _ => false,
        }
    }

    fn match_fixed_callback(
        &self,
        check: &TsTypeRef,
        expected: &[TsTypeRef],
        result: &TsTypeRef,
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        use TsTypeRef::*;
        let (Callback {
            params,
            return_type,
        }
        | MethodCallback {
            params,
            return_type,
        }) = check
        else {
            return self.extends(
                check,
                &Callback {
                    params: expected.to_vec(),
                    return_type: Box::new(result.clone()),
                },
                active,
            );
        };
        if params.len() != expected.len() {
            return None;
        }
        for (actual, expected) in params.iter().zip(expected) {
            let actual = self.operand(actual, active);
            let expected = self.operand(expected, active);
            let matches = if matches!(expected, Infer { .. }) {
                self.match_pattern(&actual, &expected, active, bindings)?
            } else if expected.inferred_names().is_empty() {
                actual == expected || self.extends(&expected, &actual, active)?
            } else {
                return None;
            };
            if !matches {
                return Some(false);
            }
        }
        if *result == Primitive(TsPrimitiveType::Void) {
            return Some(true);
        }
        let actual = self.operand(return_type, active);
        self.match_pattern(&actual, result, active, bindings)
    }

    fn match_predicate(
        &self,
        check: &TsTypeRef,
        pattern: &TsTypeRef,
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        use TsTypeRef::*;
        let PredicateCallback {
            params: expected,
            rest: expected_rest,
            subject,
            narrowed,
        } = pattern
        else {
            unreachable!();
        };
        let (params, rest, actual_subject, actual_result) = match check {
            PredicateCallback {
                params,
                rest,
                subject,
                narrowed,
            } => (params, rest, subject, narrowed),
            Callback { .. }
            | RestCallback { .. }
            | Constructor(_)
            | ConstructorType
            | Primitive(_)
            | Record(_)
            | ProjectedRecord(_)
            | StringRecord(_)
            | Unknown => return Some(false),
            _ => return None,
        };
        if subject != actual_subject || (expected_rest.is_none() && params.len() > expected.len()) {
            return Some(false);
        }
        if expected_rest.as_ref().is_some_and(|rest| {
            self.rest_domain(rest, active) != Some("std.js.Callable.NeverArguments")
        }) {
            return None;
        }
        if let Some(rest) = rest {
            if params.len() < expected.len()
                || !matches!(self.operand(rest, active), Array(_) | ReadonlyArray(_))
            {
                return None;
            }
        }
        for (actual, given) in params.iter().zip(expected) {
            let input = self.operand(actual, active);
            let given = self.operand(given, active);
            if input == given || input == Any {
                continue;
            }
            if given == Unknown
                && matches!(
                    input,
                    Never
                        | BrandedPrimitive { .. }
                        | Primitive(_)
                        | StringLiteral(_)
                        | NumberLiteral(_)
                        | BooleanLiteral(_)
                        | Null
                        | Undefined
                        | Object
                        | Record(_)
                        | ProjectedRecord(_)
                        | StringRecord(_)
                        | Array(_)
                        | ReadonlyArray(_)
                        | Tuple(_)
                        | ReadonlyTuple(_)
                )
            {
                return Some(false);
            }
            if !self.extends(&given, &input, active)? {
                return Some(false);
            }
        }
        let actual_result = self.operand(actual_result, active);
        self.match_pattern(&actual_result, narrowed, active, bindings)
    }

    fn callback_results(
        &self,
        check: &TsTypeRef,
        active: &mut ActiveAliases,
        results: &mut Vec<TsTypeRef>,
    ) -> Option<bool> {
        use TsTypeRef::*;
        match check {
            Callback { return_type, .. }
            | MethodCallback { return_type, .. }
            | RestCallback { return_type, .. } => {
                results.push(self.operand(return_type, active));
            }
            PredicateCallback { .. } => results.push(Primitive(TsPrimitiveType::Boolean)),
            Never => results.push(Unknown),
            Union(members) => {
                for member in members {
                    if !self.callback_results(member, active, results)? {
                        return Some(false);
                    }
                }
            }
            Primitive(_)
            | BrandedPrimitive { .. }
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | Null
            | Undefined
            | Object
            | Unknown
            | Record(_)
            | ProjectedRecord(_)
            | StringRecord(_)
            | Array(_)
            | ReadonlyArray(_)
            | Tuple(_)
            | ReadonlyTuple(_)
            | ConstructorType
            | Constructor(_) => return Some(false),
            other if self.record_fields(other).is_some() => return Some(false),
            _ => return None,
        }
        Some(true)
    }

    pub(super) fn awaited_type(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        self.awaited_value(ty, active, 64)
    }

    fn awaited_value(
        &self,
        ty: &TsTypeRef,
        active: &mut ActiveAliases,
        depth: usize,
    ) -> Option<TsTypeRef> {
        use TsTypeRef::*;
        let depth = depth.checked_sub(1)?;
        let value = self.operand(ty, active);
        match value {
            Generic { ref name, ref args }
                if matches!(
                    name.as_str(),
                    "Promise" | "PromiseLike" | "std.js.Promise" | "std.js.PromiseLike"
                ) =>
            {
                let [result] = args.as_slice() else {
                    return None;
                };
                self.awaited_value(result, active, depth)
            }
            Union(items) => Some(union(
                items
                    .iter()
                    .map(|item| self.awaited_value(item, active, depth))
                    .collect::<Option<_>>()?,
            )),
            Primitive(_)
            | BrandedPrimitive { .. }
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | Null
            | Undefined
            | Never
            | Any
            | Unknown
            | Object
            | Array(_)
            | ReadonlyArray(_)
            | Tuple(_)
            | ReadonlyTuple(_)
            | StringRecord(_) => Some(value),
            value => {
                let fields = self.record_fields(&value)?;
                fields
                    .iter()
                    .all(|field| field.string_name() != Some("then") || field.optional)
                    .then_some(value)
            }
        }
    }

    fn infer_callback_parameter(
        &self,
        check: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        use TsTypeRef::*;
        if *check == Never {
            // A matched `never` supplies no contravariant candidates.
            return Some(Unknown);
        }
        let alternatives = match check {
            Union(alternatives) => alternatives.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut candidates = Vec::new();
        for alternative in alternatives {
            // The pattern's void result ignores any value returned by the source callback.
            let (Callback { params, .. } | MethodCallback { params, .. }) = alternative else {
                return None;
            };
            let [parameter] = params.as_slice() else {
                return None;
            };
            let candidate = self.operand(parameter, active);
            // A distributive Boolean alias can represent two separate
            // signatures. Its single neutral Boolean type cannot prove that.
            if matches!(
                candidate,
                Any | Primitive(TsPrimitiveType::Boolean)
                    | Deferred { .. }
                    | UnresolvedGenericArguments(_)
            ) {
                return None;
            }
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
        if candidates.len() == 1 {
            candidates.pop()
        } else {
            Some(Intersection(candidates))
        }
    }

    fn match_alternatives(
        &self,
        check: &TsTypeRef,
        alternatives: &[TsTypeRef],
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        let mut matched = None;
        for alternative in alternatives {
            let mut candidate = bindings.clone();
            if self.match_pattern(check, alternative, active, &mut candidate)? {
                if matched
                    .as_ref()
                    .is_some_and(|previous| *previous != candidate)
                {
                    return None;
                }
                matched = Some(candidate);
            }
        }
        if let Some(matched) = matched {
            *bindings = matched;
            return Some(true);
        }
        Some(false)
    }

    pub(super) fn match_record(
        &self,
        check: &TsTypeRef,
        expected: &[TsRecordField],
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        self.match_record_fields(check, expected, active, bindings, true)
    }

    pub(super) fn match_record_fields(
        &self,
        check: &TsTypeRef,
        expected: &[TsRecordField],
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
        require_weak_overlap: bool,
    ) -> Option<bool> {
        if *check == TsTypeRef::Unknown && expected.iter().any(|field| !field.optional) {
            return Some(false);
        }
        if let TsTypeRef::Union(variants) = check {
            if let [field] = expected {
                if !field.optional && field.readonly {
                    if let TsTypeRef::Infer { name, bound: None } = &field.ty {
                        // A required readonly property contributes a covariant
                        // inference candidate from each member of the union.
                        let mut values = Vec::with_capacity(variants.len());
                        for variant in variants {
                            let mut candidate = BTreeMap::new();
                            if !self.match_record_fields(
                                variant,
                                expected,
                                active,
                                &mut candidate,
                                require_weak_overlap,
                            )? {
                                return Some(false);
                            }
                            values.push(candidate.remove(name)?);
                        }
                        insert_binding(bindings, name, union(values))?;
                        return Some(true);
                    }
                }
            }
            let mut matched = None;
            for variant in variants {
                let mut candidate = bindings.clone();
                if !self.match_record_fields(
                    variant,
                    expected,
                    active,
                    &mut candidate,
                    require_weak_overlap,
                )? {
                    return Some(false);
                }
                if matched
                    .as_ref()
                    .is_some_and(|previous| *previous != candidate)
                {
                    return None;
                }
                matched = Some(candidate);
            }
            if let Some(matched) = matched {
                *bindings = matched;
            }
            return Some(true);
        }
        if matches!(
            check,
            TsTypeRef::Callback { .. } | TsTypeRef::MethodCallback { .. }
        ) && expected
            .iter()
            .any(|field| !field.optional && !known_function_member(&field.name))
        {
            return Some(false);
        }
        let actual = self.record_fields(check).or_else(|| {
            expected
                .iter()
                .map(|field| {
                    let name = field.string_name()?;
                    if field.optional || !matches!(field.ty, TsTypeRef::MethodCallback { .. }) {
                        return None;
                    }
                    Some(TsRecordField {
                        private_symbol: false,
                        name: name.into(),
                        optional: false,
                        readonly: false,
                        ty: self.required_method_value(check, name, active)?,
                    })
                })
                .collect()
        })?;
        // TypeScript rejects unrelated nonempty objects against a weak type.
        if require_weak_overlap
            && !actual.is_empty()
            && !expected.is_empty()
            && expected.iter().all(|field| field.optional)
            && !actual
                .iter()
                .any(|field| expected.iter().any(|target| target.same_key(field)))
        {
            return Some(false);
        }
        for field in expected {
            let Some(source) = actual.iter().find(|source| source.same_key(field)) else {
                if !field.optional {
                    return Some(false);
                }
                continue;
            };
            if source.optional && !field.optional {
                return Some(false);
            }
            if source.ty == field.ty && field.ty.inferred_names().is_empty() {
                continue;
            }
            let target = self.constraint_operand(&field.ty, active);
            let mut value = if target.inferred_names().is_empty() {
                self.constraint_operand(&source.ty, active)
            } else {
                let resolved = self.operand(&source.ty, active);
                // A declared record union carries the generated constructors
                // and narrowing operations for the inferred JavaScript value.
                if matches!(target, TsTypeRef::Infer { bound: None, .. })
                    && matches!(&source.ty, TsTypeRef::Named(name) if self.aliases.contains_key(name))
                    && matches!(&resolved, TsTypeRef::Union(arms) if arms.iter().all(|arm| {
                        arm.record_fields().is_some()
                            || matches!(arm, TsTypeRef::Intersection(parts)
                                if parts.iter().any(|part| part.record_fields().is_some()))
                    }))
                {
                    source.ty.clone()
                } else {
                    resolved
                }
            };
            if field.optional {
                value = without_optional_undefined(value);
                if value == TsTypeRef::Undefined {
                    match target {
                        TsTypeRef::Infer { bound: Some(_), .. } => return None,
                        TsTypeRef::Infer { bound: None, .. } => {}
                        _ => continue,
                    }
                }
            }
            if !self.match_pattern(&value, &target, active, bindings)? {
                return Some(false);
            }
        }
        Some(true)
    }

    pub(super) fn match_index_signature(
        &self,
        fields: &[TsRecordField],
        expected: &TsTypeRef,
        active: &mut ActiveAliases,
    ) -> Option<bool> {
        let expected = self.operand(expected, active);
        for field in fields.iter().filter(|field| !field.private_symbol) {
            let mut value = self.operand(&field.ty, active);
            if field.optional {
                value = without_optional_undefined(value);
            }
            if value != expected && !self.extends(&value, &expected, active)? {
                return Some(false);
            }
        }
        Some(true)
    }

    fn match_tuple(
        &self,
        check: &TsTypeRef,
        expected: &[TsTupleElement],
        readonly: bool,
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        use TsTypeRef::*;
        if expected.iter().any(|element| element.optional) {
            return None;
        }
        let (prefix, rest, suffix) = match expected.iter().position(|element| element.rest) {
            Some(index) => (
                &expected[..index],
                Some(&expected[index].ty),
                &expected[index + 1..],
            ),
            None => (expected, None, &[][..]),
        };
        if suffix.iter().any(|element| element.rest) {
            return None;
        }
        let fixed = prefix.len() + suffix.len();
        let source = match check {
            ReadonlyTuple(_) | ReadonlyArray(_) if !readonly => return Some(false),
            Record(fields) | ProjectedRecord(fields)
                if !fields
                    .iter()
                    .any(|field| field.string_name() == Some("length")) =>
            {
                return Some(false)
            }
            Primitive(_)
            | StringLiteral(_)
            | NumberLiteral(_)
            | BooleanLiteral(_)
            | Null
            | Undefined
            | StringRecord(_)
            | Callback { .. }
            | MethodCallback { .. }
            | RestCallback { .. }
            | PredicateCallback { .. }
            | Constructor(_)
            | ConstructorType => return Some(false),
            Tuple(source) | ReadonlyTuple(source) => source,
            Array(_) | ReadonlyArray(_) if fixed != 0 || rest.is_none() => return Some(false),
            _ => return None,
        };
        if source.iter().any(|element| element.optional) {
            return None;
        }
        let source_rest = source.iter().position(|element| element.rest);
        if let Some(index) = source_rest {
            // Identical tuple layouts let us compare the variable-length slots
            // directly. Other layouts still need a separate length proof.
            if index != prefix.len()
                || source.len() != expected.len()
                || source[index + 1..].iter().any(|element| element.rest)
                || !matches!(self.operand(rest?, active), Array(_) | ReadonlyArray(_))
                || !matches!(
                    self.operand(&source[index].ty, active),
                    Array(_) | ReadonlyArray(_)
                )
            {
                return None;
            }
        }
        if source.len() < fixed || (rest.is_none() && source.len() != fixed) {
            return Some(false);
        }
        let suffix_start = source.len() - suffix.len();
        let fixed_pairs = source
            .iter()
            .zip(prefix)
            .chain(source[suffix_start..].iter().zip(suffix));
        for (actual, expected) in fixed_pairs {
            let actual = self.operand(&actual.ty, active);
            let expected = self.operand(&expected.ty, active);
            if !self.match_pattern(&actual, &expected, active, bindings)? {
                return Some(false);
            }
        }
        if let Some(rest) = rest {
            let captured = match source_rest {
                Some(index) => self.operand(&source[index].ty, active),
                None => Tuple(source[prefix.len()..suffix_start].to_vec()),
            };
            self.match_pattern(&captured, rest, active, bindings)
        } else {
            Some(true)
        }
    }

    fn match_array(
        &self,
        check: &TsTypeRef,
        expected: &TsTypeRef,
        readonly: bool,
        active: &mut ActiveAliases,
        bindings: &mut Bindings,
    ) -> Option<bool> {
        use TsTypeRef::*;
        let actual = match check {
            ReadonlyTuple(_) | ReadonlyArray(_) if !readonly => return Some(false),
            Primitive(_) | StringLiteral(_) | NumberLiteral(_) | BooleanLiteral(_) | Null
            | Undefined => return Some(false),
            Record(fields) | ProjectedRecord(fields)
                if !fields
                    .iter()
                    .any(|field| field.string_name() == Some("length")) =>
            {
                return Some(false)
            }
            Array(item) | ReadonlyArray(item) => self.operand(item, active),
            Tuple(elements) | ReadonlyTuple(elements)
                if elements.iter().all(|element| !element.rest) =>
            {
                union(
                    elements
                        .iter()
                        .map(|element| {
                            let value = self.operand(&element.ty, active);
                            if element.optional {
                                union(vec![value, Undefined])
                            } else {
                                value
                            }
                        })
                        .collect(),
                )
            }
            _ => return None,
        };
        let expected = self.operand(expected, active);
        if actual == expected && !matches!(actual, Deferred { .. } | UnresolvedGenericArguments(_))
        {
            return Some(true);
        }
        self.match_pattern(&actual, &expected, active, bindings)
    }
}

/// A property can be inferred across unresolved record branches only when the
/// same field is present in each branch. This also proves uniform absence.
fn explicit_record_member<'a>(
    record: &'a TsTypeRef,
    name: &str,
    private_symbol: bool,
) -> Option<Option<&'a TsRecordField>> {
    if let Some(fields) = record.record_fields() {
        return Some(
            fields
                .iter()
                .find(|field| field.name == name && field.private_symbol == private_symbol),
        );
    }
    match record {
        TsTypeRef::Intersection(parts) => {
            let mut result = None;
            for part in parts {
                if let Some(field) = explicit_record_member(part, name, private_symbol)? {
                    if result.is_some_and(|previous| previous != field) {
                        return None;
                    }
                    result = Some(field);
                }
            }
            Some(result)
        }
        TsTypeRef::Conditional(condition) => {
            let then_field = explicit_record_member(&condition.then_type, name, private_symbol)?;
            let else_field = explicit_record_member(&condition.else_type, name, private_symbol)?;
            (then_field == else_field).then_some(then_field)
        }
        _ => None,
    }
}

fn refers_to(ty: &TsTypeRef, name: &str) -> bool {
    fn visit(ty: &mut TsTypeRef, name: &str) -> bool {
        if matches!(ty, TsTypeRef::Named(parameter) if parameter == name) {
            return true;
        }
        let mut found = false;
        ty.for_each_child_mut(|child| found |= visit(child, name));
        found
    }
    visit(&mut ty.clone(), name)
}

fn insert_binding(bindings: &mut Bindings, name: &str, value: TsTypeRef) -> Option<()> {
    if let Some(previous) = bindings.get(name) {
        return (*previous == value).then_some(());
    }
    bindings.insert(name.into(), value);
    Some(())
}

/// A bare signature can have members from Function and Object even though
/// `keyof` reports no declared keys. Leave tests of those members undecided.
fn known_function_member(name: &str) -> bool {
    matches!(
        name,
        "apply"
            | "arguments"
            | "bind"
            | "call"
            | "caller"
            | "constructor"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "length"
            | "name"
            | "propertyIsEnumerable"
            | "prototype"
            | "toLocaleString"
            | "toString"
            | "valueOf"
    )
}

pub(super) fn without_optional_undefined(value: TsTypeRef) -> TsTypeRef {
    match value {
        TsTypeRef::Union(mut items) => {
            items.retain(|item| *item != TsTypeRef::Undefined);
            if items.is_empty() {
                TsTypeRef::Undefined
            } else {
                union(items)
            }
        }
        other => other,
    }
}
