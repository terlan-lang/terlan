use super::*;
use serde_json::json;

#[test]
fn constructor_samples_are_data_and_apply_to_generated_tests() {
    let manifest = write_fixture_variant("samples", |m| {
        m["modules"][0]["functions"][0]["args"][0]["sample"] = json!([4, 5]);
    });
    let out = manifest.parent().unwrap().join("generated");
    generate_cpp_bindings(&manifest, &out).expect("generate lifecycle tests");
    let test = fs::read_to_string(out.join("tests/cpp_fixture/NativeBoundaryTest.terl")).unwrap();
    assert!(test.contains("new([4, 5])"));
    assert_eq!(
        render_sample_literal("List[Float]", &json!([1, 0.5])).unwrap(),
        "[1.0, 0.5]"
    );
    assert!(render_sample_literal("List[Int]", &json!([1.5])).is_err());
    assert!(render_sample_literal("String", &json!("x\"); injected()")).is_err());
    let invalid = write_fixture_variant("invalid_samples", |m| {
        m["modules"][0]["functions"][1]["args"][0]["sample"] = json!(1);
    });
    assert!(
        generate_cpp_bindings(&invalid, &invalid.parent().unwrap().join("out"))
            .unwrap_err()
            .to_string()
            .contains("only constructor")
    );
}

#[test]
fn catalog_binds_only_string_selector_and_rejects_invalid_metadata() {
    let path = write_fixture_variant("catalog", |m| {
        m["selector_catalogs"] = json!([{
            "path": "entries.json", "provider": "cpp_fixture.NativeBoundary",
            "module_prefix": "cpp_fixture.methods", "factory": "new",
            "members": {"number": {"function": "add", "prefix": "set_"}}
        }]);
        let selector = json!({"name": "selector", "ty": "String"});
        m["modules"][0]["functions"][0]["args"] = json!([selector]);
        function_mut(m, "add")["args"]
            .as_array_mut()
            .unwrap()
            .insert(1, selector);
    });
    let root = path.parent().unwrap();
    let expand = |entries: Value| -> Result<NativeBindingManifest, CppBindingError> {
        let mut manifest = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        fs::write(root.join("entries.json"), entries.to_string()).unwrap();
        selector_catalog::expand(&mut manifest, root)?;
        Ok(manifest)
    };
    let mut entry = json!({"name":"sample_op","members":[
        {"name":"offset","kind":"number","documentation":"An offset."}
    ]});
    let manifest = expand(json!([entry])).unwrap();
    let module = manifest.modules.last().unwrap();
    assert_eq!(module.module, "cpp_fixture.methods.SampleOp");
    let source = render_module_source(module);
    assert!(source.contains("import cpp_fixture.NativeBoundary."));
    assert!(source.contains("NativeBoundary.new(\"sample_op\")"));
    assert!(source.contains("set_offset(boundary: NativeBoundary, delta: Int)"));
    assert!(source.contains("NativeBoundary.add(boundary, \"offset\", delta)"));
    assert!(expand(json!([entry, entry])).is_err());
    entry["members"][0]["documentation"] = json!("*/ pub foo()");
    assert!(expand(json!([entry])).is_err());
    entry["members"][0]["documentation"] = json!("valid");
    entry["members"][0]["kind"] = json!("unknown");
    assert!(expand(json!([entry])).is_err());
}

