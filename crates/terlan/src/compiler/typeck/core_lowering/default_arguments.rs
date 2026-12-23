//! Declaration-order materialization of named and default call arguments.

use std::collections::HashMap;

use crate::terlan_hir::{ConstructorSignature, ModuleInterface};
use crate::terlan_syntax::{
    SyntaxDeclarationPayload, SyntaxExprFieldOutput, SyntaxExprKind, SyntaxExprOutput,
    SyntaxModuleOutput,
};

use super::super::{CoreConstructorDecl, ResolvedModule};

#[derive(PartialEq)]
struct DefaultParameter {
    name: String,
    default: Option<Box<SyntaxExprOutput>>,
    variadic: bool,
}

type Candidates = Vec<Vec<DefaultParameter>>;
type SignatureMap = HashMap<String, Candidates>;

/// Most visible interfaces contribute no calls to this module. Only index
/// providers that survive call resolution, once each, in their own namespace.
struct Signatures<'a> {
    resolved: &'a ResolvedModule,
    local: SignatureMap,
    providers: HashMap<&'a str, SignatureMap>,
}

impl Signatures<'_> {
    fn candidates(&mut self, remote: Option<&str>, name: &str) -> Option<&Candidates> {
        let (provider, name) = match remote {
            Some(module) => (module, name),
            None => {
                if let Some(local) = self.local.get(name) {
                    return Some(local);
                }
                // A selected type import retains its local spelling until
                // constructor lowering. Do not select a same-named function.
                let imported = self.resolved.imported_types.get(name)?;
                let provider = self.resolved.interface_map.get(&imported.source_module)?;
                if !provider.constructors.contains_key(&imported.source_name)
                    && !provider.struct_fields.contains_key(&imported.source_name)
                {
                    return None;
                }
                (
                    imported.source_module.as_str(),
                    imported.source_name.as_str(),
                )
            }
        };
        let (module, interface) = self.resolved.interface_map.get_key_value(provider)?;
        self.providers
            .entry(module.as_str())
            .or_insert_with(|| provider_signatures(interface))
            .get(name)
    }
}

fn constructor_signatures(declarations: &[ConstructorSignature]) -> Candidates {
    declarations
        .iter()
        .map(|declaration| {
            declaration
                .params
                .iter()
                .map(|param| DefaultParameter {
                    name: param.name.clone(),
                    default: param.default.clone().map(Box::new),
                    variadic: false,
                })
                .chain(declaration.vararg.iter().map(|param| DefaultParameter {
                    name: param.name.clone(),
                    default: None,
                    variadic: true,
                }))
                .collect()
        })
        .collect()
}

/// Expands callable arguments before parser-owned names disappear at CoreIR.
///
/// Imported function calls have already been canonicalized to their provider
/// module when this pass runs. Each accepted call is rewritten to positional
/// declaration order and every omitted slot is populated from the checked
/// structured default stored in HIR.
pub(super) fn materialize_default_call_arguments(
    module: &mut SyntaxModuleOutput,
    resolved: &ResolvedModule,
    constructors: &[CoreConstructorDecl],
) {
    let mut local = local_signatures(module);
    // Only explicit constructors need a separate field layout for self-initialization.
    let mut initializers = HashMap::new();
    for (name, declarations) in &resolved.interface.constructors {
        if let Some(fields) = local.insert(name.clone(), constructor_signatures(declarations)) {
            initializers.insert(name.as_str(), fields);
        }
    }
    let mut signatures = Signatures {
        resolved,
        local,
        providers: HashMap::new(),
    };
    for declaration in &mut module.declarations {
        let active_initializer = match &declaration.payload {
            SyntaxDeclarationPayload::Function { name, .. } => constructors
                .iter()
                .find(|constructor| {
                    constructor
                        .implementation
                        .as_ref()
                        .is_some_and(|implementation| implementation.function == *name)
                })
                .map(|constructor| constructor.name.as_str()),
            _ => None,
        };
        let initializer = active_initializer.and_then(|owner| {
            let fields = initializers.get(owner)?.first()?;
            Some((owner, fields.as_slice()))
        });
        let callables = match &mut declaration.payload {
            SyntaxDeclarationPayload::Function {
                params, clauses, ..
            }
            | SyntaxDeclarationPayload::Method {
                params, clauses, ..
            } => vec![(params, clauses)],
            SyntaxDeclarationPayload::TraitImpl { methods, .. } => methods
                .iter_mut()
                .map(|method| (&mut method.params, &mut method.clauses))
                .collect(),
            _ => continue,
        };
        for (params, clauses) in callables {
            for param in params {
                if let Some(default) = &mut param.default {
                    materialize_expression(default, &mut signatures, initializer);
                }
            }
            for clause in clauses {
                if let Some(guard) = &mut clause.guard {
                    materialize_expression(guard, &mut signatures, initializer);
                }
                materialize_expression(&mut clause.body, &mut signatures, initializer);
            }
        }
    }
}

