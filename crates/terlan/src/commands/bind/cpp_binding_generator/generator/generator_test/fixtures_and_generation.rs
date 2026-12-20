use super::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub(super) fn temp_dir(name: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "terlan_cxx_bind_{name}_{}_{}",
        std::process::id(),
        now
    ))
}

pub(super) fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cpp_native_boundary")
}

pub(super) fn fixture_manifest() -> PathBuf {
    fixture_dir().join("native-binding.json")
}

pub(super) fn extractor_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/cpp_metadata_extractor/fixtures")
}

pub(super) fn write_fixture_variant(name: &str, mutate: impl FnOnce(&mut Value)) -> PathBuf {
    let root = temp_dir(name);
    fs::create_dir_all(&root).expect("create variant dir");
    fs::copy(
        fixture_dir().join("native_boundary.hpp"),
        root.join("native_boundary.hpp"),
    )
    .expect("copy header");
    fs::copy(
        fixture_dir().join("native_boundary.cc"),
        root.join("native_boundary.cc"),
    )
    .expect("copy source");
    let mut value: Value = serde_json::from_str(
        &fs::read_to_string(fixture_manifest()).expect("read fixture metadata"),
    )
    .expect("parse fixture metadata");
    mutate(&mut value);
    let manifest = root.join("native-binding.json");
    fs::write(
        &manifest,
        serde_json::to_string_pretty(&value).expect("render variant"),
    )
    .expect("write variant");
    manifest
}

pub(super) fn symbol_mut<'a>(metadata: &'a mut Value, id: &str) -> &'a mut Value {
    metadata["cpp_metadata"]["symbols"]
        .as_array_mut()
        .expect("symbols")
        .iter_mut()
        .find(|symbol| symbol["id"] == id)
        .expect("fixture symbol")
}

pub(super) fn policy_mut<'a>(manifest: &'a mut Value, id: &str) -> &'a mut Value {
    manifest["mapping"]["symbols"]
        .as_array_mut()
        .expect("mapping symbols")
        .iter_mut()
        .find(|policy| policy["symbol"] == id)
        .expect("fixture policy")
}

pub(super) fn function_mut<'a>(manifest: &'a mut Value, name: &str) -> &'a mut Value {
    manifest["modules"]
        .as_array_mut()
        .expect("modules")
        .iter_mut()
        .flat_map(|module| {
            module["functions"]
                .as_array_mut()
                .expect("module functions")
        })
        .find(|function| function["name"] == name)
        .expect("fixture function")
}

pub(super) fn select_for_binding(manifest: &mut Value, id: &str) {
    let policy = policy_mut(manifest, id);
    policy["disposition"] = Value::String("bind".into());
    policy
        .as_object_mut()
        .expect("mapping policy")
        .remove("rejection");
}