#[test]
fn template_family_generates_matching_visitor_owner_and_terlan_selectors() {
    let path = write_fixture_variant("templates", |m| {
        m["modules"][0]["functions"][0]["args"] = json!([{"name":"selector", "ty":"String"}]);
    });
    let input: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut family = json!({
        "provider":"cpp_fixture.NativeBoundary", "module":"cpp_fixture.Specializations",
        "dispatch":"item", "functions":{"new":"make_"},
        "owned_base":{"name":"lib::Base","args":[]},
        "types":{"sample":{"name":"lib::Derived","args":["double"]}}
    });
    let expand = |families: Value| -> Result<_, CppBindingError> {
        let mut config = input.clone();
        config["template_families"] = families;
        let mut manifest: NativeBindingManifest = serde_json::from_value(config).unwrap();
        let header = template_family::expand(&mut manifest)?.unwrap();
        Ok((
            header,
            render_module_source(manifest.modules.last().unwrap()),
        ))
    };
    let (header, source) = expand(json!([family])).unwrap();
    assert!(header.contains("tag<lib::Derived<double>>"));
    assert!(header.contains("std::unique_ptr<lib::Base<>> make_item"));
    assert!(header.contains("std::has_virtual_destructor_v<lib::Base<>>"));
    assert!(source.contains("make_sample(): NativeBoundary"));
    assert!(source.contains("import cpp_fixture.NativeBoundary.new."));
    assert!(source.contains("new(\"sample\")"));
    assert!(expand(json!([family, family])).is_err());
    family["types"]["sample"]["name"] = json!("x> {}; //");
    assert!(expand(json!([family])).is_err());
}

#[test]
fn accessor_families_emit_checked_receiver_dispatch_and_matching_exports() {
    let path = write_fixture_variant("properties", |m| {
        function_mut(m, "value")["args"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"selector","ty":"String"}));
    });
    let input: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut family = json!({
        "provider":"cpp_fixture.NativeBoundary", "module":"cpp_fixture.Fields",
        "dispatch":"coordinates", "functions":{"value":"get_"},
        "accessors":{"second":{"method":"Point","index":1,
            "receivers":["lib::Position",{"name":"lib::PositionT","args":["float"]}]}}
    });
    let expand = |family: &Value| -> Result<_, CppBindingError> {
        let mut config = input.clone();
        config["template_families"] = json!([family]);
        let mut manifest: NativeBindingManifest = serde_json::from_value(config).unwrap();
        let header = template_family::expand(&mut manifest)?.unwrap();
        Ok((
            header,
            render_module_source(manifest.modules.last().unwrap()),
        ))
    };
    let (header, source) = expand(&family).unwrap();
    assert!(header.contains("std::decay_t<Object>, lib::PositionT<float>"));
    assert!(header.contains("object.Point(1)"));
    assert!(header.contains("!std::is_reference_v<Result>"));
    assert!(source.contains("get_second(boundary: NativeBoundary): Int"));
    assert!(source.contains("value(boundary, \"second\")"));
    family["types"] = json!({"other":"lib::Other"});
    assert!(expand(&family).is_err());
    family["types"] = json!({});
    family["accessors"]["second"]["method"] = json!("bad(); return x");
    assert!(expand(&family).is_err());
    family["accessors"]["second"]["method"] = json!("Point");
    family["arguments"] = json!(1);
    assert!(
        expand(&family).is_err(),
        "cannot mix a fixed index with runtime arguments"
    );
    family["accessors"]["second"]
        .as_object_mut()
        .unwrap()
        .remove("index");
    let (header, source) = expand(&family).unwrap();
    assert!(header.contains("object.Point(std::forward<Args>(args)...)"));
    assert!(header.contains("sizeof...(Args) == 1"));
    assert!(source.contains("Point(...)"));
    assert!(!source.contains("std::forward"));
    family["arguments"] = json!(0);
    assert!(expand(&family).is_err());
    family.as_object_mut().unwrap().remove("arguments");
    family["owned_base"] = json!("lib::Base");
    assert!(expand(&family).is_err());
}

#[test]
fn reserved_declaration_names_fail_before_writing_files() {
    for (kind, name) in [("function", "after"), ("argument", "case")] {
        let manifest = write_fixture_variant(&format!("keyword_{kind}"), |m| {
            let function = function_mut(m, "value");
            if kind == "function" {
                function["name"] = json!(name);
            } else {
                function["args"][0]["name"] = json!(name);
            }
        });
        let out = manifest.parent().unwrap().join("generated");
        let err = generate_cpp_bindings(&manifest, &out).unwrap_err();
        assert!(
            err.to_string()
                .contains(&format!("invalid Terlan {kind} name `{name}`")),
            "{err}"
        );
        assert!(!out.exists());
    }
}
