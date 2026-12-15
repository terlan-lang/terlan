//! Convert a checked, narrower record at a comparison site only.

use super::{CallableTemplates, CoreExpr, CoreType};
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
    for (field, destination) in fields.into_iter().zip(expected) {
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
                target_type: destination.ty,
            };
            changed = true;
        }
        result.push(CoreRecordExprField {
            key: field.name,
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