#[test]
pub(super) fn generated_owned_resource_tuple_uses_a_cxx_carrier_and_handle_tuple_protocol() {
    let manifest = write_fixture_variant("owned_resource_tuple", |manifest| {
        manifest["cpp_metadata"]["symbols"]
            .as_array_mut()
            .expect("symbols")
            .push(serde_json::json!({
                "id": "function.make_native_boundary_pair",
                "cpp_name": "make_native_boundary_pair",
                "source": {"path": "native_boundary.hpp", "line": 18, "column": 33},
                "kind": "function",
                "documentation": "Creates two owned native boundaries.",
                "annotations": ["TERLAN_BIND"],
                "overload_set": "terlan_fixture::make_native_boundary_pair",
                "returns": {
                    "spelling": "std::tuple<NativeBoundary, NativeBoundary>",
                    "canonical": "std::tuple<terlan_fixture::NativeBoundary, terlan_fixture::NativeBoundary>",
                    "is_const": false,
                    "pointer_depth": 0,
                    "reference": "none",
                    "function_pointer": false,
                    "template_dependent": false
                },
                "parameters": [{
                    "name": "value",
                    "ty": {
                        "spelling": "std::int64_t",
                        "canonical": "std::int64_t",
                        "is_const": false,
                        "pointer_depth": 0,
                        "reference": "none",
                        "function_pointer": false,
                        "template_dependent": false
                    },
                    "direction": "input"
                }],
                "noexcept": true,
                "template_parameters": [],
                "overload_candidates": 1
            }));
        manifest["mapping"]["symbols"]
            .as_array_mut()
            .expect("policies")
            .push(serde_json::json!({
                "symbol": "function.make_native_boundary_pair",
                "disposition": "bind"
            }));
        let module = manifest["modules"]
            .as_array_mut()
            .expect("modules")
            .iter_mut()
            .find(|module| module["module"] == "cpp_fixture.NativeBoundary")
            .expect("native boundary module");
        module["functions"]
            .as_array_mut()
            .expect("functions")
            .push(serde_json::json!({
                "name": "pair",
                "operation": "cpp_fixture.native_boundary.pair",
                "cpp_symbol": "function.make_native_boundary_pair",
                "role": "free_function",
                "args": [{"name": "value", "ty": "Int"}],
                "returns": "{NativeBoundary, NativeBoundary}",
                "blocking": "fast",
                "resource": "opaque_handle",
                "documentation": "Creates two independently owned handles."
            }));
    });
    let out_dir = temp_dir("owned_resource_tuple_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("generate owned resource tuple");
    let header =
        fs::read_to_string(out_dir.join("native/rust/include/terlan_owned_value_adapters.hpp"))
            .expect("tuple adapter header");
    let source = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
        .expect("tuple adapter source");
    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs")).expect("bridge");
    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("helper");

    assert!(header.contains("class TerlanOwnedTupleCppFixtureNativeBoundaryPair final"));
    assert!(header.contains("std::unique_ptr<terlan_fixture::NativeBoundary> value_0_"));
    assert!(source.contains("auto result = terlan_fixture::make_native_boundary_pair(value);"));
    assert!(source.contains("std::get<0>(std::move(result))"));
    assert!(source.contains("std::get<1>(std::move(result))"));
    assert!(bridge.contains("type TerlanOwnedTupleCppFixtureNativeBoundaryPair;"));
    assert!(bridge.contains("terlan_owned_tuple_cpp_fixture_nativeboundary_pair_take_1"));
    assert!(helper.contains("ffi::terlan_owned_tuple_cpp_fixture_nativeboundary_pair("));
    assert!(helper.contains("ok_tuple_handles {}"));
    assert!(helper.contains("HandleValue::CppFixtureNativeBoundaryNativeBoundary(value_1)"));
}

#[test]
pub(super) fn structured_cpp_metadata_generates_real_cxx_package() {
    let out_dir = temp_dir("outputs");

    let summary =
        generate_cpp_bindings(&fixture_manifest(), &out_dir).expect("generate cxx package");

    assert_eq!(
        summary,
        CppBindingGenerationSummary {
            module_count: 2,
            function_count: 21,
            skipped_symbol_count: 11,
        }
    );
    for path in [
        "terlan.toml",
        "src/cpp_fixture/NativeBoundary.terl",
        "src/cpp_fixture/NativeGauge.terl",
        "tests/cpp_fixture/NativeBoundaryTest.terl",
        "tests/cpp_fixture/NativeGaugeTest.terl",
        "native/terlan-native.toml",
        "native/rust/Cargo.toml",
        "native/rust/build.rs",
        "native/rust/src/lib.rs",
        "native/rust/src/bin/native_boundary_helper.rs",
        "native/rust/include/native_boundary.hpp",
        "native/rust/include/terlan_enum_adapters.hpp",
        "native/rust/include/terlan_string_adapters.hpp",
        "native/rust/include/terlan_collection_adapters.hpp",
        "native/rust/include/terlan_exception_adapters.hpp",
        "native/rust/include/terlan_owned_value_adapters.hpp",
        "native/rust/include/terlan_mutation_adapters.hpp",
        "native/rust/cpp/native_boundary.cc",
        "native/rust/cpp/terlan_enum_adapters.cc",
        "native/rust/cpp/terlan_string_adapters.cc",
        "native/rust/cpp/terlan_collection_adapters.cc",
        "native/rust/cpp/terlan_exception_adapters.cc",
        "native/rust/cpp/terlan_owned_value_adapters.cc",
        "native/rust/cpp/terlan_mutation_adapters.cc",
        "bindings/native-binding-manifest.json",
        "bindings/skipped-symbols.json",
    ] {
        assert!(out_dir.join(path).is_file(), "missing generated {path}");
    }
    let package_manifest = fs::read_to_string(out_dir.join("terlan.toml")).expect("terlan.toml");
    assert!(package_manifest.contains("namespace = \"cpp_fixture\""));
    assert!(package_manifest.contains("artifact = \"library\""));
    assert!(package_manifest.contains("[native.rust]"));
    assert!(package_manifest.contains("path = \"native/rust\""));
    assert!(package_manifest.contains("helper = \"native-boundary-helper\""));
    assert!(package_manifest
        .contains("helper_env = \"TERLAN_CPP_FIXTURE_NATIVE_BOUNDARY_HELPER_PATH\""));

    let bridge = fs::read_to_string(out_dir.join("native/rust/src/lib.rs")).expect("bridge");
    assert!(bridge.contains("#[cxx::bridge(namespace = \"terlan_fixture\")]"));
    assert!(bridge.contains("type NativeBoundary;"));
    assert!(bridge.contains("type NativeGauge;"));
    assert!(!bridge.contains("fn make_native_boundary("));
    assert!(bridge.contains(
        "fn terlan_owned_value_cpp_fixture_nativeboundary_new(value: &[i64]) -> UniquePtr<NativeBoundary>;"
    ));
    assert!(bridge.contains(
        "fn terlan_owned_value_cpp_fixture_nativeboundary_shifted(value: &NativeBoundary, delta: i64) -> UniquePtr<NativeBoundary>;"
    ));
    assert!(bridge.contains("fn make_native_gauge(value: i64) -> UniquePtr<NativeGauge>;"));
    assert!(bridge.contains("fn sum_snapshot_fields(value: i64, doubled: i64) -> i64;"));
    assert!(bridge.contains("fn sum_integer_list(values: &[i64]) -> i64;"));
    assert!(bridge.contains("fn sum_float_list(values: &[f64]) -> f64;"));
    assert!(bridge.contains("type NativeSnapshot;"));
    assert!(bridge.contains("fn make_native_snapshot(value: i64) -> UniquePtr<NativeSnapshot>;"));
    assert!(bridge.contains("fn projected_value(self: &NativeSnapshot) -> i64;"));
    assert!(bridge.contains("fn add(self: Pin<&mut NativeBoundary>, delta: i64);"));
    assert!(bridge.contains("fn doubled(self: &NativeBoundary) -> i64;"));
    assert!(bridge.contains("fn label(self: &NativeBoundary) -> UniquePtr<CxxString>;"));
    assert!(bridge.contains("fn bytes(self: &NativeBoundary) -> UniquePtr<CxxVector<u8>>;"));
    assert!(bridge.contains("fn samples(self: &NativeBoundary) -> UniquePtr<CxxVector<i64>>;"));
    assert!(bridge.contains(
        "fn terlan_enum_cpp_fixture_nativeboundary_mode(value: &NativeBoundary) -> UniquePtr<CxxString>;"
    ));
    assert!(!bridge.contains("BoundaryMode::"));
    assert!(bridge.contains("type TerlanExceptionEnvelope;"));
    assert!(bridge.contains(
        "fn terlan_exception_cpp_fixture_nativeboundary_tripled_or_error(value: &NativeBoundary) -> UniquePtr<TerlanExceptionEnvelope>;"
    ));
    assert!(!bridge.contains("fn tripled_or_throw("));
    assert!(bridge.contains("fn increment(self: Pin<&mut NativeGauge>, delta: i64);"));

    let helper = fs::read_to_string(out_dir.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("helper");
    assert!(helper.contains("CppFixtureNativeBoundaryNativeBoundary("));
    assert!(helper.contains("CppFixtureNativeGaugeNativeGauge("));
    assert!(helper.contains("cpp_fixture.native_boundary.new"));
    assert!(helper.contains("cpp_fixture.native_gauge.new"));
    assert!(helper.contains("cpp_fixture.native_boundary.snapshot"));
    assert!(helper.contains("cpp_fixture.native_boundary.sum_snapshot"));
    assert!(helper.contains("cpp_fixture.native_boundary.sum_integers"));
    assert!(helper.contains("cpp_fixture.native_boundary.sum_floats"));
    assert!(helper.contains("cpp_fixture.native_boundary.owned_snapshot"));
    assert!(helper.contains("owned value projection returned null"));
    assert!(helper.contains("Arg::Record(arg_0)"));
    assert!(helper.contains("arg_0.int(\"NativeSnapshot\", \"value\")"));
    assert!(helper.contains("ok_record"));
    assert!(helper.contains("ok_string"));
    assert!(helper.contains("ok_bytes"));
    assert!(helper.contains("ok_ints"));
    assert!(helper.contains("ok_atom"));
    assert!(!helper.contains(" 41 "));
    assert!(helper.contains("result_ok_int"));
    assert!(helper.contains("result_err"));
    assert!(helper.contains("getrandom::fill(&mut owner)"));
    assert!(helper.contains("cross_owner_handle"));
    assert!(!helper.contains("sensitive upstream exception payload"));
    assert!(helper.contains(
        "the generated wire decoder stays protocol-complete across package-specific operation subsets"
    ));
    assert!(helper.contains(
        "copied-record accessors stay protocol-complete across package-specific field subsets"
    ));

    let cargo = fs::read_to_string(out_dir.join("native/rust/Cargo.toml")).expect("Cargo.toml");
    assert!(cargo.contains("cxx = \"=1.0.197\""));
    assert!(cargo.contains("getrandom = \"=0.3.4\""));
    assert!(cargo.contains("cxx-build = \"=1.0.197\""));
    let build = fs::read_to_string(out_dir.join("native/rust/build.rs")).expect("build.rs");
    assert!(build.contains("cxx_build::bridge(root.join(\"src/lib.rs\"))"));
    assert!(build.contains("root.join(\"cpp/native_boundary.cc\")"));
    assert!(build.contains("build.std(\"c++14\")"));
    assert!(build.contains("build.include(root.join(\"include\"))"));
    assert!(build.contains("build.define(\"TERLAN_CPP_FIXTURE\", Some(\"1\"))"));
    assert!(build.contains("build.file(root.join(\"cpp/terlan_enum_adapters.cc\"))"));
    assert!(build.contains("build.file(root.join(\"cpp/terlan_exception_adapters.cc\"))"));
    assert!(build.contains("build.file(root.join(\"cpp/terlan_owned_value_adapters.cc\"))"));

    let owned_value_adapter =
        fs::read_to_string(out_dir.join("native/rust/cpp/terlan_owned_value_adapters.cc"))
            .expect("owned value adapter");
    assert!(owned_value_adapter.contains(
        "std::make_unique<terlan_fixture::NativeBoundary>(make_native_boundary(IntArrayRef(value.data(), value.size())))"
    ));
    assert!(!owned_value_adapter.contains("offset"));
    assert!(owned_value_adapter.contains("catch (...)"));
    assert!(owned_value_adapter
        .contains("std::make_unique<terlan_fixture::NativeBoundary>(value.shifted(delta))"));
    assert!(!owned_value_adapter.contains("std::unique_ptr<NativeBoundary> make_native_boundary"));

    let enum_adapter = fs::read_to_string(out_dir.join("native/rust/cpp/terlan_enum_adapters.cc"))
        .expect("enum adapter");
    assert!(enum_adapter.contains("BoundaryMode::Raw"));
    assert!(enum_adapter.contains("BoundaryMode::Doubled"));
    assert!(enum_adapter.contains("BoundaryMode::Offset"));
    assert!(!enum_adapter.contains("BoundaryMode::Hidden"));
    assert!(!enum_adapter.contains(" = 7"));
    assert!(!enum_adapter.contains(" = 41"));
    assert!(!enum_adapter.contains(" = 99"));

    let exception_adapter =
        fs::read_to_string(out_dir.join("native/rust/cpp/terlan_exception_adapters.cc"))
            .expect("exception adapter");
    assert!(exception_adapter.contains("catch (...)"));
    assert!(exception_adapter.contains("boundary_operation_failed"));
    assert!(exception_adapter.contains("Native boundary operation failed."));
    assert!(!exception_adapter.contains("sensitive upstream exception payload"));

    let boundary_metadata =
        fs::read_to_string(out_dir.join("native/terlan-native.toml")).expect("metadata");
    let metadata: serde_json::Value =
        toml::from_str(&boundary_metadata).expect("native ABI tables");
    assert_eq!(
        metadata["functions"]["cpp_fixture.NativeBoundary.new"]["operation"],
        "cpp_fixture.native_boundary.new"
    );
    assert!(boundary_metadata.contains("target = \"x86_64-unknown-linux-gnu\""));
    assert!(boundary_metadata.contains("language_standard = \"c++14\""));
    assert!(boundary_metadata.contains("mapping_schema = \"terlan.cpp.mapping.v1\""));
    assert!(boundary_metadata.contains("handle_scope = \"worker_random_256\""));
    assert!(boundary_metadata.contains("cross_owner = \"reject\""));
    for field in [
        "[public_adapter]",
        "adapter_abi_version = 1",
        "calling_convention = \"system_v\"",
        "execution_context = \"explicit\"",
        "capability_lifetimes = \"explicit\"",
        "resource_lifetimes = \"execution_context_scoped\"",
        "max_frame_bytes = 1048576",
        "max_transfer_bytes = 16777216",
        "status_model = \"status_values\"",
        "callback_reentrancy = \"forbidden\"",
        "async_completion = \"single_shot\"",
    ] {
        assert!(boundary_metadata.contains(field), "missing `{field}`");
    }
    // The compiled-helper protocol test checks frame bounds, chunking and
    // request correlation. Private transport source spelling is not an ABI.

    let normalized = fs::read_to_string(out_dir.join("bindings/native-binding-manifest.json"))
        .expect("normalized binding manifest");
    assert!(normalized.contains("\"canonical\": \"std::int64_t\""));
    assert!(normalized.contains("\"direction\": \"input\""));
    assert!(normalized.contains("\"overload_set\": \"terlan_fixture::make_native_boundary\""));
    assert!(normalized.contains("\"-DTERLAN_CPP_FIXTURE=1\""));

    let source = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeBoundary.terl"))
        .expect("Terlan module");
    assert!(source.contains("pub opaque type NativeBoundary."));
    assert!(source.contains("pub struct NativeSnapshot {"));
    assert!(source.contains("value: Int,"));
    assert!(source.contains("doubled: Int"));
    assert!(source.contains("pub native_snapshot(value: Int, doubled: Int): NativeSnapshot ->"));
    assert!(source.contains("NativeSnapshot {value: value, doubled: doubled}."));
    assert!(source.contains("pub sum_snapshot(snapshot: NativeSnapshot): Int."));
    assert!(source.contains("pub sum_integers(values: List[Int]): Int."));
    assert!(source.contains("pub sum_floats(values: List[Float]): Float."));
    assert!(source.contains("pub label(boundary: NativeBoundary): String."));
    assert!(source.contains("pub bytes(boundary: NativeBoundary): std.vm.Bytes."));
    assert!(source.contains("pub samples(boundary: NativeBoundary): List[Int]."));
    assert!(source.contains("pub type Raw = Atom[\"raw\"]."));
    assert!(source.contains("pub type Doubled = Atom[\"doubled\"]."));
    assert!(source.contains("pub type Offset = Atom[\"offset\"]."));
    assert!(source
        .contains("pub type BoundaryMode = Atom[\"raw\"] | Atom[\"doubled\"] | Atom[\"offset\"]."));
    assert!(source.contains("pub mode(boundary: NativeBoundary): BoundaryMode."));
    assert!(!source.contains("41"));
    assert!(!source.contains("Hidden"));
    assert!(!source.contains("123"));
    assert!(source
        .contains("pub tripled_or_error(boundary: NativeBoundary): Result[Int, std.core.Error]."));
    assert!(source.contains("@compiler.native"));
    assert!(!source.contains("std.native"));
    assert!(!source.contains("torch"));
    let generated_test =
        fs::read_to_string(out_dir.join("tests/cpp_fixture/NativeBoundaryTest.terl"))
            .expect("generated Terlan test");
    assert!(generated_test.contains("let boundary = new([40]);"));
    assert!(generated_test
        .contains("import cpp_fixture.NativeBoundary.{Doubled, NativeSnapshot, Offset, Raw,"));
    assert!(generated_test
        .contains("copied_mode == Raw or copied_mode == Doubled or copied_mode == Offset"));
    assert!(!generated_test.contains("Atom[\"raw\"]"));
    assert!(
        generated_test.contains("let _contained_tripled_or_error = tripled_or_error(boundary);")
    );
    let gauge_source = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeGauge.terl"))
        .expect("second Terlan module");
    assert!(gauge_source.contains("pub opaque type NativeGauge."));
    assert!(gauge_source.contains("@compiler.native"));
    let gauge_test = fs::read_to_string(out_dir.join("tests/cpp_fixture/NativeGaugeTest.terl"))
        .expect("second generated Terlan test");
    assert!(gauge_test.contains("let boundary = new(40);"));
    assert!(gauge_test.contains("increment(boundary, 2);"));
    assert!(gauge_test.contains("observed == 42 and live_count() == 0."));
    assert!(!gauge_test.contains("Bool -> true"));

    fs::remove_dir_all(out_dir).expect("remove generated outputs");
}

#[test]
pub(super) fn generated_module_imports_sibling_owned_types() {
    let manifest = write_fixture_variant("sibling_type_import", |manifest| {
        manifest["modules"][1]["type_imports"] =
            serde_json::json!(["cpp_fixture.NativeBoundary.NativeBoundary"]);
    });
    let out_dir = temp_dir("sibling_type_import_out");

    generate_cpp_bindings(&manifest, &out_dir).expect("generate sibling type import");

    let source = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeGauge.terl"))
        .expect("generated NativeGauge module");
    assert!(source.contains(
        "module cpp_fixture.NativeGauge.\n\nimport cpp_fixture.NativeBoundary.NativeBoundary.\n\n"
    ));

    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_module_rejects_unresolved_or_duplicate_type_imports() {
    for (name, imports, expected) in [
        (
            "unresolved_type_import",
            serde_json::json!(["cpp_fixture.Missing.NativeBoundary"]),
            "does not resolve to a sibling module type",
        ),
        (
            "duplicate_type_import",
            serde_json::json!([
                "cpp_fixture.NativeBoundary.NativeBoundary",
                "cpp_fixture.NativeBoundary.NativeBoundary"
            ]),
            "duplicate generated type import",
        ),
        (
            "self_type_import",
            serde_json::json!(["cpp_fixture.NativeGauge.NativeGauge"]),
            "cannot import its own generated type",
        ),
    ] {
        let manifest = write_fixture_variant(name, |manifest| {
            manifest["modules"][1]["type_imports"] = imports;
        });
        let error = generate_cpp_bindings(&manifest, &temp_dir(&format!("{name}_out")))
            .expect_err("invalid generated type import must fail");
        assert!(error.contains(expected), "unexpected error: {error}");
        fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    }
}

#[test]
pub(super) fn generated_functions_preserve_validated_public_defaults() {
    let manifest = write_fixture_variant("public_default", |manifest| {
        function_mut(manifest, "shifted")["args"][1]["default"] = Value::String("1".into());
    });
    let out_dir = temp_dir("public_default_out");

    generate_cpp_bindings(&manifest, &out_dir).expect("generate public default");

    let source = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeBoundary.terl"))
        .expect("generated NativeBoundary module");
    assert!(
        source.contains("pub shifted(boundary: NativeBoundary, delta: Int = 1): NativeBoundary.")
    );

    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn generated_functions_reject_unsafe_or_nontrailing_public_defaults() {
    let invalid = write_fixture_variant("invalid_public_default", |manifest| {
        function_mut(manifest, "shifted")["args"][1]["default"] = Value::String("0; panic".into());
    });
    let error = generate_cpp_bindings(&invalid, &temp_dir("invalid_public_default_out"))
        .expect_err("unsafe public default must fail");
    assert!(
        error.contains("has invalid default"),
        "unexpected error: {error}"
    );
    fs::remove_dir_all(invalid.parent().expect("variant root")).expect("remove variant");

    let nontrailing = write_fixture_variant("nontrailing_public_default", |manifest| {
        let function = function_mut(manifest, "shifted");
        function["args"][1]["default"] = Value::String("1".into());
        function["args"]
            .as_array_mut()
            .expect("arguments")
            .push(serde_json::json!({"name": "later", "ty": "Int"}));
    });
    let error = generate_cpp_bindings(&nontrailing, &temp_dir("nontrailing_public_default_out"))
        .expect_err("required argument after default must fail");
    assert!(
        error.contains("has required argument `later` after a defaulted argument"),
        "unexpected error: {error}"
    );
    fs::remove_dir_all(nontrailing.parent().expect("variant root")).expect("remove variant");
}

#[test]
pub(super) fn generated_terlan_composition_keeps_native_leaves_private() {
    let manifest = write_fixture_variant("terlan_composition", |manifest| {
        let module = manifest["modules"]
            .as_array_mut()
            .expect("modules")
            .iter_mut()
            .find(|module| module["module"] == "cpp_fixture.NativeBoundary")
            .expect("native boundary module");
        let functions = module["functions"].as_array_mut().expect("functions");
        functions.push(serde_json::json!({
            "name": "shifted_private",
            "operation": "cpp_fixture.native_boundary.shifted_private",
            "cpp_symbol": "method.native_boundary.shifted",
            "visibility": "private",
            "role": "immutable_method",
            "args": [
                {"name": "boundary", "ty": "NativeBoundary"},
                {"name": "delta", "ty": "Int"}
            ],
            "returns": "NativeBoundary",
            "blocking": "fast",
            "resource": "opaque_handle",
            "documentation": "Private exact CXX leaf."
        }));
        functions.push(serde_json::json!({
            "name": "shifted_twice",
            "operation": "cpp_fixture.native_boundary.shifted_twice",
            "terlan_body": "shifted_private(boundary, delta + delta)",
            "role": "immutable_method",
            "args": [
                {"name": "boundary", "ty": "NativeBoundary"},
                {"name": "delta", "ty": "Int"}
            ],
            "returns": "NativeBoundary",
            "blocking": "fast",
            "resource": "opaque_handle",
            "documentation": "Public Terlan composition over one generated CXX leaf."
        }));
    });
    let out = temp_dir("terlan_composition_out");
    generate_cpp_bindings(&manifest, &out).expect("generate Terlan composition");
    let module = fs::read_to_string(out.join("src/cpp_fixture/NativeBoundary.terl"))
        .expect("generated module");
    let helper = fs::read_to_string(out.join("native/rust/src/bin/native_boundary_helper.rs"))
        .expect("generated helper");
    let metadata =
        fs::read_to_string(out.join("native/terlan-native.toml")).expect("native metadata");

    assert!(module.contains("@compiler.native\nshifted_private("));
    assert!(!module.contains("pub shifted_private("));
    assert!(module.contains(
        "pub shifted_twice(boundary: NativeBoundary, delta: Int): NativeBoundary ->\n    shifted_private(boundary, delta + delta)."
    ));
    assert!(helper.contains("cpp_fixture.native_boundary.shifted_private"));
    assert!(!helper.contains("cpp_fixture.native_boundary.shifted_twice"));
    assert!(metadata.contains("cpp_fixture.NativeBoundary.shifted_private"));
    assert!(!metadata.contains("cpp_fixture.NativeBoundary.shifted_twice"));
}

#[test]
pub(super) fn generated_terlan_composition_rejects_ambiguous_native_metadata() {
    let cases = [
        (
            "symbol",
            serde_json::json!("function.live_native_boundary_count"),
            None,
        ),
        ("empty", Value::Null, Some("")),
        ("terminator", Value::Null, Some("live_count().")),
    ];
    for (name, symbol, body) in cases {
        let manifest = write_fixture_variant(&format!("terlan_composition_{name}"), |manifest| {
            let function = function_mut(manifest, "live_count");
            function["cpp_symbol"] = symbol;
            function["terlan_body"] = serde_json::json!(body.unwrap_or("live_count()"));
        });
        let error = generate_cpp_bindings(&manifest, &temp_dir("invalid_terlan_composition"))
            .expect_err("reject invalid Terlan composition");
        assert!(
            error.contains("error[cpp.terlan_body."),
            "unexpected {name} error: {error}"
        );
    }
}

#[test]
pub(super) fn generated_cpp_function_family_expands_exact_metadata_symbols() {
    let manifest = write_fixture_variant("cpp_function_family", |manifest| {
        let policies = manifest["mapping"]["symbols"]
            .as_array_mut()
            .expect("mapping symbols");
        policies.retain(|policy| policy["symbol"] != "method.native_boundary.shifted");
        manifest["mapping"]["symbol_families"] = serde_json::json!([{
            "symbols": ["method.native_boundary.shifted"],
            "disposition": "bind"
        }]);
        let module = &mut manifest["modules"][0];
        let functions = module["functions"].as_array_mut().expect("functions");
        functions.retain(|function| function["name"] != "shifted");
        module["function_families"] = serde_json::json!([{
            "operation_prefix": "cpp_fixture.native_boundary",
            "visibility": "private",
            "role": "immutable_method",
            "args": [
                {"name": "boundary", "ty": "NativeBoundary"},
                {"name": "delta", "ty": "Int"}
            ],
            "returns": "NativeBoundary",
            "blocking": "fast",
            "resource": "owned_handle",
            "members": [
                {"cpp_symbol": "method.native_boundary.shifted"}
            ]
        }]);
    });
    let out_dir = temp_dir("cpp_function_family_out");
    generate_cpp_bindings(&manifest, &out_dir).expect("expand C++ function family");
    let module = fs::read_to_string(out_dir.join("src/cpp_fixture/NativeBoundary.terl"))
        .expect("read generated family module");
    let normalized = fs::read_to_string(out_dir.join("bindings/native-binding-manifest.json"))
        .expect("read normalized expanded manifest");
    assert!(module.contains("@compiler.native"));
    assert!(module.contains("shifted(boundary: NativeBoundary, delta: Int): NativeBoundary"));
    assert!(!module.contains("pub shifted("));
    assert!(normalized.contains("\"cpp_symbol\": \"method.native_boundary.shifted\""));
    assert!(normalized.contains("\"visibility\": \"private\""));
    assert!(!normalized.contains("function_families"));
    assert!(!normalized.contains("symbol_families"));
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}

#[test]
pub(super) fn committed_clang_metadata_is_consumed_offline_with_unsafe_facts_visible() {
    let fixture = extractor_fixture_dir();
    let text = fs::read_to_string(fixture.join("expected-metadata.json"))
        .expect("read committed extractor result");
    let metadata: CppMetadata =
        serde_json::from_str(&text).expect("consume normalized Clang metadata");

    assert_eq!(metadata.schema, CPP_METADATA_SCHEMA);
    assert_eq!(metadata.producer.name, "clang-libtooling");
    validate_compile_configuration(&metadata.compile, &fixture).expect("compile provenance");
    for symbol in &metadata.symbols {
        validate_cpp_symbol(symbol).expect("normalized declaration facts");
    }

    assert!(metadata.symbols.iter().any(|symbol| {
        symbol
            .parameters
            .iter()
            .any(|parameter| parameter.ty.pointer_depth > 0)
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol.kind == CppSymbolKind::Enum
            && symbol.cpp_name == "CounterMode"
            && symbol
                .enum_values
                .iter()
                .any(|value| value.name == "Doubled" && value.value == "41")
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol
            .returns
            .as_ref()
            .is_some_and(|returns| returns.reference != CppReferenceKind::None)
    }));
    assert!(metadata
        .symbols
        .iter()
        .any(|symbol| !symbol.template_parameters.is_empty()));
    assert!(metadata
        .symbols
        .iter()
        .any(|symbol| symbol.overload_candidates > 1));
    assert!(metadata.symbols.iter().any(|symbol| {
        !matches!(symbol.kind, CppSymbolKind::Record | CppSymbolKind::Enum) && !symbol.noexcept
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol.parameters.iter().any(|parameter| {
            parameter.direction == CppParameterDirection::Output && parameter.ty.pointer_depth == 1
        })
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol
            .fields
            .iter()
            .any(|field| field.name == "value_" && field.ty.canonical == "long")
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol
            .parameters
            .iter()
            .any(|parameter| parameter.ty.function_pointer)
    }));
    assert!(metadata.symbols.iter().any(|symbol| {
        symbol.direct_calls.iter().any(|call| {
            call.id == "method:extractor_fixture::Counter::value()"
                && call.overload_set == "extractor_fixture::Counter::value"
                && call.kind == CppSymbolKind::Method
        })
    }));
}

/// Compiles one generated C++ adapter and exercises its bounded public protocol.
pub(super) fn compile_and_exercise_generated_cpp_adapter(
    out_dir: &Path,
    target_dir: &Path,
) -> PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let manifest = out_dir.join("native/rust/Cargo.toml");
    let test_output = std::process::Command::new(&cargo)
        .args(["test", "--manifest-path"])
        .arg(&manifest)
        .args(["--offline", "--quiet"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("run generated cxx tests");
    assert!(
        test_output.status.success(),
        "generated cxx tests failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&test_output.stdout),
        String::from_utf8_lossy(&test_output.stderr)
    );

    let build_output = std::process::Command::new(cargo)
        .args(["build", "--manifest-path"])
        .arg(&manifest)
        .args(["--offline", "--quiet", "--bin", "native-boundary-helper"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("build generated helper");
    assert!(
        build_output.status.success(),
        "generated helper failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build_output.stdout),
        String::from_utf8_lossy(&build_output.stderr)
    );

    let helper = target_dir.join("debug/native-boundary-helper");
    assert!(
        helper.is_file(),
        "missing generated helper {}",
        helper.display()
    );
    crate::commands::bind::cpp_binding_generator::execution_test_support::assert_generated_helper_replies(
        &helper,
    );
    helper
}

#[test]
pub(super) fn generated_cxx_adapter_compiles_and_enforces_public_protocol() {
    let _guard = crate::commands::bind::native_helper_env_lock()
        .lock()
        .expect("native helper env lock");
    let out_dir = temp_dir("adapter_protocol");
    let target_dir = temp_dir("adapter_protocol_target");
    generate_cpp_bindings(&fixture_manifest(), &out_dir).expect("generate cxx package");

    compile_and_exercise_generated_cpp_adapter(&out_dir, &target_dir);

    fs::remove_dir_all(out_dir).expect("remove generated outputs");
    fs::remove_dir_all(target_dir).expect("remove generated target");
}

#[path = "fixtures_and_generation/owned_values.rs"]
mod owned_values;
