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
