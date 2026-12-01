//! Keeps direct Partial inputs tied to a type parameter on the receiver.

use super::*;

pub(super) fn map(
    interface: &TsInterfaceDeclaration,
    receiver: &TsTypeRef,
    method: &TsMethodDeclaration,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    if method.call_kind != TsCallKind::Method || method.explicit_this || method.optional {
        return None;
    }
    let mut projected = method.clone();
    let mut constraints = Vec::new();
    for parameter in &mut projected.params {
        let TsTypeRef::Partial(shape) = &parameter.ty else {
            continue;
        };
        if parameter.optional
            || parameter.rest
            || !matches!(shape.as_ref(), TsTypeRef::Named(name)
                if interface.type_params.contains(name) && !method.type_params.contains(name))
        {
            return None;
        }
        let name = record_narrowing::fresh_name("TPatch", |name| {
            !interface
                .type_params
                .iter()
                .any(|parameter| parameter == name)
                && !projected
                    .type_params
                    .iter()
                    .any(|parameter| parameter == name)
        });
        let shape = map_ts_type_to_terlan(shape).terlan_type?;
        parameter.ty = TsTypeRef::Named(name.clone());
        projected.type_params.push(name);
        projected.type_constraints.push(None);
        projected.type_defaults.push(None);
        constraints.push(format!("std.js.Record.Partial[{shape}]"));
    }
    if constraints.is_empty() {
        return None;
    }
    let mut plan = map_method_with_bounds(
        &interface.name,
        receiver,
        &projected,
        true,
        Some(declarations),
        &mut Vec::new(),
    )?;
    for (target, constraint) in plan.type_constraints[method.type_params.len()..]
        .iter_mut()
        .zip(constraints)
    {
        *target = Some(constraint);
    }
    Some(plan)
}
