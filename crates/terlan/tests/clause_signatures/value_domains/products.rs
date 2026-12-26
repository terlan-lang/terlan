//! Preserve element contracts when joining lists and unpacking nominal products.
use super::{caller_type, fs, run, run_domains, run_with_modules, write_provider, DOMAINS};

#[test]
fn nested_prepend_arguments_preserve_value_domains() {
    run_domains(
        r#"accept[T](xs: List[T]): List[T] -> xs.
extend[T](a: T, b: T, rest: List[T]): List[T] -> accept([a | [b | rest]]).
"#,
        |i| {
            format!(
                r#"let tail = if {{flag -> [b]; _ -> []}};
    let values = extend(a, b, tail);
    Domains.items{i}(values) and values == (if {{flag -> [a, b, b]; _ -> [a, b]}})"#
            )
        },
    );
}

#[test]
fn prepended_pairs_preserve_value_domains() {
    run_domains(
        r#"extend[T](a: T, b: T, rest: List[{T, T}]): List[{T, T}] ->
    [{a, b} | [{b, a} | rest]].
"#,
        |i| {
            format!(
                r#"let tail = if {{flag -> [{{a, b}}]; _ -> []}};
    let values = extend(a, b, tail);
    case values {{
        [{{first, _}}, {{second, _}} | rest] -> Domains.scalar{i}(first)
            and Domains.scalar{i}(second) and first == a and second == b and rest == tail;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn joined_pair_histories_preserve_value_domains() {
    run_domains(
        r#"recent[T](value: T, added: Bool, prior: List[{Bool, T}]): T ->
    let history = if {added -> [{false, value} | prior]; _ -> prior};
    when { [entry | _] <- history } else { _ -> value };
    let {_, item} = entry;
    item.
"#,
        |i| {
            format!(
                r#"let answer = recent(a, flag, [{{true, b}}]);
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn optional_tuple_joins_preserve_value_domains() {
    run_domains(
        r#"import std.core.Option.{Some, None, Option}.
roll[T](flag: Bool, a: T, b: T, prior: List[List[T]]): Option[List[List[T]]] ->
    when {
        Some({start, keep}) <- if {flag -> Some({[], prior}); _ -> Some({[a], []})}
    } else { _ -> None };
    Some([start | [[b] | keep.reverse()]]).
"#,
        |i| {
            format!(
                r#"let answer = roll(flag, a, b, [[a], [b]]);
    case answer {{
        Some([first, second | rest]) -> Domains.items{i}(first) and Domains.items{i}(second)
            and first == (if {{flag -> []; _ -> [a]}}) and second == [b]
            and rest == (if {{flag -> [[b], [a]]; _ -> []}});
        _ -> false
    }}"#
            )
        },
    );
}

const PAIRS: (&str, &str) = (
    "Pairs",
    r#"module provider.Pairs.
pub opaque type Pair[T] = {Bool, T}.
pub wrap[T](flag: Bool, item: T): Pair[T] -> Pair({flag, item}).
pub (pair: Pair[T]) read(): T -> let {_, item} = pair; item.
"#,
);

#[test]
fn imported_product_receivers_preserve_value_domains() {
    run_with_modules(&[PAIRS], "import provider.Pairs.\n", |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let pair = Pairs.wrap(flag, selected);
    let answer = pair.read();
    Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn local_opaque_destructuring_preserves_value_domains() {
    run_domains(
        r#"opaque type Pair[T] = {Bool, T}.
opaque type Bundle[T] = {Pair[T], T}.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let paired = Pair({{flag, selected}});
    let bundle = Bundle({{paired, b}});
    let {{{{seen, answer}}, other}} = bundle;
    Domains.scalar{i}(answer) and answer == selected and seen == flag and other == b"#
            )
        },
    );
}

#[test]
fn nested_opaque_patterns_preserve_value_domains() {
    run_domains(
        r#"opaque type Pair[T] = {Bool, T}.
opaque type Bundle[T] = {Pair[T], T}.
read[T](value: Bundle[T]): T ->
    let {{flag, first}, other} = value;
    if {flag -> first; _ -> other}.
"#,
        |i| {
            format!(
                r#"let answer = read(Bundle({{Pair({{flag, a}}), b}}));
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn imported_opaque_products_reject_external_destructuring() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(root.join("src/provider/Pairs.terl"), PAIRS.1).unwrap();
    let mut source = String::from(
        r#"import provider.Pairs.
import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.Option.
import std.core.Result.Result.
"#,
    );
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            "leak{i}(p: Pairs.Pair[{ty}]): {ty} -> let {{_, value}} = p; value.\n"
        ));
    }
    fs::write(root.join("Leak.terls"), source + "Unit.\n").unwrap();
    let error = run(root, &["check", "Leak.terls"], false);
    assert_eq!(
        error.matches("tuple pattern").count(),
        DOMAINS.len(),
        "{error}"
    );
}

#[test]
fn private_opaque_products_remain_local_through_core_and_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let provider = "src/provider/PrivateBoxes.terl";
    fs::write(
        root.join(provider),
        r#"module provider.PrivateBoxes.
opaque type Hidden[T] = {Bool, T}.
pub opaque type Visible[T] = {Bool, T}.
pub choose[T](flag: Bool, first: T, second: T): T ->
    let value = Hidden({flag, first});
    let {selected, item} = value;
    if {selected -> item; _ -> second}.
"#,
    )
    .unwrap();
    let core = run(root, &["emit-core", provider], true);
    let report: serde_json::Value = serde_json::from_str(&core).unwrap();
    let types = report["core"]["types"].as_array().unwrap();
    let exports = report["core"]["exports"].as_array().unwrap();
    for (name, visibility, exported) in [
        ("Hidden", "PrivateOpaque", false),
        ("Visible", "Opaque", true),
    ] {
        let decl = types.iter().find(|ty| ty["name"] == name).unwrap();
        assert_eq!(decl["visibility"], visibility);
        assert_eq!(decl["params"], serde_json::json!(["T"]));
        assert_eq!(exports.iter().any(|entry| entry["name"] == name), exported);
    }
    fs::write(
        root.join("Leak.terls"),
        "import provider.PrivateBoxes.{Hidden}.\nimport std.core.Unit.\nUnit.\n",
    )
    .unwrap();
    let diagnostic = run(root, &["check", "Leak.terls"], false);
    assert!(
        diagnostic.contains("provider.PrivateBoxes.Hidden is private"),
        "{diagnostic}"
    );

    let mut source = String::from(
        "import provider.PrivateBoxes.\nimport provider.Domains.\nimport std.core.Unit.\n",
    );
    for i in 0..DOMAINS.len() {
        source.push_str(&format!(
            r#"check{i}(flag: Bool): Bool ->
    let first = Domains.left{i}();
    let second = Domains.right{i}();
    let answer = PrivateBoxes.choose(flag, first, second);
    Domains.scalar{i}(answer) and answer == (if {{flag -> first; _ -> second}}).
"#
        ));
    }
    for i in 0..DOMAINS.len() {
        source.push_str(&format!(
            "assert(check{i}(true)); assert(check{i}(false));\n"
        ));
    }
    fs::write(root.join("Caller.terls"), source + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Caller.terls"], true);
    }
}

#[test]
fn literal_siblings_preserve_generic_product_domains_in_both_orders() {
    run_domains(
        r#"take_right[T](pair: {Int, T}): T -> let {_, value} = pair; value.
take_left[T](pair: {T, Int}): T -> let {value, _} = pair; value.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let right = take_right({{0, chosen}});
    let left = take_left({{chosen, 1}});
    Domains.scalar{i}(right) and Domains.scalar{i}(left)
        and right == chosen and left == chosen"#
            )
        },
    );
}

#[test]
fn local_tuples_preserve_the_layout_and_contents_of_list_fields() {
    run_domains("import std.vm.Process.\n", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let left = [chosen];
    let right = [b];
    let snapshot = {{left, right}};
    let _yielded = Process.yield_now();
    let _added = left.push(a);
    Domains.items{i}(left) and left == [chosen, a]
        and snapshot == {{[chosen], [b]}} and {{[chosen], [b]}} == snapshot"#
        )
    });
}

#[test]
fn local_tuples_preserve_list_layouts_in_eager_comparisons() {
    run_domains("", |_| {
        r#"let left = [a];
    let right = [b];
    let snapshot = {left, right};
    snapshot == {[a], [b]} and {[a], [b]} == snapshot"#
            .to_string()
    });
}
