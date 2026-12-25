use super::*;

/// The ABI parser owns delimiter handling, type identity and nesting limits.
/// Add adapter diagnostics only after a failed conversion.
pub(super) fn native_type(type_name: &str) -> NativeIrResult<NativeType> {
    match super::super::self_host_managed_layouts::native_type(type_name) {
        Ok(Some(native)) => Ok(native),
        Ok(None) if type_name == "Dynamic" => Err(adapter_error(
            "type",
            format!("unresolved or dynamic type `{type_name}` cannot enter direct native lowering"),
        )),
        Ok(None) => Err(adapter_error(
            "type",
            format!("managed type `{type_name}` does not yet have an ABI-1 layout adapter"),
        )),
        Err(error) if super::super::top_level_arrow(type_name).is_some() => {
            Err(adapter_cause("function_type", error))
        }
        Err(error) => Err(error),
    }
}
