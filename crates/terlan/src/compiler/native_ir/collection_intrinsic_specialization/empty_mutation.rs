//! Checked first-use inference for fresh persistent collection bindings.

use super::*;

#[cfg(test)]
#[path = "empty_mutation_test.rs"]
mod tests;

#[derive(Clone, Copy)]
enum Collection {
    List,
    BottomList,
    Map,
    Set,
}

/// Finds a checked use of a fresh binding, respecting intervening lexical scope.
pub(super) fn infer_binding_use(
    binding: &CoreLetBinding,
    later: &[CoreLetBinding],
    body: &CoreExpr,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let CorePattern::Var(name) = &binding.pattern else {
        return None;
    };
    let inference = UseInference {
        name,
        record: matches!(binding.value, CoreExpr::Map(_)),
        branch: matches!(binding.value, CoreExpr::Case { .. } | CoreExpr::If { .. }),
        collection: empty_collection(&binding.value, functions, module),
        functions,
        module,
    };
    if matches!(inference.collection, Some(Collection::BottomList)) {
        return None;
    }
    let witness = inference.sequence(later, body, variables)?;
    // Only an actual witness could pin a polymorphic bottom list. Do not
    // recursively specialize a cloned initializer merely to discard it.
    if inference.collection.is_none()
        && specialize_expr(&mut binding.value.clone(), variables, functions, module)
            .as_ref()
            .is_some_and(super::super::super::empty_list_values::is_bottom_list)
    {
        return None;
    }
    Some(witness)
}

fn empty_collection(
    expr: &CoreExpr,
    functions: &FunctionTypes,
    module: &str,
) -> Option<Collection> {
    match expr {
        CoreExpr::List(items) if items.is_empty() => Some(Collection::BottomList),
        CoreExpr::Intrinsic(call) => match call.id {
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew)
                if super::super::super::empty_list_values::is_bottom_list(&call.return_type) =>
            {
                Some(Collection::BottomList)
            }
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew) => Some(Collection::List),
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew) => Some(Collection::Map),
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::SetNew) => Some(Collection::Set),
            _ => None,
        },
        CoreExpr::Call { function, args, .. } if args.is_empty() => {
            let signature = function_signature(functions, module, function, 0)?;
            generic_collection_result(signature)
        }
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            ..
        } if args.is_empty() => {
            let signature = function_signature(functions, owner, function, 0)?;
            generic_collection_result(signature)
        }
        CoreExpr::Cast { expr, target_type }
            if list_element(target_type).is_some()
                || map_elements(target_type).is_some()
                || set_element(target_type).is_some() =>
        {
            empty_collection(expr, functions, module)
        }
        _ => None,
    }
}

/// Return-only collection parameters acquire their type from the checked use.
/// This retains the call and its effects; it only supplies its generic witness.
fn generic_collection_result(signature: &FunctionSignature) -> Option<Collection> {
    if signature.generic_params.is_empty() {
        return None;
    }
    let result = &signature.result;
    if list_element(result).is_some() {
        Some(Collection::List)
    } else if map_elements(result).is_some() {
        Some(Collection::Map)
    } else if set_element(result).is_some() {
        Some(Collection::Set)
    } else {
        None
    }
}

struct UseInference<'a> {
    name: &'a str,
    record: bool,
    branch: bool,
    collection: Option<Collection>,
    functions: &'a FunctionTypes,
    module: &'a str,
}

