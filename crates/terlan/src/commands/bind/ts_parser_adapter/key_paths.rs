//! Recognizes key paths before the conditional types are normalized.

use super::super::specialize_type_arguments;
use super::{TsPrimitiveType, TsTypeAliasDeclaration, TsTypeRef};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, TsTypeAliasDeclaration>,
) -> Option<TsTypeRef> {
    let TsTypeRef::Union(arms) = expand(ty, declarations)? else {
        return None;
    };
    let [left, right] = arms.as_slice() else {
        return None;
    };
    let (shape, separator, suffix) =
        paths(left, right, declarations).or_else(|| paths(right, left, declarations))?;
    Some(TsTypeRef::KeyPaths {
        shape: Box::new(TsTypeRef::Named(shape)),
        separator,
        suffix,
    })
}

fn paths(
    base: &TsTypeRef,
    suffixed: &TsTypeRef,
    declarations: &BTreeMap<String, TsTypeAliasDeclaration>,
) -> Option<(String, String, String)> {
    let TsTypeRef::Union(arms) = expand(base, declarations)? else {
        return None;
    };
    let [left, right] = arms.as_slice() else {
        return None;
    };
    let (shape, separator) =
        base_paths(left, right, declarations).or_else(|| base_paths(right, left, declarations))?;
    let TsTypeRef::Conditional(outer) = expand(suffixed, declarations)? else {
        return None;
    };
    let TsTypeRef::Infer { name, bound: None } = &outer.constraint else {
        return None;
    };
    let TsTypeRef::Conditional(inner) = &outer.then_type else {
        return None;
    };
    if outer.check != *base
        || outer.else_type != TsTypeRef::Never
        || inner.check != TsTypeRef::Named(name.clone())
        || inner.distribute_over.as_ref() != Some(name)
        || inner.constraint != TsTypeRef::Primitive(TsPrimitiveType::String)
        || inner.else_type != TsTypeRef::Never
    {
        return None;
    }
    let TsTypeRef::TemplateLiteral { strings, holes } = &inner.then_type else {
        return None;
    };
    let ([leading, suffix], [hole]) = (strings.as_slice(), holes.as_slice()) else {
        return None;
    };
    (leading.is_empty() && !suffix.is_empty() && hole == &inner.check)
        .then(|| (shape, separator, suffix.clone()))
}

fn base_paths(
    keys: &TsTypeRef,
    prefixes: &TsTypeRef,
    declarations: &BTreeMap<String, TsTypeAliasDeclaration>,
) -> Option<(String, String)> {
    let keys_type = expand(keys, declarations)?;
    let shape = match &keys_type {
        TsTypeRef::StringKeys(object) => object.as_ref(),
        TsTypeRef::Generic { name, args } if name == "Extract" => {
            let [TsTypeRef::KeyOf(object), TsTypeRef::Primitive(TsPrimitiveType::String)] =
                args.as_slice()
            else {
                return None;
            };
            object.as_ref()
        }
        _ => return None,
    };
    let TsTypeRef::Named(shape) = shape else {
        return None;
    };
    let TsTypeRef::Generic {
        name: recursive,
        args,
    } = prefixes
    else {
        return None;
    };
    if args.as_slice() != [keys.clone()] {
        return None;
    }
    let alias = declarations.get(recursive)?;
    let ([parameter], TsTypeRef::Conditional(test)) = (alias.type_params.as_slice(), &alias.ty)
    else {
        return None;
    };
    let TsTypeRef::TemplateLiteral { strings, holes } = &test.constraint else {
        return None;
    };
    let ([leading, separator, trailing], [head, tail]) = (strings.as_slice(), holes.as_slice())
    else {
        return None;
    };
    let (TsTypeRef::InferString(head)
    | TsTypeRef::Infer {
        name: head,
        bound: None,
    }) = head
    else {
        return None;
    };
    if !leading.is_empty()
        || separator.is_empty()
        || !trailing.is_empty()
        || *tail != TsTypeRef::Primitive(TsPrimitiveType::String)
        || test.check != TsTypeRef::Named(parameter.clone())
        || test.distribute_over.as_ref() != Some(parameter)
        || test.else_type != TsTypeRef::Never
    {
        return None;
    }
    let head = TsTypeRef::Named(head.clone());
    let again = TsTypeRef::Generic {
        name: recursive.clone(),
        args: vec![head.clone()],
    };
    let matches_prefix = test.then_type == head
        || matches!(&test.then_type, TsTypeRef::Union(arms)
        if arms.len() == 2 && arms.contains(&head) && arms.contains(&again));
    matches_prefix.then(|| (shape.clone(), separator.clone()))
}

fn expand(
    ty: &TsTypeRef,
    declarations: &BTreeMap<String, TsTypeAliasDeclaration>,
) -> Option<TsTypeRef> {
    let mut ty = ty.clone();
    let mut visited = BTreeSet::new();
    while let TsTypeRef::Generic { name, args } = &ty {
        if name == "Extract" {
            break;
        }
        if !visited.insert(name.clone()) {
            return None;
        }
        let alias = declarations.get(name)?;
        if alias.type_params.len() != args.len() {
            return None;
        }
        let mut expanded = alias.ty.clone();
        specialize_type_arguments(&mut expanded, &alias.type_params, args);
        ty = expanded;
    }
    Some(ty)
}