fn local_signatures(module: &SyntaxModuleOutput) -> SignatureMap {
    let mut signatures = SignatureMap::new();
    for declaration in &module.declarations {
        let (name, parameters) = match &declaration.payload {
            SyntaxDeclarationPayload::Function { name, params, .. } => (
                name,
                params
                    .iter()
                    .map(|param| DefaultParameter {
                        name: param.name.clone(),
                        default: param.default.clone().map(Box::new),
                        variadic: false,
                    })
                    .collect(),
            ),
            SyntaxDeclarationPayload::Struct { name, fields, .. } => (
                name,
                fields
                    .iter()
                    .map(|field| DefaultParameter {
                        name: field.name.clone(),
                        default: field.default.clone().map(Box::new),
                        variadic: false,
                    })
                    .collect(),
            ),
            _ => continue,
        };
        signatures.entry(name.clone()).or_default().push(parameters);
    }
    signatures
}

fn provider_signatures(interface: &ModuleInterface) -> SignatureMap {
    let mut signatures = SignatureMap::new();
    // Implicit imported constructors have field metadata but no constructor
    // signature. Use the provider's layout before dropping argument labels.
    // Explicit constructors replace the implicit field layout below.
    for (name, fields) in &interface.struct_fields {
        if !interface.public_types.contains(name) || fields.iter().any(|field| field.is_private) {
            continue;
        }
        signatures.insert(
            name.clone(),
            vec![fields
                .iter()
                .map(|field| DefaultParameter {
                    name: field.name.clone(),
                    default: None,
                    variadic: false,
                })
                .collect()],
        );
    }
    for signature in interface
        .functions
        .values()
        .chain(interface.function_overloads.values().flatten())
    {
        let candidate = signature
            .params
            .iter()
            .map(|param| DefaultParameter {
                name: param.name.clone(),
                default: param.default.clone().map(Box::new),
                variadic: false,
            })
            .collect::<Vec<_>>();
        let entry = signatures.entry(signature.name.clone()).or_default();
        if !entry.contains(&candidate) {
            entry.push(candidate);
        }
    }
    for (name, declarations) in &interface.constructors {
        signatures.insert(name.clone(), constructor_signatures(declarations));
    }
    signatures
}

