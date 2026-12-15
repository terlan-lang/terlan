use super::{value_binding, VALUE_BINDINGS};

#[test]
fn actor_context_catalog_is_exact_and_never_a_worker_value_binding() {
    for name in [
        "std.service.context.current",
        "std.service.context.cancelled",
    ] {
        assert_eq!(super::actor_context_binding(name).unwrap().arity(), 0);
        assert_eq!(super::context_operation_arity(name), Some(0));
        assert!(value_binding(name).is_none());
        assert!(!super::value_operation_requires_worker(name));
    }
    for other in [
        "std.service.context.current_extra",
        "std.service.context.cancelled_extra",
        "app.service.context.current",
        "std.service.context",
        "",
    ] {
        assert!(super::actor_context_binding(other).is_none());
    }
}

#[test]
fn host_clock_policy_does_not_admit_other_package_operations() {
    for binding in VALUE_BINDINGS {
        assert_eq!(
            super::value_operation_requires_host_clock(binding.operation),
            binding.operation == "std.time.clock.monotonic_time_ns"
                || binding.operation == "std.time.clock.unix_time_ns"
        );
        assert!(!super::value_operation_requires_host_clock(&format!(
            "{}suffix",
            binding.operation
        )));
    }
    assert!(!super::value_operation_requires_host_clock(
        "std.time.clock.unknown"
    ));
}

#[test]
fn worker_value_policy_is_exact_unique_and_names_registered_bindings() {
    let mut operations = std::collections::BTreeSet::new();
    for operation in super::WORKER_VALUE_OPERATIONS {
        assert!(operations.insert(operation));
        assert!(value_binding(operation).is_some());
        assert!(super::value_operation_requires_worker(operation));
        for lookalike in [
            format!("{operation}suffix"),
            format!(" {operation}"),
            operation.to_uppercase(),
        ] {
            assert!(!super::value_operation_requires_worker(&lookalike));
        }
    }
    assert!(super::value_operation_requires_worker(
        "std.time.clock.sleep_ms"
    ));
    assert!(super::value_operation_requires_worker(
        "std.crypto.entropy.bytes"
    ));
    assert!(!super::value_operation_requires_worker(
        "std.encoding.base64.encode_url_unpadded_bytes"
    ));
    assert!(!super::value_operation_requires_worker(""));
}

#[test]
fn context_catalog_is_exact_and_does_not_grant_execution() {
    use terlan_http_native::session_bindings::{bindings, SessionStorage};
    let services = terlan_runtime_abi::NativeServices::default();
    let mut operations = std::collections::BTreeSet::new();
    for binding in bindings::<dyn SessionStorage>() {
        assert!(operations.insert(binding.operation));
        assert_eq!(
            super::context_operation_arity(binding.operation),
            Some(binding.arity())
        );
        assert!(value_binding(binding.operation).is_none());
        assert!(super::resource_operation(binding.operation).is_none());
        assert!(!services.contains(binding.operation));
        assert!(services
            .validate_arity(binding.operation, binding.arity())
            .is_err());
        let args = vec![terlan_runtime_abi::NativeValue::from(""); binding.arity()];
        assert!(services
            .call(binding.operation, &args)
            .unwrap_err()
            .to_string()
            .contains("native_service.unavailable"));
        for name in [
            format!("{}suffix", binding.operation),
            format!("prefix{}", binding.operation),
            binding.operation.to_uppercase(),
            format!("{}\0", binding.operation),
        ] {
            assert_eq!(super::context_operation_arity(&name), None);
        }
    }
    for name in [
        "",
        "std.http.session.",
        "std.http.session.current",
        "std.http.session.candidate",
        "std.http.response.text",
        "app.http.session.get",
    ] {
        assert_eq!(super::context_operation_arity(name), None);
    }
}

#[test]
fn resource_contracts_are_exact_unique_and_not_value_bindings() {
    let mut operations = std::collections::BTreeSet::new();
    for contract in super::RESOURCE_OPERATIONS
        .iter()
        .flat_map(|group| group.iter())
    {
        assert!(operations.insert(contract.operation));
        assert!(std::ptr::eq(
            super::resource_operation(contract.operation).unwrap(),
            contract
        ));
        assert!(value_binding(contract.operation).is_none());
        for name in [
            format!("{}suffix", contract.operation),
            format!("prefix{}", contract.operation),
            contract.operation.to_uppercase(),
        ] {
            assert!(super::resource_operation(&name).is_none());
        }
    }
    for name in [
        "",
        "std.data.json.",
        "std.data.json.unknown",
        "std.net.uri.parse_parts",
        "app.data.json.parse",
    ] {
        assert!(super::resource_operation(name).is_none());
    }
}

#[test]
fn registration_is_unique_and_lookup_is_exact() {
    let mut operations = std::collections::BTreeSet::new();
    for binding in VALUE_BINDINGS {
        assert!(operations.insert(binding.operation));
        assert!(std::ptr::eq(
            value_binding(binding.operation).unwrap(),
            binding
        ));
        for name in [
            format!("{}suffix", binding.operation),
            format!("prefix{}", binding.operation),
            binding.operation.to_uppercase(),
        ] {
            assert!(value_binding(&name).is_none());
        }
    }
    assert!(value_binding("").is_none());
    assert!(value_binding("app.uri.parse_parts").is_none());
    assert!(value_binding("std.http.cookies.set_header").is_none());
    assert!(value_binding("std.http.session.candidate").is_none());
    assert_eq!(value_binding("std.crypto.entropy.bytes").unwrap().arity, 1);
    assert_eq!(
        value_binding("std.encoding.base64.encode_url_unpadded_bytes")
            .unwrap()
            .arity,
        1
    );
    assert!(value_binding("std.http.cookies.delete_header").is_none());
    assert!(value_binding("std.http.cookies.set_header_with_options").is_none());
    assert_eq!(value_binding("std.http.cookies.encode").unwrap().arity, 9);
    assert_eq!(value_binding("std.http.cookies.decode").unwrap().arity, 1);
}
