//! Managed aggregate field-access lowering.

use std::collections::HashMap;

use crate::terlan_typeck::CoreExpr;

use super::{
    infer_native_type_for_lowering, lower_expr_with_constructors, managed_field_projection,
    NativeConstructorLayouts, NativeExpr, NativeType,
};

/// Checked receiver identity of one managed field projection.
pub(super) struct ManagedFieldAccess<'a> {
    pub(super) base: &'a CoreExpr,
    pub(super) record_name: Option<&'a str>,
    pub(super) field: &'a str,
}

/// Lowers one checked named field read through the bounded managed-operation ABI.
pub(super) fn lower_managed_field_access(
    access: ManagedFieldAccess<'_>,
    params: &HashMap<String, usize>,
    param_types: &HashMap<String, NativeType>,
    functions: &HashMap<(String, usize), usize>,
    function_types: &HashMap<(String, usize), NativeType>,
    constructors: &NativeConstructorLayouts,
) -> Result<NativeExpr, String> {
    let ManagedFieldAccess {
        base,
        record_name,
        field,
    } = access;
    // Inference used to walk every prefix again while lowering its parent.
    // Keep the outer access separate so the single-field path allocates no
    // temporary buffers. Calls, updates and casts remain evaluation boundaries.
    let mut root = base;
    let mut path = Vec::new();
    loop {
        match root {
            CoreExpr::FieldAccess { base, field } => {
                path.push((None, field.as_str()));
                root = base;
            }
            CoreExpr::RecordAccess { base, name, field } => {
                path.push((Some(name.as_str()), field.as_str()));
                root = base;
            }
            _ => break,
        }
    }
    let mut ty = infer_native_type_for_lowering(root, param_types, function_types, constructors)?
        .ok_or_else(|| {
        format!(
            "error[native_ir.field_base]: cannot infer receiver `{}` for field `{field}`",
            base.contract_text()
        )
    })?;
    // Resolve from the root outward before emitting anything. An invalid
    // inner receiver must still report its own diagnostic first.
    let mut operations = Vec::with_capacity(path.len());
    for (owner, key) in path.into_iter().rev() {
        let (operation, result) = managed_field_projection(ty, owner, key, constructors)?;
        operations.push(operation);
        ty = result;
    }
    let (encoded, _) = managed_field_projection(ty, record_name, field, constructors)?;
    let mut value = lower_expr_with_constructors(
        root,
        params,
        param_types,
        functions,
        function_types,
        constructors,
    )?;
    for operation in operations.into_iter().chain(std::iter::once(encoded)) {
        value = NativeExpr::ManagedOperation {
            encoded: operation,
            args: vec![value],
        };
    }
    Ok(value)
}