fn materialize_expression(
    expr: &mut SyntaxExprOutput,
    signatures: &mut Signatures<'_>,
    initializer: Option<(&str, &[DefaultParameter])>,
) {
    for child in &mut expr.children {
        materialize_expression(child, signatures, initializer);
    }
    for guard in expr.let_guards.iter_mut().flatten() {
        materialize_expression(guard, signatures, initializer);
    }
    for field in &mut expr.fields {
        materialize_expression(&mut field.value, signatures, initializer);
    }
    for clause in expr.clauses.iter_mut().chain(&mut expr.catch_clauses) {
        if let Some(guard) = &mut clause.guard {
            materialize_expression(guard, signatures, initializer);
        }
        materialize_expression(&mut clause.body, signatures, initializer);
    }
    if let Some(after) = &mut expr.try_after {
        materialize_expression(&mut after.trigger, signatures, initializer);
        materialize_expression(&mut after.body, signatures, initializer);
    }

    if expr.kind != SyntaxExprKind::Call
        || super::super::checked_receiver_calls::has_checked_direct_call(expr)
    {
        return;
    }
    let Some((callee, args)) = expr.children.split_first() else {
        return;
    };
    if !matches!(callee.kind, SyntaxExprKind::Var | SyntaxExprKind::Atom) {
        return;
    }
    let Some(function) = callee.text.as_ref() else {
        return;
    };
    // Named owner fields and calls to another constructor must remain
    // distinguishable after Core drops argument labels. Materialize fields
    // in declaration order just as for a braced struct initializer.
    if let Some((owner, fields)) = initializer {
        if expr.remote.is_none()
            && function == owner
            && (args.is_empty() || expr.arg_names.iter().any(Option::is_some))
        {
            if let Some(values) = expand_arguments(args, &expr.arg_names, fields) {
                expr.kind = SyntaxExprKind::RecordConstruct;
                expr.text = Some(owner.to_owned());
                expr.children.clear();
                expr.arg_names.clear();
                expr.arity = values.len();
                expr.fields = fields
                    .iter()
                    .zip(values)
                    .map(|(field, value)| SyntaxExprFieldOutput {
                        key: field.name.clone(),
                        required: true,
                        value: Box::new(value),
                    })
                    .collect();
            }
            return;
        }
    }
    let Some(candidates) = signatures.candidates(expr.remote.as_deref(), function) else {
        return;
    };
    // A fully supplied positional call already owns the correct subtrees.
    // Rebuilding it at every enclosing call recursively copies all descendants.
    if matches!(candidates.as_slice(), [only] if only.len() == args.len())
        && expr.arg_names.iter().all(Option::is_none)
    {
        expr.arg_names.resize(args.len(), None);
        expr.arity = args.len();
        return;
    }
    let mut expanded = candidates
        .iter()
        .filter_map(|candidate| expand_arguments(args, &expr.arg_names, candidate));
    let Some(first) = expanded.next() else {
        return;
    };
    if expanded.any(|candidate| candidate != first) {
        return;
    }
    expr.arg_names = vec![None; first.len()];
    expr.arity = first.len();
    expr.children.truncate(1);
    expr.children.extend(first);
}

fn expand_arguments(
    args: &[SyntaxExprOutput],
    arg_names: &[Option<String>],
    params: &[DefaultParameter],
) -> Option<Vec<SyntaxExprOutput>> {
    let variadic = params.last().is_some_and(|param| param.variadic);
    let params = if variadic {
        &params[..params.len() - 1]
    } else {
        params
    };
    if !variadic && args.len() > params.len() {
        return None;
    }
    let mut slots = vec![None; params.len()];
    let mut positional = 0usize;
    let mut tail = Vec::new();
    for (index, argument) in args.iter().enumerate() {
        let target = match arg_names.get(index).and_then(Option::as_ref) {
            Some(name) => params.iter().position(|param| &param.name == name)?,
            None => {
                let target = positional;
                positional = positional.saturating_add(1);
                target
            }
        };
        if variadic && target >= slots.len() {
            tail.push(argument.clone());
            continue;
        }
        if target >= slots.len() || slots[target].is_some() {
            return None;
        }
        slots[target] = Some(argument.clone());
    }
    let mut arguments = slots
        .into_iter()
        .zip(params)
        .map(|(argument, param)| argument.or_else(|| param.default.as_deref().cloned()))
        .collect::<Option<Vec<_>>>()?;
    arguments.extend(tail);
    Some(arguments)
}

#[cfg(test)]
#[path = "default_arguments_test.rs"]
mod test;
