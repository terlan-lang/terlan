//! Projects finite key, prefix, and suffix domains without widening them to strings.

use super::*;

pub(super) fn map(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method
        || method.explicit_this
        || !method.type_params.is_empty()
    {
        return None;
    }
    let argument = method.params.first()?;
    if argument.optional || argument.rest {
        return None;
    }
    let TsTypeRef::KeyPaths {
        shape,
        separator,
        suffix,
    } = &argument.ty
    else {
        return None;
    };
    let TsTypeRef::Named(shape) = shape.as_ref() else {
        return None;
    };
    if !interface.type_params.contains(shape) {
        return None;
    }
    let key = record_narrowing::fresh_name("TKey", |name| {
        !interface.type_params.iter().any(|p| p == name)
    });
    let mut signature = method.clone();
    signature.params[0].ty = TsTypeRef::Named(key.clone());
    signature.type_params.push(key.clone());
    signature.type_constraints.push(None);
    let mut plan = map_method(
        &interface.name,
        receiver,
        &signature,
        false,
        &mut Vec::new(),
    )?;
    let quoted = |value: &str| serde_json::to_string(value).expect("string literal");
    plan.string_key_bounds.push([
        format!(
            "std.js.Record.KeyPaths[{shape}, Atom[{}], Atom[{}]]",
            quoted(separator),
            quoted(suffix)
        ),
        key,
    ]);
    Some(plan)
}
