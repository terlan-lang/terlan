use super::*;

#[test]
pub(super) fn generated_cxx_bridge_compiles_links_owns_and_executes_from_terlan() {
    let _guard = crate::commands::bind::native_helper_env_lock()
        .lock()
        .expect("native helper env lock");
    let out_dir = temp_dir("end_to_end");
    let target_dir = temp_dir("end_to_end_target");
    generate_cpp_bindings(&fixture_manifest(), &out_dir).expect("generate cxx package");
    let helper = compile_and_exercise_generated_cpp_adapter(&out_dir, &target_dir);

    let helper_env = "TERLAN_CPP_FIXTURE_NATIVE_BOUNDARY_HELPER_PATH";
    let previous_helper = std::env::var_os(helper_env);
    std::env::set_var(helper_env, &helper);
    let exit_code = crate::commands::test::run(
        crate::CliCommand {
            verb: Some("test".to_string()),
            args: vec![out_dir.join("tests").to_string_lossy().into_owned()],
        },
        crate::CliState::default(),
    );
    if let Some(previous_helper) = previous_helper {
        std::env::set_var(helper_env, previous_helper);
    } else {
        std::env::remove_var(helper_env);
    }
    assert_eq!(exit_code, ExitCode::SUCCESS);

    fs::remove_dir_all(out_dir).expect("remove generated outputs");
    fs::remove_dir_all(target_dir).expect("remove generated target");
}

#[test]
pub(super) fn generated_public_contract_is_stable_and_covers_every_required_rejection_family() {
    let first = temp_dir("stable_first");
    let second = temp_dir("stable_second");
    generate_cpp_bindings(&fixture_manifest(), &first).expect("first generation");
    generate_cpp_bindings(&fixture_manifest(), &second).expect("second generation");

    for relative in [
        "terlan.toml",
        "bindings/native-binding-manifest.json",
        "bindings/skipped-symbols.json",
        "docs/cpp_fixture.NativeBoundary.md",
        "docs/cpp_fixture.NativeGauge.md",
        "src/cpp_fixture/NativeBoundary.terl",
        "src/cpp_fixture/NativeGauge.terl",
        "tests/cpp_fixture/NativeBoundaryTest.terl",
        "tests/cpp_fixture/NativeGaugeTest.terl",
    ] {
        assert_eq!(
            fs::read(first.join(relative)).expect("first generated contract"),
            fs::read(second.join(relative)).expect("second generated contract"),
            "generated `{relative}` changed across identical runs"
        );
    }
    let first_text =
        fs::read_to_string(first.join("bindings/skipped-symbols.json")).expect("first skips");
    let second_text =
        fs::read_to_string(second.join("bindings/skipped-symbols.json")).expect("second skips");
    assert_eq!(first_text, second_text);
    let skipped: Value = serde_json::from_str(&first_text).expect("parse skips");
    let reasons = skipped["skipped"]
        .as_array()
        .expect("skip array")
        .iter()
        .map(|entry| entry["reason"].as_str().expect("reason"))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        reasons,
        BTreeSet::from([
            "cpp.callback.unsupported",
            "cpp.exception.crossing",
            "cpp.inheritance.unsupported",
            "cpp.lifetime.borrowed",
            "cpp.annotation.unsupported",
            "cpp.overload.ambiguous",
            "cpp.ownership.unknown",
            "cpp.pointer.unsupported",
            "cpp.template.unspecialized",
            "cpp.type.unmapped",
            "cpp.variadic.unsupported",
        ])
    );
    let messages = skipped["skipped"]
        .as_array()
        .expect("skip array")
        .iter()
        .map(|entry| entry["message"].as_str().expect("fixed skip message"))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        messages,
        BTreeSet::from([
            "Ambiguous overloads do not have a unique generated name.",
            "Borrowed reference lifetime is not represented by the generated boundary.",
            "Callback lifetime is not represented by the generated boundary.",
            "Preprocessor macros do not have a typed callable ABI.",
            "Raw pointer ownership is not represented by the generated boundary.",
            "Result ownership was not classified by package policy.",
            "The canonical C++ type has no reviewed Terlan mapping.",
            "Uncontained C++ exceptions cannot cross the generated boundary.",
            "Unspecialized templates do not have a concrete generated ABI.",
            "Unsupported inheritance layout cannot cross the generated boundary.",
            "Variadic arguments do not have a stable generated signature.",
        ])
    );
    for entry in skipped["skipped"].as_array().expect("skip array") {
        assert_eq!(
            entry
                .as_object()
                .expect("skip entry")
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["id", "message", "reason", "source", "symbol",]),
            "skip entry contains a free-form field: {entry}"
        );
        assert!(
            entry["source"]
                .as_str()
                .is_some_and(|source| source.starts_with("native_boundary.hpp:")),
            "missing stable source provenance in {entry}"
        );
    }

    fs::remove_dir_all(first).expect("remove first output");
    fs::remove_dir_all(second).expect("remove second output");
}

