//! Preserve the JSON lookup contract through generic specialization.
use crate::terlan_typeck::{CoreExpr, CoreFunction, CoreIntrinsicId, CoreType};

fn is_reader(operation: &str) -> bool {
    matches!(operation, "std.data.json.get" | "std.data.json.at")
}

/// An omitted result argument retains the opaque receiver, including its
/// storage layout. No other package operation defaults its result this way.
pub(super) fn default_result(template: &CoreFunction) -> Option<(String, CoreType)> {
    let [parameter] = template.generic_params.as_slice() else {
        return None;
    };
    // Lowered native declarations carry the operation on the intrinsic.
    let [clause] = template.clauses.as_slice() else {
        return None;
    };
    let CoreExpr::Intrinsic(call) = clause.body.core_expr.as_ref()? else {
        return None;
    };
    let CoreIntrinsicId::NativeOperation { operation, .. } = &call.id else {
        return None;
    };
    if !is_reader(operation) {
        return None;
    }
    Some((parameter.clone(), template.params.first()?.core_ty.clone()?))
}

/// Select the scalar reader only after specialization has closed the result.
/// Each target has its own checked native signature and resource contract.
pub(super) fn operation<'a>(operation: &'a str, result: &CoreType) -> Option<&'a str> {
    if !is_reader(operation) {
        return Some(operation);
    }
    let output = super::generic_specialization::constructor_payload_type(result, "Ok")?;
    match (operation, output) {
        (_, CoreType::Named(name) | CoreType::Struct { name, .. })
            if matches!(
                name.as_str(),
                "Json" | "std.data.Json" | "std.data.Json.Json"
            ) =>
        {
            Some(operation)
        }
        ("std.data.json.get", CoreType::String) => Some("std.data.json.get_string"),
        ("std.data.json.get", CoreType::Int) => Some("std.data.json.get_int"),
        ("std.data.json.get", CoreType::Float) => Some("std.data.json.get_float"),
        ("std.data.json.get", CoreType::Bool) => Some("std.data.json.get_bool"),
        ("std.data.json.at", CoreType::String) => Some("std.data.json.at_string"),
        ("std.data.json.at", CoreType::Int) => Some("std.data.json.at_int"),
        ("std.data.json.at", CoreType::Float) => Some("std.data.json.at_float"),
        ("std.data.json.at", CoreType::Bool) => Some("std.data.json.at_bool"),
        _ => None,
    }
}
