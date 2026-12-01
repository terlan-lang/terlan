//! Preserves checked call signatures of JavaScript unions.

use super::super::ambient_core;
use super::{
    host_intersection_operands, reference, union, ActiveAliases, Evaluator, TsCallKind,
    TsMethodDeclaration, TsPrimitiveType, TsTypeAliasDeclaration, TsTypeRef,
};
use crate::commands::bind::ts_parser_adapter::TsParameterDeclaration;

pub(super) fn project(
    alias: &TsTypeAliasDeclaration,
    evaluator: &Evaluator,
) -> Option<TsMethodDeclaration> {
    if alias.imported || alias.type_constraints.iter().any(Option::is_some) {
        return None;
    }
    let mut active = ActiveAliases::default();
    let expanded;
    let arms = match &alias.ty {
        TsTypeRef::Union(arms) => arms,
        ty if reference(ty).is_some_and(|(name, _)| evaluator.computed.contains(name)) => {
            expanded = evaluator.operand(ty, &mut active);
            let TsTypeRef::Union(arms) = &expanded else {
                return None;
            };
            arms
        }
        _ => return None,
    };
    if arms.len() < 2 {
        return None;
    }
    let mut declarations = Vec::new();
    let mut guarded = false;
    let mut structural_record = false;
    let mut visit = |arm: &TsTypeRef, resolved: &TsTypeRef| {
        if let Some(signature) = resolved_signature(arm, resolved, evaluator) {
            declarations.push(signature);
        } else if noncallable_host_value(resolved) {
            guarded = true;
        } else if evaluator.record_fields(resolved).is_some() {
            guarded = true;
            structural_record = true;
        } else {
            return None;
        }
        Some(())
    };
    for arm in arms {
        let resolved = evaluator.operand(arm, &mut active);
        if let TsTypeRef::Union(variants) = &resolved {
            let mut pending: Vec<_> = variants.iter().rev().collect();
            while let Some(variant) = pending.pop() {
                if let TsTypeRef::Union(inner) = variant {
                    pending.extend(inner.iter().rev());
                } else {
                    visit(variant, variant)?;
                }
            }
        } else {
            visit(arm, &resolved)?;
        }
    }
    if guarded && !alias.type_params.is_empty() {
        return None;
    }
    if let [(params, result)] = declarations.as_slice() {
        if guarded && !structural_record {
            return Some(guarded_method(params.clone(), result.clone()));
        }
    }
    let (signatures, results): (Vec<_>, Vec<_>) = declarations.into_iter().unzip();
    let result = union(results);
    let void = TsTypeRef::Primitive(TsPrimitiveType::Void);
    if matches!(&result, TsTypeRef::Union(arms) if arms.contains(&void)) {
        return None;
    }
    let result = if matches!(&result, TsTypeRef::Union(arms) if arms.iter().any(is_unknown)) {
        TsTypeRef::Named("std.js.Unknown".into())
    } else {
        result
    };
    let arity = signatures.iter().map(Vec::len).max()?;
    let mut names = std::collections::BTreeSet::new();
    let params: Vec<_> = (0..arity)
        .map(|index| {
            let slots: Vec<_> = signatures
                .iter()
                .filter_map(|signature| signature.get(index))
                .collect();
            let optional = slots.iter().all(|slot| slot.optional);
            let mut types = Vec::new();
            for slot in &slots {
                let accepted = if slot.optional && !optional && !is_unknown(&slot.ty) {
                    union(vec![slot.ty.clone(), TsTypeRef::Undefined])
                } else {
                    slot.ty.clone()
                };
                if !types.contains(&accepted) {
                    types.push(accepted);
                }
            }
            let default_name = format!("argument{}", index + 1);
            let mut name = slots
                .iter()
                .map(|slot| &slot.name)
                .find(|name| *name != &default_name)
                .cloned()
                .unwrap_or(default_name);
            while !names.insert(name.clone()) {
                name.push('_');
            }
            Some(TsParameterDeclaration {
                name,
                ty: common_input(types, evaluator, &mut active)?,
                optional,
                rest: false,
            })
        })
        .collect::<Option<_>>()?;
    if structural_record
        && (!is_unknown(&result) || params.iter().any(|param| !is_unknown(&param.ty)))
    {
        // A structural record can also carry an undeclared call signature.
        // A typeof guard only establishes a raw JavaScript call contract.
        return None;
    }
    Some(if guarded {
        guarded_method(params, result)
    } else {
        call_method(
            TsCallKind::UnionCall,
            params,
            result,
            "Calls any member of the union with arguments accepted by every signature.",
        )
    })
}

