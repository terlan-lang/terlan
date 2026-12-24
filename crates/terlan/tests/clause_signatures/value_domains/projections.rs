//! Preserve source identities when a receiver exposes part of its input.
use super::run_domains;

fn optional(expression: &str) {
    run_domains(
        "import std.core.Option.{Some}.\nimport std.collections.Map.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    case {expression} {{
        Some(item) -> Domains.scalar{i}(item) and item == chosen;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn list_first_preserves_value_domains() {
    optional("[chosen].first()");
}

#[test]
fn list_rest_preserves_value_domains() {
    run_domains("import std.core.Option.{Some}.\n", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    case [a,chosen].rest() {{
        Some(items) -> Domains.items{i}(items) and items == [chosen];
        _ -> false
    }}"#
        )
    });
}

#[test]
fn map_lookup_preserves_value_domains() {
    optional("Map({1, chosen}).get(1)");
}

#[test]
fn map_take_preserves_value_domains() {
    run_domains(
        "import std.core.Option.{Some}.\nimport std.collections.Map.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let original = Map({{1, chosen}});
    case original.take(1) {{
        {{Some(item), rest}} -> Domains.scalar{i}(item) and item == chosen
            and rest.is_empty() and original.contains_key(1);
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn list_writes_preserve_element_layouts_and_snapshots() {
    run_domains("", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let values = [a];
    let before = values;
    let done = values.push(chosen);
    done == Unit and Domains.items{i}(values) and values == [a,chosen] and before == [a]"#
        )
    });
}

#[test]
fn map_writes_preserve_payloads_across_value_domains() {
    run_domains(
        "import std.core.Option.{Some}.\nimport std.collections.Map.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let values = Map({{1, a}});
    let before = values;
    let done = values.put(2, chosen);
    case values.get(2) {{
        Some(item) -> Domains.scalar{i}(item) and item == chosen
            and done == Unit and not before.contains_key(2);
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn map_key_writes_and_lookups_agree_across_value_domains() {
    run_domains(
        "import std.core.Option.{Some}.\nimport std.collections.Map.\n",
        |_| {
            String::from(
                r#"let chosen = if {flag -> a; _ -> b};
    let values = Map({a, "left"});
    let done = values.put(chosen, "new");
    let found = values.get(chosen);
    let known = values.contains_key(chosen);
    let removed = values.remove(chosen);
    case found {
        Some(item) -> item == "new" and done == Unit and removed == Unit
            and known and not values.contains_key(chosen);
        _ -> false
    }"#,
            )
        },
    );
}

#[test]
fn set_writes_and_lookups_agree_across_value_domains() {
    run_domains("import std.collections.Set.\n", |_| {
        String::from(
            r#"let chosen = if {flag -> a; _ -> b};
    let values = Set(a);
    let done = values.add(chosen);
    let inserted = values;
    let removed = values.remove(chosen);
    done == Unit and removed == Unit and inserted.contains(chosen)
        and inserted.contains(a) and not values.contains(chosen)"#,
        )
    });
}
