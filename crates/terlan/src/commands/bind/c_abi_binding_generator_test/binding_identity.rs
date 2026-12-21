use super::*;

/// Verifies generated public and Rust adapter identities remain unique.
#[test]
pub(super) fn structured_c_metadata_rejects_binding_identity_collisions() {
    let cases: &[crate::commands::bind::MetadataRejection] = &[
        (
            "terlan_overload_collision",
            "native_bindgen.terlan_overload_collision",
            |metadata| {
                metadata["modules"][0]["functions"][1]["name"] = Value::String("new".to_string());
                metadata["modules"][0]["functions"][1]["args"][0]["ty"] =
                    Value::String("Int".to_string());
            },
        ),
        (
            "adapter_name_collision",
            "native_bindgen.adapter_name_collision",
            |metadata| {
                metadata["modules"][0]["functions"][7]["adapter_name"] =
                    Value::String("unsqueeze".to_string());
            },
        ),
    ];

    for (name, family, mutate) in cases {
        let manifest = write_fixture_variant(name, *mutate);
        let out_dir = temp_dir(&format!("{name}_out"));
        let error = generate_c_abi_bindings(&manifest, &out_dir)
            .expect_err("ambiguous binding identity must fail");
        assert!(
            error.contains(&format!("error[{family}]")),
            "unexpected {name} diagnostic: {error}"
        );
        fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    }
}

/// Verifies generated Terlan APIs retain same-name, same-arity overloads when
/// their public parameter types are distinct.
#[test]
pub(super) fn structured_c_metadata_accepts_type_distinct_terlan_overloads() {
    let manifest = write_fixture_variant("typed_overload", |metadata| {
        metadata["modules"][0]["functions"][1]["name"] = Value::String("new".to_string());
        metadata["modules"][0]["functions"][1]["adapter_name"] =
            Value::String("read_new".to_string());
        metadata["modules"][0]["functions"][2]["name"] = Value::String("new".to_string());
        metadata["modules"][0]["functions"][2]["adapter_name"] =
            Value::String("add_new".to_string());
    });
    let out_dir = temp_dir("typed_overload_out");
    generate_c_abi_bindings(&manifest, &out_dir).expect("typed overload must generate");
    let source = fs::read_to_string(out_dir.join("src/c_abi_fixture/NativeBoundary.terl"))
        .expect("read generated Terlan overloads");
    assert!(source.contains("pub new(value: Int): NativeBoundary"));
    assert!(source.contains("pub (boundary: NativeBoundary) new(): Int"));
    let text = fs::read_to_string(out_dir.join("native/terlan-native.toml")).expect("metadata");
    let metadata: Value = toml::from_str(&text).expect("distinct native overload tables");
    let functions = &metadata["functions"];
    for (suffix, operation, arity) in [
        ("new/1/c_abi_fixture.native_boundary.new", "new", 1),
        ("new/1/c_abi_fixture.native_boundary.value", "value", 1),
        ("new/2", "add", 2),
        ("sample_count", "sample_count", 1),
    ] {
        let export = &functions[format!("c_abi_fixture.NativeBoundary.{suffix}")];
        assert_eq!(
            export["operation"],
            format!("c_abi_fixture.native_boundary.{operation}")
        );
        assert_eq!(export["arity"], arity);
    }
    fs::remove_dir_all(manifest.parent().expect("variant root")).expect("remove variant");
    fs::remove_dir_all(out_dir).expect("remove output");
}
