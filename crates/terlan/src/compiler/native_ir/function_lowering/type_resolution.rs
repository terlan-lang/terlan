//! Resolves checked function and nominal types at the native ABI boundary.

use super::*;
use crate::compiler::native_ir::expression::{infer_native_type, ResolvedCore};

pub(in crate::compiler::native_ir) fn native_return_type(
    function: &CoreFunction,
) -> Option<NativeType> {
    resolve_return(function, None)
}

pub(in crate::compiler::native_ir) fn native_return_type_with_constructors(
    function: &CoreFunction,
    constructors: &NativeConstructorLayouts,
) -> Option<NativeType> {
    resolve_return(function, Some(constructors))
}

/// Only a dynamic entry may obtain its result from the checked body. Failure
/// to admit a declared type is not evidence for a different return contract.
fn resolve_return(
    function: &CoreFunction,
    constructors: Option<&NativeConstructorLayouts>,
) -> Option<NativeType> {
    let resolve = |core: Option<&CoreType>, text: &str| match constructors {
        Some(layouts) => native_type_with_constructors(core, text, layouts),
        None => native_type(core, text),
    };
    let declared = function.core_return_type.as_ref();
    if !declared.is_some_and(CoreType::is_dynamic_type) {
        return resolve(declared, &function.return_type);
    }

    if let Some(inferred) = dynamic_return::inferred_dynamic_return_type(function) {
        if let Some(native) = match constructors {
            Some(layouts) => NativeType::from_core_with_constructors(&inferred, layouts),
            None => NativeType::from_core(&inferred),
        } {
            return Some(native);
        }
    }
    let body = function.clauses.first()?.body.core_expr.as_ref()?;
    let variables = function
        .params
        .iter()
        .map(|param| resolve(param.core_ty.as_ref(), &param.ty).map(|ty| (param.name.clone(), ty)))
        .collect::<Option<HashMap<_, _>>>()?;
    match constructors {
        Some(layouts) => {
            infer_native_type_with_constructors(body, &variables, &HashMap::new(), layouts)
        }
        None => infer_native_type(body, &variables, &HashMap::new()),
    }
}

pub(in crate::compiler::native_ir) fn native_type_with_constructors(
    core: Option<&crate::terlan_typeck::CoreType>,
    text: &str,
    constructors: &NativeConstructorLayouts,
) -> Option<NativeType> {
    match core {
        Some(ty) => resolve_core(ty, Some(text), constructors),
        None => native_type(None, text),
    }
}

impl NativeType {
    /// Recover dynamic fields from a contract only when the checked type
    /// actually needs refinement. Closed types pass directly to layout lookup.
    pub(in crate::compiler::native_ir) fn from_core_with_constructors(
        ty: &CoreType,
        constructors: &NativeConstructorLayouts,
    ) -> Option<Self> {
        resolve_core(ty, None, constructors)
    }
}

fn resolve_core(
    ty: &CoreType,
    declared: Option<&str>,
    constructors: &NativeConstructorLayouts,
) -> Option<NativeType> {
    resolve_checked(ResolvedCore::check(ty)?, declared, constructors)
}

fn resolve_checked(
    resolved: ResolvedCore<'_>,
    declared: Option<&str>,
    constructors: &NativeConstructorLayouts,
) -> Option<NativeType> {
    let ty = resolved.original();
    let refined_core = resolved
        .needs_refinement()
        .then(|| match declared {
            Some(text) => concrete_textual_core_type(text, constructors),
            None => concrete_textual_core_type(&ty.contract_text(), constructors),
        })
        .flatten();
    let core = refined_core.as_ref().unwrap_or(ty);
    let canonical_variant = structured_case::canonical_boundary_variant(core, constructors);
    let resolved = resolved.replacing(canonical_variant.as_ref().or(refined_core.as_ref()))?;
    let core = resolved.original();
    if matches!(core, CoreType::Arrow { .. }) {
        return resolved.closure(|child| resolve_checked(child, None, constructors));
    }
    if let CoreType::Named(name) = core {
        let mut matching = constructors.exact_name(name).map(|layout| layout.result);
        if let Some(result) = matching.next() {
            if matching.all(|candidate| candidate == result) {
                return Some(result);
            }
        }
    }
    resolved.native_type(Some(constructors))
}

/// Recovers concrete imported record types erased to `Dynamic` inside a
/// collection/function annotation. Runtime collection identities include the
/// structural element contract, so retaining `List(Dynamic)` for a source
/// `List[Payload]` would make an AOT continuation reject the actual list.
fn concrete_textual_core_type(
    text: &str,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    let mut recovered = crate::terlan_typeck::core_type_from_text(text)?;
    resolve_constructor_types(&mut recovered, constructors);
    (!recovered.contains_dynamic()).then_some(recovered)
}

fn resolve_constructor_types(ty: &mut CoreType, constructors: &NativeConstructorLayouts) {
    match ty {
        CoreType::Named(name) => {
            let replacement = unique_constructor_core_type(name, constructors);
            if let Some(replacement) = replacement {
                *ty = replacement;
            }
        }
        CoreType::Apply { args, .. } => args
            .iter_mut()
            .for_each(|ty| resolve_constructor_types(ty, constructors)),
        CoreType::Tuple(items) => {
            items.iter_mut().for_each(|item| match item {
                crate::terlan_typeck::CoreTupleTypeElem::Type(ty)
                | crate::terlan_typeck::CoreTupleTypeElem::Field { ty, .. } => {
                    resolve_constructor_types(ty, constructors)
                }
            });
        }
        CoreType::List(item) => resolve_constructor_types(item, constructors),
        CoreType::Struct { fields, .. } => std::sync::Arc::make_mut(fields)
            .iter_mut()
            .for_each(|field| resolve_constructor_types(&mut field.ty, constructors)),
        CoreType::Map(fields) => fields
            .iter_mut()
            .for_each(|field| resolve_constructor_types(&mut field.value, constructors)),
        CoreType::Arrow {
            params,
            return_type,
        } => {
            params
                .iter_mut()
                .for_each(|param| resolve_constructor_types(param, constructors));
            resolve_constructor_types(return_type, constructors);
        }
        CoreType::Union(types) => types
            .iter_mut()
            .for_each(|ty| resolve_constructor_types(ty, constructors)),
        CoreType::ValuedUnion { .. }
        | CoreType::Int
        | CoreType::IntLiteral(_)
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
        | CoreType::AtomLiteral(_) => {}
    }
}

fn unique_constructor_core_type(
    name: &str,
    constructors: &NativeConstructorLayouts,
) -> Option<CoreType> {
    let mut matches = constructors
        .name_candidates(name, None)
        .filter_map(|layout| layout.result_core_type.as_ref());
    let first = matches.next()?.clone();
    matches
        .all(|candidate| candidate == &first)
        .then_some(first)
}