fn guarded_method(params: Vec<TsParameterDeclaration>, result: TsTypeRef) -> TsMethodDeclaration {
    call_method(
        TsCallKind::GuardedCall,
        params,
        result,
        "Invokes the value when it is the callable member of the union.",
    )
}

fn common_input(
    mut types: Vec<TsTypeRef>,
    evaluator: &Evaluator,
    active: &mut ActiveAliases,
) -> Option<TsTypeRef> {
    if types.iter().any(|ty| !is_unknown(ty)) {
        types.retain(|ty| !is_unknown(ty));
    }
    if let [only] = types.as_slice() {
        return Some(only.clone());
    }
    let resolved: Vec<_> = types
        .iter()
        .map(|ty| evaluator.operand(ty, active))
        .collect();
    if let Some(index) = resolved.iter().position(|candidate| {
        resolved.iter().all(|required| {
            candidate == required || evaluator.extends(candidate, required, active) == Some(true)
        })
    }) {
        return Some(types[index].clone());
    }
    host_intersection_operands(&types).then_some(TsTypeRef::Intersection(types))
}

fn call_method(
    call_kind: TsCallKind,
    params: Vec<TsParameterDeclaration>,
    return_type: TsTypeRef,
    doc: &str,
) -> TsMethodDeclaration {
    TsMethodDeclaration {
        call_kind,
        explicit_this: false,
        const_type_params: Vec::new(),
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        partial: false,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        type_defaults: Vec::new(),
        name: "call_signature".into(),
        doc: Some(doc.into()),
        optional: false,
        params,
        return_type,
    }
}

fn resolved_signature(
    arm: &TsTypeRef,
    resolved: &TsTypeRef,
    evaluator: &Evaluator,
) -> Option<(Vec<TsParameterDeclaration>, TsTypeRef)> {
    signature(arm).or_else(|| {
        let (name, args) = reference(arm)?;
        if args.is_empty() {
            if let Some(call) = ambient_core::primitive_constructor_call(name) {
                return Some(call);
            }
        }
        evaluator.aliases.get(name)?;
        signature(resolved)
    })
}

fn is_unknown(ty: &TsTypeRef) -> bool {
    *ty == TsTypeRef::Unknown || matches!(ty, TsTypeRef::Named(name) if name == "std.js.Unknown")
}

fn noncallable_host_value(value: &TsTypeRef) -> bool {
    use TsTypeRef::*;
    match value {
        Primitive(_)
        | BrandedPrimitive { .. }
        | StringLiteral(_)
        | NumberLiteral(_)
        | BooleanLiteral(_)
        | Null
        | Undefined
        | Never
        | Array(_)
        | ReadonlyArray(_)
        | Tuple(_)
        | ReadonlyTuple(_) => true,
        Generic { name, args } => {
            matches!(name.as_str(), "std.js.Array" | "std.js.ReadonlyArray") && args.len() == 1
        }
        Named(name) => crate::support::js_dom_heritage::extends(name, "std.js.Dom.Node"),
        Union(values) => values.iter().all(noncallable_host_value),
        _ => false,
    }
}

fn signature(ty: &TsTypeRef) -> Option<(Vec<TsParameterDeclaration>, TsTypeRef)> {
    let (params, result) = match ty {
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => {
            let params = params
                .iter()
                .enumerate()
                .map(|(index, ty)| TsParameterDeclaration {
                    name: format!("argument{}", index + 1),
                    optional: false,
                    rest: false,
                    ty: ty.clone(),
                })
                .collect();
            (params, return_type)
        }
        TsTypeRef::RestCallback {
            rest, return_type, ..
        } => {
            let TsTypeRef::Tuple(elements) = rest.as_ref() else {
                return None;
            };
            if elements.iter().any(|element| element.rest) {
                return None;
            }
            let params = elements
                .iter()
                .enumerate()
                .map(|(index, element)| TsParameterDeclaration {
                    name: element
                        .label
                        .clone()
                        .unwrap_or_else(|| format!("argument{}", index + 1)),
                    optional: element.optional,
                    rest: false,
                    ty: element.ty.clone(),
                })
                .collect();
            (params, return_type)
        }
        _ => return None,
    };
    Some((params, result.as_ref().clone()))
}
