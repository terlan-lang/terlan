use super::RESOURCE_OPERATIONS;
use std::collections::BTreeMap;

#[test]
fn contracts_cover_the_declared_json_surface_exactly() -> Result<(), Box<dyn std::error::Error>> {
    let summary: serde_json::Value = serde_json::from_str(include_str!(
        "../../../summaries/std.data.Json.native_boundary.json"
    ))?;
    let functions = summary["functions"]
        .as_array()
        .ok_or("missing functions array")?;
    let mut expected: BTreeMap<&str, usize> = BTreeMap::new();
    for function in functions {
        assert!(expected
            .insert(
                function["operation"]
                    .as_str()
                    .ok_or("missing operation name")?,
                function["arity"]
                    .as_u64()
                    .ok_or("missing operation arity")?
                    .try_into()?
            )
            .is_none());
    }
    let mut actual = BTreeMap::new();
    for contract in RESOURCE_OPERATIONS {
        assert!(actual.insert(contract.operation, contract.arity).is_none());
    }
    assert_eq!(actual, expected);
    Ok(())
}

#[test]
fn direct_results_are_not_accidentally_wrapped_in_result() -> Result<(), String> {
    let direct = [
        "encode",
        "null",
        "bool",
        "int",
        "string",
        "array",
        "object",
        "array_push",
        "array_extend",
        "array_set",
        "object_put",
        "object_remove",
        "to_string",
        "is_null",
    ];
    for contract in RESOURCE_OPERATIONS {
        let method = contract
            .operation
            .strip_prefix("std.data.json.")
            .ok_or_else(|| format!("unexpected operation {}", contract.operation))?;
        assert_eq!(
            contract.result_error,
            if direct.contains(&method) {
                None
            } else {
                Some("JsonError")
            },
            "{method}"
        );
    }
    Ok(())
}
