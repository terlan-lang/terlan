//! Widen a stored record at a checked comparison or return boundary.

use super::{contains_implicit_generic_type, CallableTemplates, CoreExpr, CoreType};
use crate::terlan_typeck::CoreRecordExprField;

/// Read only from a local. Rebuilding the value must never run a user
/// constructor again or evaluate a producer more than once. Each changed
/// field needs its own checked tuple-to-variant conversion.
pub(super) fn widen(
    local: &CoreExpr,
    own: &CoreType,
    peer: &CoreType,
    templates: &CallableTemplates,
    module: &str,
) -> Option<CoreExpr> {
    let (
        CoreExpr::Var(_),
        CoreType::Apply { constructor, .. },
        CoreType::Apply {
            constructor: expected,
            ..
        },
    ) = (local, own, peer)
    else {
        return None;
    };
    if constructor != expected
        || own == peer
        || contains_implicit_generic_type(own)
        || contains_implicit_generic_type(peer)
    {
        return None;
    }
    let CoreType::Struct { name, fields } = templates.pattern_type(own, module) else {
        return None;
    };
    let CoreType::Struct {
        name: target,
        fields: expected,
    } = templates.pattern_type(peer, module)
    else {
        return None;
    };
    if name != target || fields.len() != expected.len() {
        return None;
    }
    let mut changed = false;
    let mut result = Vec::with_capacity(fields.len());
    for (field, destination) in fields.iter().zip(expected.iter()) {
        if field.name != destination.name {
            return None;
        }
        let mut value = CoreExpr::FieldAccess {
            base: Box::new(local.clone()),
            field: field.name.clone(),
        };
        if field.ty != destination.ty {
            let (CoreType::Tuple(_), CoreType::Union(arms)) = (&field.ty, &destination.ty) else {
                return None;
            };
            if !arms.contains(&field.ty) {
                return None;
            }
            value = CoreExpr::Cast {
                expr: Box::new(value),
                target_type: destination.ty.clone(),
            };
            changed = true;
        }
        result.push(CoreRecordExprField {
            key: field.name.clone(),
            required: true,
            value,
        });
    }
    changed.then(|| CoreExpr::Cast {
        expr: Box::new(CoreExpr::RecordConstruct {
            name,
            fields: result,
        }),
        target_type: peer.clone(),
    })
}