impl UseInference<'_> {
    fn union_field(&self, expr: &CoreExpr) -> Option<CoreType> {
        let is_local = |arg: &CoreExpr| matches!(arg, CoreExpr::Var(name) if name == self.name);
        let declaration = |name: &str| {
            let (owner, local) = name.rsplit_once('.').unwrap_or((self.module, name));
            self.functions
                .get(&(owner.to_owned(), nominal_type_key(local), 0))
        };
        let (signature, field) = match expr {
            CoreExpr::ConstructorCall {
                constructor,
                constructor_identity,
                args,
                ..
            } => {
                let index = args.iter().position(is_local)?;
                let signature =
                    declaration(constructor_identity.as_deref().unwrap_or(constructor))?;
                let CoreType::Struct { fields, .. } = &signature.result else {
                    return None;
                };
                if fields.len() != args.len() {
                    return None;
                }
                (signature, &fields[index].ty)
            }
            CoreExpr::RecordConstruct { name, fields }
            | CoreExpr::TemplateInstantiate { name, fields } => {
                let key = &fields.iter().find(|field| is_local(&field.value))?.key;
                let signature = declaration(name)?;
                (signature, named_field_type(&signature.result, key)?)
            }
            _ => return None,
        };
        (matches!(field, CoreType::Union(_))
            && !super::super::super::generic_specialization::contains_generic_parameter(
                field,
                &signature.generic_params,
            ))
        .then(|| field.clone())
    }

    fn sequence(
        &self,
        bindings: &[CoreLetBinding],
        body: &CoreExpr,
        variables: &HashMap<String, CoreType>,
    ) -> Option<CoreType> {
        // Every witness must mention the local. A shadowing occurrence is
        // harmless here; the lexical checks below still decide binding identity.
        // Keep the whole suffix available when following a record via a list.
        let mentions = |expr: &CoreExpr| {
            let mut found = false;
            super::super::super::application::dynamic_targets::walk_expressions(
                expr,
                &mut |node| {
                    found |= matches!(node, CoreExpr::Var(name) if name == self.name);
                },
            );
            found
        };
        let last = if mentions(body) {
            bindings.len()
        } else {
            bindings
                .iter()
                .rposition(|binding| mentions(&binding.value))?
        };
        if bindings.is_empty() {
            return self.expression(body, variables);
        }
        let mut variables = variables.clone();
        for (index, binding) in bindings.iter().enumerate() {
            // A local record can reach a parameter through a let-bound list.
            // Look up the list use only once and stop at lexical rebinding.
            if self.record && list_contains_local(&binding.value, self.name) {
                if let CorePattern::Var(list) = &binding.pattern {
                    let consumer = UseInference {
                        name: list,
                        record: false,
                        branch: false,
                        collection: None,
                        functions: self.functions,
                        module: self.module,
                    };
                    if let Some(CoreType::List(element)) =
                        consumer.sequence(&bindings[index + 1..], body, &variables)
                    {
                        if matches!(*element, CoreType::Map(_)) {
                            return Some(*element);
                        }
                    }
                }
            }
            if let Some(ty) = self.expression(&binding.value, &variables) {
                return Some(ty);
            }
            if index == last {
                return None;
            }
            let names =
                super::super::super::expression::free_variable_analysis::pattern_bound_names(
                    &binding.pattern,
                );
            if names.iter().any(|name| name == self.name) {
                return None;
            }
            let ty = specialize_expr(
                &mut binding.value.clone(),
                &variables,
                self.functions,
                self.module,
            );
            for name in names {
                variables.remove(&name);
            }
            if let Some(ty) = ty {
                bind_pattern(&binding.pattern, &ty, &mut variables);
            }
        }
        self.expression(body, &variables)
    }

    fn expression(
        &self,
        expr: &CoreExpr,
        variables: &HashMap<String, CoreType>,
    ) -> Option<CoreType> {
        // A fresh branch stored in a struct needs the field's complete tagged
        // union before its alternatives are assigned native discriminants.
        if self.branch {
            if let Some(ty) = self.union_field(expr) {
                return Some(ty);
            }
        }
        // A read-only list consumer must not pin a fresh empty value's layout:
        // List[Never] can be used independently at multiple element types.
        // Actual mutations still select the binding's concrete element type.
        if !matches!(self.collection, Some(Collection::BottomList)) {
            if let Some(ty) = expected_call_argument_type(
                self.name,
                self.record,
                expr,
                variables,
                self.functions,
                self.module,
            ) {
                return Some(ty);
            }
        }
        let (receiver, method, args) = match expr {
            CoreExpr::Let { bindings, body } => return self.sequence(bindings, body, variables),
            CoreExpr::Cast { expr, .. } => return self.expression(expr, variables),
            CoreExpr::BinaryOp { left, right, .. } => {
                return self
                    .expression(left, variables)
                    .or_else(|| self.expression(right, variables));
            }
            CoreExpr::UnaryOp { operand, .. } => return self.expression(operand, variables),
            CoreExpr::Call { args, .. }
            | CoreExpr::RemoteCall { args, .. }
            | CoreExpr::Tuple(args)
            | CoreExpr::List(args) => {
                return args.iter().find_map(|arg| self.expression(arg, variables));
            }
            // A checked consumer can be nested in a field initializer. Keep
            // searching for its parameter before freezing a record literal
            // to the narrower layout of the variants it happens to contain.
            CoreExpr::RecordConstruct { fields, .. }
            | CoreExpr::TemplateInstantiate { fields, .. }
            | CoreExpr::RecordUpdate { fields, .. }
                if self.record =>
            {
                return fields
                    .iter()
                    .find_map(|field| self.expression(&field.value, variables));
            }
            CoreExpr::Map(fields) if self.record => {
                return fields
                    .iter()
                    .find_map(|field| self.expression(&field.value, variables));
            }
            CoreExpr::ConstructorCall { args, .. } if self.branch || self.record => {
                return args.iter().find_map(|arg| self.expression(arg, variables));
            }
            CoreExpr::If { clauses } => {
                return clauses.iter().find_map(|clause| {
                    self.expression(&clause.condition, variables)
                        .or_else(|| self.expression(&clause.body, variables))
                });
            }
            CoreExpr::Case { scrutinee, clauses } => {
                if let Some(ty) = self.expression(scrutinee, variables) {
                    return Some(ty);
                }
                let ty = specialize_expr(
                    &mut scrutinee.as_ref().clone(),
                    variables,
                    self.functions,
                    self.module,
                );
                return clauses.iter().find_map(|clause| {
                    let names = super::super::super::expression::free_variable_analysis::pattern_bound_names(&clause.pattern);
                    if names.iter().any(|name| name == self.name) {
                        return None;
                    }
                    let mut locals = variables.clone();
                    for name in names { locals.remove(&name); }
                    if let Some(ty) = ty.as_ref() { bind_pattern(&clause.pattern, ty, &mut locals); }
                    clause.guard.as_ref().and_then(|guard| self.expression(guard, &locals))
                        .or_else(|| self.expression(&clause.body, &locals))
                });
            }
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                if params.iter().any(|pattern| {
                    super::super::super::expression::free_variable_analysis::pattern_bound_names(
                        pattern,
                    )
                    .iter()
                    .any(|name| name == self.name)
                }) {
                    return None;
                }
                let locals = super::super::super::generic_specialization::lambda_type_scope(
                    params,
                    parameter_types,
                    variables,
                );
                return self.expression(body, &locals);
            }
            CoreExpr::MutableReceiverCall {
                receiver,
                method,
                args,
                ..
            } => (receiver.as_ref(), method.as_str(), args.as_slice()),
            CoreExpr::Intrinsic(call) => {
                let method = match call.id {
                    CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListPush) => "push",
                    CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapPut) => "put",
                    CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::SetAdd) => "add",
                    _ => return None,
                };
                let (receiver, args) = call.args.split_first()?;
                (receiver, method, args)
            }
            _ => return None,
        };
        if !matches!(receiver, CoreExpr::Var(name) if name == self.name) {
            return None;
        }
        let infer = |value: &CoreExpr| {
            specialize_expr(&mut value.clone(), variables, self.functions, self.module)
        };
        match (self.collection?, method, args) {
            (Collection::List | Collection::BottomList, "push", [value]) => {
                Some(CoreType::List(Box::new(infer(value)?)))
            }
            (Collection::Map, "put", [key, value]) => Some(CoreType::Apply {
                constructor: "Map".to_string(),
                args: vec![infer(key)?, infer(value)?],
            }),
            (Collection::Set, "add", [value]) => Some(CoreType::Apply {
                constructor: "Set".to_string(),
                args: vec![infer(value)?],
            }),
            _ => None,
        }
    }
}