#[test]
pub(super) fn skipped_symbol_output_ignores_package_authored_free_form_detail() {
    let marker = "PACKAGE_AUTHORED_FREE_FORM_TEXT_MUST_NOT_ESCAPE";
    let manifest = write_fixture_variant("free_form_skip_detail", |manifest| {
        policy_mut(manifest, "unsupported.raw_pointer")["rejection"]["detail"] =
            Value::String(marker.into());
    });
    let out_dir = temp_dir("free_form_skip_detail_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate reviewed skip snapshot");
    let skipped = fs::read_to_string(out_dir.join("bindings/skipped-symbols.json"))
        .expect("read skipped-symbol snapshot");
    assert!(!skipped.contains(marker));
    assert!(!skipped.contains("\"detail\""));
    assert!(skipped.contains(
        "\"message\": \"Raw pointer ownership is not represented by the generated boundary.\""
    ));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn bindable_unsafe_cpp_shapes_fail_with_stable_diagnostic_families() {
    let cases: &[crate::commands::bind::MetadataRejection] = &[
        ("pointer", "cpp.pointer.unsupported", |metadata| {
            symbol_mut(metadata, "function.make_native_boundary")["parameters"][0]["ty"]
                ["pointer_depth"] = Value::Number(1.into());
        }),
        ("lifetime", "cpp.lifetime.borrowed", |metadata| {
            symbol_mut(metadata, "function.make_native_boundary")["parameters"][0]["ty"]
                ["reference"] = Value::String("lvalue".into());
        }),
        ("template", "cpp.template.unspecialized", |metadata| {
            symbol_mut(metadata, "function.make_native_boundary")["template_parameters"] =
                serde_json::json!(["T"]);
        }),
        ("exception", "cpp.exception.crossing", |metadata| {
            symbol_mut(metadata, "function.make_native_boundary")["noexcept"] = Value::Bool(false);
        }),
        ("macro", "cpp.annotation.unsupported", |metadata| {
            select_for_binding(metadata, "unsupported.macro");
        }),
        ("callback", "cpp.callback.unsupported", |metadata| {
            select_for_binding(metadata, "unsupported.callback");
        }),
        ("variadic", "cpp.variadic.unsupported", |metadata| {
            select_for_binding(metadata, "unsupported.variadic");
        }),
        ("inheritance", "cpp.inheritance.unsupported", |metadata| {
            select_for_binding(metadata, "unsupported.inheritance");
            let policy = policy_mut(metadata, "unsupported.inheritance");
            policy["ownership"] = Value::String("unique".into());
            policy["thread_safety"] = Value::String("thread_confined".into());
        }),
        ("unmapped", "cpp.type.unmapped", |metadata| {
            select_for_binding(metadata, "unsupported.type");
        }),
    ];

    for (name, family, mutate) in cases {
        let manifest = write_fixture_variant(name, *mutate);
        let out_dir = temp_dir(&format!("{name}_out"));
        let error = generate_cpp_bindings(&manifest, &out_dir).expect_err("shape must fail");
        assert!(
            error.contains(&format!("error[{family}]")),
            "unexpected {name} diagnostic: {error}"
        );
        assert!(error.contains("native_boundary.hpp:"));
        fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    }
}

#[test]
pub(super) fn generated_owned_value_adapter_selects_exact_overload_and_supplies_defaults() {
    let manifest = write_fixture_variant("selected_owned_overload", |manifest| {
        symbol_mut(manifest, "function.make_native_boundary")["overload_candidates"] =
            Value::Number(2.into());
    });
    let out_dir = temp_dir("selected_owned_overload_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate selected overload adapter");
    let adapter =
        fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
            .expect("read selected overload adapter");
    assert!(adapter
        .contains("using TerlanSelectedOverload = NativeBoundary (*)(IntArrayRef, std::int64_t);"));
    assert!(adapter
        .contains("static_cast<TerlanSelectedOverload>(&terlan_fixture::make_native_boundary)"));
    assert!(
        adapter.contains("terlan_selected_overload(IntArrayRef(value.data(), value.size()), 0)")
    );
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_lowers_numeric_cpp_scalars() {
    let manifest = write_fixture_variant("numeric_cpp_scalar", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const Scalar &",
            "canonical": "const c10::Scalar &",
            "is_const": true,
            "pointer_depth": 0,
            "reference": "lvalue",
            "function_pointer": false,
            "template_dependent": false
        });
        symbol["overload_candidates"] = Value::Number(2.into());
    });
    let out_dir = temp_dir("numeric_cpp_scalar_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate numeric scalar adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read numeric scalar adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read numeric scalar adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read numeric scalar bridge");
    assert!(header.contains("const terlan_fixture::NativeBoundary& value, std::int64_t delta"));
    assert!(source.contains(
        "using TerlanSelectedOverload = NativeBoundary (terlan_fixture::NativeBoundary::*)(const Scalar &) const;"
    ));
    assert!(source.contains("(value.*terlan_selected_overload)(c10::Scalar(delta))"));
    assert!(bridge.contains("value: &NativeBoundary, delta: i64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_lowers_present_optional_cpp_scalars() {
    let manifest = write_fixture_variant("optional_numeric_cpp_scalar", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const std::optional<at::Scalar> &",
            "canonical": "const std::optional<c10::Scalar> &",
            "is_const": true,
            "pointer_depth": 0,
            "reference": "lvalue",
            "function_pointer": false,
            "template_dependent": false
        });
        symbol["overload_candidates"] = Value::Number(2.into());
    });
    let out_dir = temp_dir("optional_numeric_cpp_scalar_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate optional numeric scalar adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read optional numeric scalar adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional numeric scalar adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read optional numeric scalar bridge");
    assert!(header.contains("const terlan_fixture::NativeBoundary& value, std::int64_t delta"));
    assert!(source.contains(
        "(value.*terlan_selected_overload)(std::optional<c10::Scalar>(c10::Scalar(delta)))"
    ));
    assert!(bridge.contains("value: &NativeBoundary, delta: i64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_lowers_selected_optional_cpp_scalars() {
    let manifest = write_fixture_variant("selected_optional_numeric_cpp_scalar", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const std::optional<at::Scalar> &",
            "canonical": "const std::optional<c10::Scalar> &",
            "is_const": true,
            "pointer_depth": 0,
            "reference": "lvalue",
            "function_pointer": false,
            "template_dependent": false
        });
        symbol["overload_candidates"] = Value::Number(2.into());
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "delta_is_int", "ty": "Bool"},
            {"name": "delta_int", "ty": "Int"},
            {"name": "delta_float", "ty": "Float"}
        ]);
    });
    let out_dir = temp_dir("selected_optional_numeric_cpp_scalar_out");
    generate_cpp_bindings(&manifest, &out_dir)
        .expect("generate selected optional numeric scalar adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read selected optional numeric scalar adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read selected optional numeric scalar adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read selected optional numeric scalar bridge");
    assert!(header.contains(
        "const terlan_fixture::NativeBoundary& value, bool delta_is_int, std::int64_t delta_int, double delta_float"
    ));
    assert!(source.contains(
        "std::optional<c10::Scalar>(delta_is_int ? c10::Scalar(delta_int) : c10::Scalar(delta_float))"
    ));
    assert!(bridge
        .contains("value: &NativeBoundary, delta_is_int: bool, delta_int: i64, delta_float: f64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_adapter_retains_ignored_public_argument_without_forwarding_it() {
    let manifest = write_fixture_variant("ignored_public_argument", |manifest| {
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "unused_compatibility", "ty": "Int", "cpp_ignore": true},
            {"name": "delta", "ty": "Int", "cpp_parameter": "delta"}
        ]);
    });
    let out_dir = temp_dir("ignored_public_argument_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate ignored public argument");

    let module = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeBoundary.terl"))
        .expect("read generated module");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read generated adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read generated adapter source");
    let bridge =
        fs::read_to_string(out_dir.join("native/rust/src/lib.rs")).expect("read generated bridge");
    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("read generated native helper");

    assert!(module.contains(
        "pub shifted(boundary: NativeBoundary, unused_compatibility: Int, delta: Int): NativeBoundary"
    ));
    assert!(header.contains("const terlan_fixture::NativeBoundary& value, std::int64_t delta"));
    assert!(source.contains("value.shifted(delta)"));
    assert!(bridge.contains("value: &NativeBoundary, delta: i64"));
    assert!(helper.contains("Arg::Int(_arg_1), Arg::Int(arg_2)"));
    assert!(helper.contains(
        "ffi::terlan_owned_value_cpp_fixture_nativeboundary_shifted(value.as_ref().expect(\"validated non-null handle\"), *arg_2)"
    ));
    assert!(!header.contains("unused_compatibility"));
    assert!(!bridge.contains("unused_compatibility"));

    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn ignored_public_arguments_reject_ambiguous_or_resource_shapes() {
    for (name, ignored) in [
        (
            "ignored_with_cpp_parameter",
            serde_json::json!({
                "name": "unused_compatibility",
                "ty": "Int",
                "cpp_ignore": true,
                "cpp_parameter": "delta"
            }),
        ),
        (
            "ignored_resource",
            serde_json::json!({
                "name": "unused_compatibility",
                "ty": "NativeBoundary",
                "cpp_ignore": true
            }),
        ),
    ] {
        let manifest = write_fixture_variant(name, |manifest| {
            function_mut(manifest, "shifted")["args"] = serde_json::json!([
                {"name": "boundary", "ty": "NativeBoundary"},
                ignored,
                {"name": "delta", "ty": "Int", "cpp_parameter": "delta"}
            ]);
        });
        let error = generate_cpp_bindings(&manifest, &temp_dir(&format!("{name}_out")))
            .expect_err("invalid ignored public argument must fail");
        assert!(
            error.contains("error[cpp.type.ignored_parameter_shape]"),
            "unexpected error: {error}"
        );
        fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    }
}

