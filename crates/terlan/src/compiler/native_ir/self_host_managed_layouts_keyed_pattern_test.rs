use super::super::self_host_pattern_ir::PatternNode;
use super::*;

fn binding(name: &str) -> PatternNode {
    PatternNode {
        kind: "binding-pattern".into(),
        text: name.into(),
        children: Vec::new(),
    }
}

fn keyed(field: &str, value: PatternNode) -> PatternNode {
    PatternNode {
        kind: "keyed-container-pattern".into(),
        text: "{}".into(),
        children: vec![PatternNode {
            kind: "keyed-pattern-fields".into(),
            text: String::new(),
            children: vec![PatternNode {
                kind: "keyed-pattern-field".into(),
                text: field.into(),
                children: vec![value],
            }],
        }],
    }
}

#[test]
fn string_keyed_map_pattern_lowers_predicate_and_binding_projection() {
    let pattern = keyed("count", binding("value"));
    let source = parse_type("Map[String, Int]").expect("map type");

    validate_pattern_shape(&pattern, &source, "Map[String, Int]", None)
        .expect("keyed pattern shape");
    pattern_predicate(
        &pattern,
        NativeExpr::Int(0),
        &source,
        "Map[String, Int]",
        None,
    )
    .expect("keyed pattern predicate");
    project_pattern_binding_path(
        &pattern,
        &source,
        "Map[String, Int]",
        NativeExpr::Int(0),
        &[0, 0, 0],
        None,
    )
    .expect("keyed pattern binding projection");
}

#[test]
fn keyed_map_pattern_rejects_non_string_keys() {
    let pattern = keyed("count", binding("value"));
    let source = parse_type("Map[Int, Int]").expect("map type");

    let error = validate_pattern_shape(&pattern, &source, "Map[Int, Int]", None)
        .expect_err("non-string keyed pattern");

    assert!(error.contains("String-keyed Map"), "{error}");
}

#[test]
fn keyed_map_pattern_rejects_malformed_field_shape() {
    let mut pattern = keyed("count", binding("value"));
    pattern.children[0].children[0].children.clear();
    let source = parse_type("Map[String, Int]").expect("map type");

    let error = validate_pattern_shape(&pattern, &source, "Map[String, Int]", None)
        .expect_err("malformed keyed field");

    assert!(
        error.contains("requires one named value pattern"),
        "{error}"
    );
}

#[test]
fn text_operations_require_the_same_standard_owner_and_arity() {
    let capture = PatternNode {
        kind: "string-capture-pattern".into(),
        text: String::new(),
        children: vec![PatternNode {
            kind: "string-capture-segment".into(),
            text: "text".into(),
            children: Vec::new(),
        }],
    };
    let pattern = keyed("label", binding("value"));
    let mut unexpected = Vec::new();
    for key in [
        "String",
        "std.core.String",
        "std.core.String.String",
        "user.String",
        "user.String.String",
        "String[Int]",
        "std.core.String[Bool]",
        "Int",
        "Float",
        "Bool",
        "Atom",
        "Unit",
        "Bytes",
        "Binary",
        "BitString",
        "sample.Row",
        "sample.Ticket[String]",
        "(String, Int)",
        "Option[String]",
        "Result[String, Bool]",
        "List[String]",
        "Set[Atom]",
        "Map[String, String]",
    ] {
        let expected = matches!(key, "String" | "std.core.String" | "std.core.String.String");
        let key_type = parse_type(key).unwrap();
        let map = format!("Map[{key}, Bool]");
        let owner = native_type(&map).unwrap().expect("closed map type");
        let get = IrInstruction {
            opcode: "get-map-elements".into(),
            result: Some("value".into()),
            operands: vec!["label".into(), "map".into()],
            operand_types: vec![None, Some(map.clone())],
            type_name: "Bool".into(),
            continuation_ordinal: None,
            try_region: None,
        };
        let outcomes = [
            validate_pattern_shape(&capture, &key_type, key, None).is_ok(),
            validate_pattern_shape(&pattern, &parse_type(&map).unwrap(), &map, None).is_ok(),
            map_field_expr(&get, NativeExpr::Param(0), owner, NativeType::Bool).is_ok(),
        ];
        if outcomes != [expected; 3] {
            unexpected.push((key, outcomes));
        }
        if expected {
            assert_eq!(
                native_type_of(&key_type).unwrap(),
                Some(NativeType::StringRef),
                "{key}"
            );
            assert!(map_field_expr(
                &get,
                NativeExpr::Param(0),
                NativeType::StringRef,
                NativeType::Bool
            )
            .is_err());
        }
    }
    assert!(unexpected.is_empty(), "{unexpected:?}");
}
