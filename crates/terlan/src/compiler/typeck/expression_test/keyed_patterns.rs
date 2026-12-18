use super::*;

fn map_source(key: &str, value: &str, result: &str, arms: &str) -> String {
    format!(
        "module sample.Keyed. import std.collections.Map.
        pub take(input: Map[{key}, {value}]): {result} -> case input {{ {arms} }}."
    )
}

#[test]
fn keyed_patterns_use_the_checked_key_and_value_types() {
    for (key, value, result, arms) in [
        (
            "String",
            "Int",
            "String",
            r#"{score: found} -> found; _ -> """#,
        ),
        ("String", "String", "Int", "{score: 1} -> 1; _ -> 0"),
        ("Int", "Int", "Int", "{score: found} -> found; _ -> 0"),
        ("Bool", "Int", "Int", "{score: found} -> found; _ -> 0"),
        (
            "String",
            "List[Int]",
            "String",
            r#"{score: [head | _]} -> head; _ -> """#,
        ),
    ] {
        let source = map_source(key, value, result, arms);
        assert!(
            !check_syntax_output(&source).is_empty(),
            "unchecked projection {source}"
        );
    }
}

#[test]
fn keyed_patterns_preserve_generic_values_through_aliases() {
    let source = "module sample.Alias. import std.collections.Map.
        pub type Rows[T] = Map[String, T].
        pub take[T](input: Rows[T], fallback: T): T ->
            case input { {score: found} -> found; _ -> fallback }.";
    let errors = check_syntax_output(source);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn required_keys_cannot_exhaust_a_collection() {
    for arms in [
        "{score: found} -> found",
        "{score: found} -> found; _ where false -> 0",
    ] {
        let source = map_source("String", "Int", "Int", arms);
        let errors = check_syntax_output(&source);
        assert!(
            errors.iter().any(|e| e.message.contains("non-exhaustive")),
            "{errors:?}"
        );
    }
}

#[test]
fn nominal_types_do_not_gain_storage_fields_from_a_pattern() {
    for source in [
        "module sample.Opaque. pub opaque type Handle. pub read(item: Handle): Int -> case item { Handle {raw: n} -> n; _ -> 0 }.",
        "module sample.UserMap. pub struct Map { name: String }. pub read(item: Map): Int -> case item { {raw: n} -> n; _ -> 0 }.",
        "module sample.GenericMap. pub struct Map[K, V] { name: K, value: V }. pub read(item: Map[String, Int]): Int -> case item { {raw: n} -> n; _ -> 0 }.",
    ] {
        assert!(!check_syntax_output(source).is_empty(), "accepted {source}");
    }
}

#[test]
fn unrelated_imported_map_cannot_supply_keyed_fields() {
    let errors = check_syntax_output_with_interface(
        "module sample.User. import another.Types.{Map}. pub read(item: Map[String, Int]): Int -> case item { {raw: n} -> n; _ -> 0 }.",
        "module another.Types. pub opaque type Map[K, V].",
    );
    assert!(!errors.is_empty());
}

#[test]
fn keyed_literals_refine_only_the_field_values_they_cover() {
    for (ty, arms) in [
        ("Int", "{score: 1} -> 1"),
        (
            "Bool",
            "{score: true} -> 1; {score: false} where false -> 2",
        ),
        ("{active: Bool}", "{score: {active: true}} -> 1"),
    ] {
        let source = format!(
            "module sample.Restricted. pub read(item: {{score: {ty}}}): Int -> case item {{ {arms} }}."
        );
        let errors = check_syntax_output(&source);
        assert!(
            errors.iter().any(|e| e.message.contains("non-exhaustive")),
            "{source}: {errors:?}"
        );
    }
    let valid = "module sample.Partition.
        pub read(item: {score: {active: Bool}}): Int -> case item {
            {score: {active: true}} -> 1; {score: {active: false}} -> 2
        }.";
    let errors = check_syntax_output(valid);
    assert!(errors.is_empty(), "{errors:?}");
}