#[test]
pub(super) fn generated_owned_value_adapter_copies_resource_list_inputs() {
    let manifest = write_fixture_variant("resource_list_input", |manifest| {
        symbol_mut(manifest, "method.native_boundary.shifted")["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const c10::IListRef<NativeBoundary> &",
            "canonical": "const c10::IListRef<terlan_fixture::NativeBoundary> &",
            "is_const": true,
            "pointer_depth": 0,
            "reference": "lvalue",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "others", "ty": "List[NativeBoundary]"}
        ]);
    });
    let out_dir = temp_dir("resource_list_input_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate resource-list input adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read resource-list adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read resource-list adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read resource-list bridge");
    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("read resource-list helper");
    let collector = "TerlanCppFixtureNativeBoundaryNativeBoundaryResourceListInput";
    assert!(header.contains(&format!("class {collector} final")));
    assert!(header.contains("std::vector<terlan_fixture::NativeBoundary> values_"));
    assert!(source.contains("values_.push_back(value)"));
    assert!(source.contains("value.shifted(delta.values())"));
    assert!(bridge.contains(&format!("type {collector};")));
    assert!(bridge.contains(&format!(
        "delta: &{collector}) -> UniquePtr<NativeBoundary>"
    )));
    assert!(helper.contains("value.strip_prefix(\"lh:\")"));
    assert!(helper.contains("arg_1 @ (Arg::Handles(_) | Arg::EmptyList)"));
    assert!(helper.contains("for handle in arg_handles(arg_1)"));
    assert!(helper.contains("let arg_1_list_ref = arg_1_list.as_ref()"));
    assert!(helper.contains("arg_1_list_ref"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_pointer_adapter_copies_resource_list_inputs() {
    let manifest = write_fixture_variant("owned_pointer_resource_list_input", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const c10::IListRef<NativeBoundary> &",
            "canonical": "const c10::IListRef<terlan_fixture::NativeBoundary> &",
            "is_const": true,
            "pointer_depth": 0,
            "reference": "lvalue",
            "function_pointer": false,
            "template_dependent": false
        });
        symbol["returns"] = serde_json::json!({
            "spelling": "std::unique_ptr<NativeBoundary>",
            "canonical": "std::unique_ptr<terlan_fixture::NativeBoundary>",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "others", "ty": "List[NativeBoundary]"}
        ]);
    });
    let out_dir = temp_dir("owned_pointer_resource_list_input_out");
    generate_cpp_bindings(&manifest, &out_dir)
        .expect("generate owned-pointer resource-list input adapter");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read owned-pointer resource-list adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read owned-pointer resource-list bridge");
    assert!(source.contains(
        "std::unique_ptr<terlan_fixture::NativeBoundary> terlan_owned_value_cpp_fixture_nativeboundary_shifted(const terlan_fixture::NativeBoundary& value, const TerlanCppFixtureNativeBoundaryNativeBoundaryResourceListInput& delta) noexcept"
    ));
    assert!(source.contains("return value.shifted(delta.values());"));
    assert!(!source.contains("make_unique<terlan_fixture::NativeBoundary>(value.shifted"));
    assert!(bridge.contains(
        "fn terlan_owned_value_cpp_fixture_nativeboundary_shifted(value: &NativeBoundary, delta: &TerlanCppFixtureNativeBoundaryNativeBoundaryResourceListInput) -> UniquePtr<NativeBoundary>;"
    ));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_wraps_reviewed_enums_in_cpp_optional() {
    let manifest = write_fixture_variant("optional_cpp_enum", |manifest| {
        let symbol = symbol_mut(manifest, "function.make_native_boundary");
        symbol["parameters"][1]["name"] = Value::String("mode".into());
        symbol["parameters"][1]["ty"] = serde_json::json!({
            "spelling": "std::optional<BoundaryMode>",
            "canonical": "std::optional<terlan_fixture::BoundaryMode>",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "new")["args"] = serde_json::json!([
            {"name": "value", "ty": "List[Int]"},
            {"name": "mode", "ty": "BoundaryMode"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_enum_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate optional enum adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read optional enum adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional enum adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read optional enum bridge");
    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("read optional enum helper");
    assert!(header.contains("rust::Slice<const std::int64_t> value, std::int64_t mode"));
    assert!(source
        .contains("std::optional<BoundaryMode>(static_cast<terlan_fixture::BoundaryMode>(mode))"));
    assert!(bridge.contains("value: &[i64], mode: i64"));
    assert!(helper.contains("\"raw\" => 7_i64"));
    assert!(helper.contains("\"doubled\" => 41_i64"));
    assert!(helper.contains("\"offset\" => 99_i64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_wraps_integer_compatibility_enums() {
    let manifest = write_fixture_variant("optional_cpp_integer_enum", |manifest| {
        let symbol = symbol_mut(manifest, "function.make_native_boundary");
        symbol["parameters"][1]["name"] = Value::String("mode".into());
        symbol["parameters"][1]["ty"] = serde_json::json!({
            "spelling": "std::optional<BoundaryMode>",
            "canonical": "std::optional<terlan_fixture::BoundaryMode>",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "new")["args"] = serde_json::json!([
            {"name": "value", "ty": "List[Int]"},
            {"name": "mode", "ty": "Int"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_integer_enum_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate integer enum adapter");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read integer enum adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read integer enum bridge");
    assert!(source
        .contains("std::optional<BoundaryMode>(static_cast<terlan_fixture::BoundaryMode>(mode))"));
    assert!(bridge.contains("value: &[i64], mode: i64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_casts_integer_compatibility_enums() {
    let manifest = write_fixture_variant("cpp_integer_enum", |manifest| {
        let symbol = symbol_mut(manifest, "function.make_native_boundary");
        symbol["parameters"][1]["name"] = Value::String("mode".into());
        symbol["parameters"][1]["ty"] = serde_json::json!({
            "spelling": "BoundaryMode",
            "canonical": "terlan_fixture::BoundaryMode",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false,
            "enum_type": true
        });
        function_mut(manifest, "new")["args"] = serde_json::json!([
            {"name": "value", "ty": "List[Int]"},
            {"name": "mode", "ty": "Int"}
        ]);
    });
    let out_dir = temp_dir("cpp_integer_enum_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate direct integer enum adapter");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read integer enum adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read integer enum bridge");
    assert!(source.contains("static_cast<terlan_fixture::BoundaryMode>(mode)"));
    assert!(bridge.contains("value: &[i64], mode: i64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_adapter_omits_required_middle_optional_and_wraps_resource_reference() {
    let manifest = write_fixture_variant("optional_cpp_resource_middle", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"] = serde_json::json!([
            {
                "name": "offset",
                "ty": {
                    "spelling": "std::optional<std::int64_t>",
                    "canonical": "std::optional<std::int64_t>",
                    "is_const": false,
                    "pointer_depth": 0,
                    "reference": "none",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input"
            },
            {
                "name": "boundary",
                "ty": {
                    "spelling": "const std::optional<NativeBoundary> &",
                    "canonical": "const std::optional<terlan_fixture::NativeBoundary> &",
                    "is_const": true,
                    "pointer_depth": 0,
                    "reference": "lvalue",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input",
                "default": "={}"
            },
            {
                "name": "scale",
                "ty": {
                    "spelling": "double",
                    "canonical": "double",
                    "is_const": false,
                    "pointer_depth": 0,
                    "reference": "none",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input"
            }
        ]);
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "other", "ty": "NativeBoundary"},
            {"name": "scale", "ty": "Float"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_resource_middle_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate optional resource adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read optional resource header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional resource source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read optional resource bridge");
    assert!(header.contains(
        "const terlan_fixture::NativeBoundary& value, const terlan_fixture::NativeBoundary& boundary, double scale"
    ));
    assert!(source.contains(
        "value.shifted(std::nullopt, std::optional<terlan_fixture::NativeBoundary>(boundary), scale)"
    ));
    assert!(bridge.contains("value: &NativeBoundary, boundary: &NativeBoundary, scale: f64"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_adapter_aligns_positive_resource_with_pos_abbreviation() {
    let manifest = write_fixture_variant("optional_cpp_positive_resource", |manifest| {
        let symbol = symbol_mut(manifest, "method.native_boundary.shifted");
        symbol["parameters"] = serde_json::json!([
            {
                "name": "weight",
                "ty": {
                    "spelling": "const std::optional<NativeBoundary> &",
                    "canonical": "const std::optional<terlan_fixture::NativeBoundary> &",
                    "is_const": true,
                    "pointer_depth": 0,
                    "reference": "lvalue",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input",
                "default": "={}"
            },
            {
                "name": "pos_weight",
                "ty": {
                    "spelling": "const std::optional<NativeBoundary> &",
                    "canonical": "const std::optional<terlan_fixture::NativeBoundary> &",
                    "is_const": true,
                    "pointer_depth": 0,
                    "reference": "lvalue",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input",
                "default": "={}"
            },
            {
                "name": "scale",
                "ty": {
                    "spelling": "double",
                    "canonical": "double",
                    "is_const": false,
                    "pointer_depth": 0,
                    "reference": "none",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "direction": "input"
            }
        ]);
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "positive_weight", "ty": "NativeBoundary"},
            {"name": "scale", "ty": "Float"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_positive_resource_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate abbreviated optional resource");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional resource source");
    assert!(source.contains(
        "value.shifted(std::nullopt, std::optional<terlan_fixture::NativeBoundary>(pos_weight), scale)"
    ));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_wraps_bool_in_cpp_optional() {
    let manifest = write_fixture_variant("optional_cpp_bool", |manifest| {
        let symbol = symbol_mut(manifest, "function.make_native_boundary");
        symbol["parameters"][1]["name"] = Value::String("enabled".into());
        symbol["parameters"][1]["ty"] = serde_json::json!({
            "spelling": "std::optional<bool>",
            "canonical": "std::optional<bool>",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "new")["args"] = serde_json::json!([
            {"name": "value", "ty": "List[Int]"},
            {"name": "enabled", "ty": "Bool"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_bool_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate optional bool adapter");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional bool adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read optional bool bridge");
    assert!(source.contains("std::optional<bool>(enabled)"));
    assert!(bridge.contains("value: &[i64], enabled: bool"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_owned_value_adapter_lowers_optional_presence_pair() {
    let manifest = write_fixture_variant("optional_cpp_presence_pair", |manifest| {
        let symbol = symbol_mut(manifest, "function.make_native_boundary");
        symbol["parameters"][1]["name"] = Value::String("enabled".into());
        symbol["parameters"][1]["ty"] = serde_json::json!({
            "spelling": "std::optional<bool>",
            "canonical": "std::optional<bool>",
            "is_const": false,
            "pointer_depth": 0,
            "reference": "none",
            "function_pointer": false,
            "template_dependent": false
        });
        function_mut(manifest, "new")["args"] = serde_json::json!([
            {"name": "value", "ty": "List[Int]"},
            {"name": "has_enabled", "ty": "Bool"},
            {"name": "enabled", "ty": "Bool"}
        ]);
    });
    let out_dir = temp_dir("optional_cpp_presence_pair_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate optional presence-pair adapter");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("read optional presence-pair adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("read optional presence-pair adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs"))
        .expect("read optional presence-pair bridge");
    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("read optional presence-pair helper");
    assert!(header.contains("bool has_enabled, bool enabled"));
    assert!(source.contains("has_enabled ? std::optional<bool>(enabled) : std::nullopt"));
    assert!(bridge.contains("has_enabled: bool, enabled: bool"));
    assert!(helper.contains("*arg_1, *arg_2"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[path = "projections_and_options.rs"]
mod projections_and_options;

#[test]
pub(super) fn generated_owned_value_adapter_accepts_borrowed_char_vector_bytes() {
    let manifest = write_fixture_variant("char_vector_bytes", |manifest| {
        symbol_mut(manifest, "method.native_boundary.shifted")["parameters"][0]["ty"] = serde_json::json!({
            "spelling": "const std::vector<char>&",
            "canonical": "const std::vector<char> &",
            "is_const": true, "pointer_depth": 0, "reference": "lvalue",
            "function_pointer": false, "template_dependent": false
        });
        function_mut(manifest, "shifted")["args"] = serde_json::json!([
            {"name": "boundary", "ty": "NativeBoundary"},
            {"name": "bytes", "ty": "Bytes"}
        ]);
    });
    let out = temp_dir("char_vector_bytes_out");
    generate_cpp_bindings(&manifest, &out).expect("generate char vector input adapter");
    let source =
        fs::read_to_string(out.join("native/rust/cpp/terlan_owned_value_adapters.cc")).unwrap();
    let bridge = fs::read_to_string(out.join("native/rust/src/lib.rs")).unwrap();
    assert!(source.contains("rust::Slice<const std::uint8_t> delta"));
    assert!(source.contains("std::vector<char>(delta.begin(), delta.end())"));
    assert!(bridge.contains("delta: &[u8]"));
    let source = fs::read_to_string(out.join("src/cpp_fixture/NativeBoundary.terl")).unwrap();
    assert!(source.contains("import std.vm.Bytes."));
    fs::remove_dir_all(manifest.parent().unwrap()).unwrap();
    fs::remove_dir_all(out).unwrap();
}
