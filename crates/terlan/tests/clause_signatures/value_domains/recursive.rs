//! Carry concrete domains across recursive collection and receiver boundaries.
use super::{caller_type, run_domains, run_with_modules, DOMAINS};

#[test]
fn nested_option_matches_preserve_recursive_list_receivers() {
    run_with_modules(
        &[
            (
                "Sample",
                r#"module provider.Sample.
pub struct Sample[T] { value: T, ready: Bool }.
pub sample[T](value: T, ready: Bool): Sample[T] -> Sample {value: value, ready: ready}.
pub (item: Sample[T]) valid(): Bool -> item.ready.
"#,
            ),
            (
                "Validate",
                r#"import std.core.Option.{Option, Some, None}.
import provider.Sample.{Sample}.
module provider.Validate.
next[T](values: List[Sample[T]]): Option[Sample[T]] -> case values { [head | _] -> Some(head); [] -> None }.
pub valid[T](values: List[Sample[T]], expected: T): Bool ->
    case values {
        [] -> true;
        [head | rest] -> head.valid() and head.value == expected
            and (case next(rest) {
                Some(item) -> item.valid() and valid(rest, expected);
                None -> true
            })
    }.
"#,
            ),
        ],
        "import provider.Sample.{sample}.\nimport provider.Validate.{valid}.\n",
        |_| {
            "let input = if { flag -> a; _ -> b };\n    let good = sample(input, true);\n    let bad = sample(input, false);\n    valid([good, good, good], input) and not valid([good, good, bad], input)".into()
        },
    );
}

fn declarations() -> String {
    "import std.vm.{Bytes, BitString}.\nimport std.core.{Option, Result}.\n".into()
}

#[test]
fn recursive_tagged_values_keep_their_payload_layouts() {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"type Chain{i} = Atom["empty"] | {{Atom["link"], {ty}, Chain{i}}}.
link{i}(value: {ty}): Chain{i} -> {{Atom["link"], value, Atom["empty"]}}.
type LinkView{i} = Chain{i}.
type LinkResult{i} = LinkView{i}.
view{i}(value: {ty}): LinkResult{i} -> link{i}(value).
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{ flag -> a; _ -> b }};
    let direct = case link{i}(input) {{
        {{Atom["link"], item, Atom["empty"]}} -> Domains.scalar{i}(item) and item == input;
        _ -> false
    }};
    let wrapped = view{i}(input);
    direct and wrapped == link{i}(input) and link{i}(input) == wrapped
        and case wrapped {{
        {{Atom["link"], item, Atom["empty"]}} -> Domains.scalar{i}(item) and item == input;
        _ -> false
    }}"#
        )
    });
}

#[test]
fn nested_recursive_union_lists_preserve_leaf_payloads() {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
type Tree{i} = Leaf{i} | List[Tree{i}].
wrap{i}(input: {ty}): Tree{i} -> [[Leaf{i} {{value: input}}]].
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{flag -> a; _ -> b}};
    case wrap{i}(input) {{
        [[Leaf{i} {{value: item}}]] -> Domains.scalar{i}(item) and item == input;
        _ -> false
    }}"#
        )
    });
}

#[test]
fn plain_record_patterns_supply_overloaded_arguments() {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
wrap{i}(input: {ty}): Leaf{i} -> Leaf{i} {{value: input}}.
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{flag -> a; _ -> b}};
    case wrap{i}(input) {{
        Leaf{i} {{value: item}} -> Domains.scalar{i}(item) and item == input;
        _ -> false
    }}"#
        )
    });
}

#[test]
fn fixed_open_fields_preserve_scalar_and_managed_payloads() {
    run_domains(
        r#"struct Slot { first: Term, second: Dynamic }.
store(first: Term, second: Dynamic): Slot -> Slot { first: first, second: second }.
same(a: Slot, b: Slot): Bool ->
    case {a, b} {
        {Slot {first: x, second: y}, Slot {first: u, second: v}} -> x == u and y == v;
        _ -> false
    }.
"#,
        |_| {
            r#"let input = if { flag -> a; _ -> b };
    let other = if { flag -> b; _ -> a };
    let value = store(input, other);
    same(value, store(input, other))
        and same(value, store(other, input)) == (input == other)
        and not same(value, store("never", Atom["sentinel"]))"#
                .into()
        },
    );
}

#[test]
fn guarded_recursive_prepend_preserves_record_fields() {
    run_domains(
        r#"import std.core.Result.{Result, Ok, Err}.
type Entry[T] = {payload: T, ready: Bool}.
read[T](value: T): Result[T, String] -> Ok(value).
group[T](items: List[T], acc: List[Entry[T]]): Result[List[Entry[T]], String] ->
    case items {
        [] -> Ok(acc);
        [item | rest] -> when { Ok(value) <- read(item) } else { Err(error) -> Err(error) };
            group(rest, [{payload: value, ready: true} | acc])
    }.
"#,
        |i| {
            format!(
                r#"let input = if {{ flag -> a; _ -> b }};
    case group([a, input], []) {{
        Ok([first, second]) -> first.ready and second.ready
            and Domains.scalar{i}(first.payload) and first.payload == input and second.payload == a;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn guarded_page_matches_keep_generic_list_elements() {
    run_domains(
        r#"import std.core.Result.{Result, Ok, Err}.
type Page[T] = {items: List[T], total: Int}.
page[T](a: T, b: T): Result[Page[T], String] -> Ok({items: [a, b], total: 2}).
"#,
        |i| {
            format!(
                r#"let input = if {{ flag -> a; _ -> b }};
    when {{ Ok(part) <- page(input, b); [first, second] <- part.items }} else {{ _ -> false }};
    Domains.scalar{i}(first) and part.total == 2 and first == input and second == b"#
            )
        },
    );
}

#[test]
fn recursive_list_cons_matches_preserve_tail_and_sibling_identity() {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
struct Marker{i} {{ value: {ty} }}.
type Tree{i} = Marker{i} | Leaf{i} | List[Tree{i}].
pair{i}(input: {ty}): Tree{i} -> [Leaf{i} {{value: input}}, Marker{i} {{value: input}}].
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{flag -> a; _ -> b}};
    case pair{i}(input) {{
        [Marker{i} {{value: _}} | _] -> false;
        [Leaf{i} {{value: first}} | tail] ->
            case tail {{
                [Marker{i} {{value: last}}] -> Domains.scalar{i}(first) and first == input and last == first;
                _ -> false
            }};
        _ -> false
    }}"#
        )
    });
}

#[test]
fn recursive_payloads_keep_types_when_passed_back_to_a_function() {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
type Tree{i} = Leaf{i} | List[Tree{i}].
wrap{i}(input: {ty}): Tree{i} -> [[Leaf{i} {{value: input}}]].
find{i}(tree: Tree{i}, expected: {ty}): Bool ->
    case tree {{
        [child] -> find{i}(child, expected);
        Leaf{i} {{value: item}} -> Domains.scalar{i}(item) and item == expected;
        _ -> false
    }}.
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{flag -> a; _ -> b}};
    find{i}(wrap{i}(input), input)"#
        )
    });
}

#[test]
fn nested_record_payloads_cannot_cross_nominal_owners() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = format!(
        "import provider.Domains.\n{}struct Left[T] {{ value: T }}.\nstruct Right[T] {{ value: T }}.\n",
        declarations()
    );
    let mut lines = Vec::new();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: Left[{ty}] }}.
type Tree{i} = Leaf{i} | List[Tree{i}].
accept{i}(item: Right[{ty}]): Bool -> true.
"#
        ));
        lines.push(source.lines().count() + 1);
        source.push_str(&format!(
            "wrong{i}(tree: Tree{i}): Bool -> case tree {{ [[Leaf{i} {{value: item}}]] -> accept{i}(item); _ -> false }}.\n"
        ));
    }
    source.push_str("Unit.\n");
    super::fs::write(root.join("WrongOwner.terls"), &source).unwrap();
    let error = super::run(root, &["check", "WrongOwner.terls"], false);
    assert!(!error.contains("native_ir."), "{error}");
    assert_eq!(
        error.matches("error[type_mismatch]").count(),
        DOMAINS.len(),
        "{error}"
    );
    for line in lines {
        assert!(
            error.contains(&format!("WrongOwner.terls:{line}:")),
            "{error}"
        );
    }
}

fn residual_leaves(park: &str) {
    let mut source = declarations();
    source.push_str("import std.vm.Process.\n");
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
type Tree{i} = Leaf{i} | List[Tree{i}].
leaf{i}(value: {ty}): Leaf{i} -> Leaf{i} {{value: value}}.
select{i}(tree: Tree{i}, fallback: Leaf{i}): Leaf{i} ->
    case tree {{
        [] -> fallback;
        [_ | _] -> fallback;
        item -> {park}item
    }}.
"#
        ));
    }
    run_domains(&source, |i| {
        format!(
            r#"let input = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let value = leaf{i}(input);
    let fallback = leaf{i}(other);
    let found = select{i}(value, fallback);
    Domains.scalar{i}(found.value) and found.value == input
        and select{i}([], fallback) == fallback and select{i}([value], fallback) == fallback"#
        )
    });
}

#[test]
fn exhaustive_list_patterns_preserve_the_remaining_record() {
    residual_leaves("");
}

#[test]
fn exhaustive_list_patterns_preserve_the_remaining_record_across_yield() {
    residual_leaves("let _parked = Process.yield_now(); ");
}

#[test]
fn recursive_option_patterns_retain_present_and_absent_values() {
    run_domains(
        r#"import std.core.Option.{Option, Some, None}.
descend[T](items: List[T], next: Option[T]): Bool ->
    case items {
        [] -> true;
        [_ | rest] -> case rest {
            [] -> true;
            [head | _] -> case next {
                None -> false;
                Some(value) -> value == head and descend(rest, Some(value))
            }
        }
    }.
"#,
        |_| {
            r#"let chosen = if {flag -> a; _ -> b};
    let values = [b, chosen, chosen];
    descend(values, Some(chosen)) and not descend(values, None) and descend([a], None)"#
                .into()
        },
    );
}

#[test]
fn guarded_recursive_results_keep_both_payloads_distinct_from_none() {
    run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option, None}.
import std.core.Result.{Result, Ok, Err}.
lookup[T](n: Int, item: T): Result[T, T] ->
    if { n < 0 -> Err(item); n == 0 -> Ok(item); _ -> lookup(n - 1, item) }.
"#,
        |i| {
            format!(
                r#"let value = if {{flag -> a; _ -> b}};
    verify{i}(value, 2) and verify{i}(value, -1) and verify{i}(value, 3).
verify{i}(input: {ty}, n: Int): Bool ->
    let status = when {{ true <- n != 3 }} else {{ _ -> None }};
        lookup(n, input);
    case status {{
        Ok(result) -> n == 2 and Domains.scalar{i}(result) and result == input;
        Err(reason) -> n == -1 and Domains.scalar{i}(reason) and reason == input;
        None -> n == 3
    }}"#,
                ty = caller_type(i)
            )
        },
    );
}

#[test]
fn range_generators_preserve_transformed_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let value = if {{flag -> a; _ -> b}};
    let output = [if {{index == 2 -> b; _ -> value}} | index <- 1 .. 3];
    Domains.items{i}(output) and output == [value, b, value]"#
        )
    });
}

#[test]
fn grouped_failure_receivers_retain_the_matching_payload() {
    run_domains(
        r#"import std.core.Option.{None, Option, Some}.
import std.core.Result.{Err, Ok, Result}.
type Failure[T] = {Atom["input"], T} | {Atom["missing"], Int}.
(failure: Failure[T]) stage[T](expected: T): Int ->
    case failure {
        {Atom["input"], value} -> if {value == expected -> 2; _ -> 0};
        {Atom["missing"], code} -> code
    }.
find[T](n: Int, item: T): Option[T] -> if {n == 0 -> None; _ -> Some(item)}.
read[T](n: Int, item: T): Result[T, Failure[T]] ->
    if {n == 1 -> Err({Atom["input"], item}); n == 2 -> Err({Atom["missing"], 3}); _ -> Ok(item)}.
select[T](n: Int, item: T): Int ->
    when { Some(id) <- find(n, item); Ok(value) <- read(n, id) }
        else { Err(reason) -> reason.stage(item); _ -> 1 };
    if {value == item -> 4; _ -> 0}.
"#,
        |_| {
            r#"let value = if {flag -> a; _ -> b};
    select(0, value) == 1 and select(1, value) == 2
        and select(2, value) == 3 and select(3, value) == 4"#
                .into()
        },
    );
}

fn handler_chain(build: &str, advance: &str) {
    run_with_modules(
        &[(
            "Chain",
            &format!(
                r#"module provider.Chain.
import std.collections.List.
import std.vm.Process.
pub walk[T](handlers: List[(T, (T) -> T) -> T], entry: T): T ->
    when {{ [handle | rest] <- handlers }} else {{ _ -> entry }};
    handle(entry, (record: T) -> walk(rest, record)).
pub chain[T](flag: Bool, first: T, last: T): T ->
    let advance = ((value: T, next: (T) -> T) -> {advance});
    let stop = ((value: T, _next: (T) -> T) -> value);
    {build}.
"#
            ),
        )],
        "import provider.Chain.\n",
        |i| {
            format!(
                r#"let answer = Chain.chain(flag, a, b);
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn recursive_handler_chain_stops_before_the_next_callback() {
    handler_chain(
        "if {flag -> walk([stop, advance], first); _ -> walk([advance, stop], first)}",
        "next(last)",
    );
}

#[test]
fn recursive_handler_chain_resumes_after_a_suspension() {
    handler_chain(
        "if {flag -> walk([stop, advance], first); _ -> walk([advance, stop], first)}",
        "let _p = Process.yield_now(); next(last)",
    );
}

#[test]
fn recursive_handler_chain_terminates_on_an_empty_tail() {
    handler_chain(
        "if {flag -> walk([], first); _ -> walk([advance, advance], first)}",
        "next(last)",
    );
}

/// Every suspended frame must retain its own value until the recursive
/// call returns. Distinct indices expose frame reuse even for Unit.
fn non_tail_recursive(prefix: &str, suffix: &str, store: &str, pattern: &str) {
    run_with_modules(
        &[(
            "Frames",
            &format!(
                r#"module provider.Frames.
import std.collections.List.
import std.vm.Process.
import std.core.Option.{{Option, Some, None}}.
import std.core.Result.{{Result, Ok, Err}}.
pub walk[T](n: Int, left: T, right: T): List[{{Int, {store}}}] ->
    if {{
        n == 0 -> [];
        _ ->
            let current = {prefix};
            let rest = walk(n - 1, right, left);
            let restored = {suffix};
            [{{n, restored}} | rest]
    }}.
"#
            ),
        )],
        "import provider.Frames.\nimport std.core.Option.{Some}.\nimport std.core.Result.{Ok}.\n",
        |i| {
            let item = |name| pattern.replace('$', name);
            format!(
                r#"let first = if {{flag -> a; _ -> b}};
    let last = if {{flag -> b; _ -> a}};
    case Frames.walk(3, first, last) {{
        [{{3, {}}}, {{2, {}}}, {{1, {}}}] ->
            Domains.scalar{i}(x) and Domains.scalar{i}(y) and Domains.scalar{i}(z)
                and x == first and y == last and z == first;
        _ -> false
    }}"#,
                item("x"),
                item("y"),
                item("z")
            )
        },
    );
}

#[test]
fn non_tail_recursive_calls_preserve_each_suspended_frame() {
    non_tail_recursive("let _p = Process.yield_now(); left", "current", "T", "$");
}

#[test]
fn non_tail_recursive_calls_resume_again_during_unwinding() {
    non_tail_recursive("left", "let _p = Process.yield_now(); current", "T", "$");
}

#[test]
fn non_tail_recursive_calls_preserve_nested_variants_on_both_sides() {
    non_tail_recursive(
        "let _p = Process.yield_now(); Some(left)",
        "let _q = Process.yield_now(); Ok(current)",
        "Result[Option[T], Int]",
        "Ok(Some($))",
    );
}

/// A single local can feed both a concrete call and a union parameter.
/// Only the union argument should acquire a discriminant in either order.
fn shared_local(recursive: bool, reversed: bool) {
    let mut source = declarations();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        let (alternative, wrapped, comparison) = if recursive {
            (
                format!("List[Tree{i}]"),
                "[[leaf]]",
                "case tree { [[item]] -> item == expected; _ -> false }",
            )
        } else {
            ("String".to_owned(), "leaf", "tree == expected")
        };
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty} }}.
type Tree{i} = Leaf{i} | {alternative}.
wrap{i}(leaf: Leaf{i}): Tree{i} -> {wrapped}.
read{i}(tree: Tree{i}, expected: Tree{i}): Bool ->
    let _yielded = Process.yield_now();
    {comparison}.
reverse{i}(expected: Tree{i}, tree: Tree{i}): Bool -> read{i}(tree, expected).
"#
        ));
    }
    run_domains(&("import std.vm.Process.\n".to_owned() + &source), |i| {
        let call = if reversed {
            format!("reverse{i}(leaf, wrap{i}(leaf))")
        } else {
            format!("read{i}(wrap{i}(leaf), leaf)")
        };
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let leaf = Leaf{i} {{value: chosen}};
    Domains.scalar{i}(chosen) and {call}"#
        )
    });
}

#[test]
fn nested_call_and_recursive_union_reuse_one_record() {
    shared_local(true, false);
}

#[test]
fn recursive_union_and_nested_call_reuse_one_record() {
    shared_local(true, true);
}

#[test]
fn nested_call_and_closed_union_reuse_one_record() {
    shared_local(false, false);
}

#[test]
fn closed_union_and_nested_call_reuse_one_record() {
    shared_local(false, true);
}

/// A recursive list element is another union value. Equality must widen
/// the other operand even when a nested pattern supplied the only witness.
fn recursive_member_comparison(pattern: &str, wrapped: &str, reverse: bool) {
    let mut source = declarations();
    let (left, right) = if reverse {
        ("expected", "item")
    } else {
        ("item", "expected")
    };
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            r#"struct Leaf{i} {{ value: {ty}, present: Bool }}.
type Tree{i} = Leaf{i} | List[Tree{i}].
wrap{i}(leaf: Leaf{i}): Tree{i} -> {wrapped}.
read{i}(tree: Tree{i}, expected: Leaf{i}, same: Bool): Bool ->
    let _yielded = Process.yield_now();
    case tree {{
        {pattern} -> ({left} == {right}) == same and ({left} != {right}) != same;
        _ -> false
    }}.
"#
        ));
    }
    run_domains(&("import std.vm.Process.\n".to_owned() + &source), |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let leaf = Leaf{i} {{value: chosen, present: true}};
    let other = Leaf{i} {{value: chosen, present: false}};
    let tree = wrap{i}(leaf);
    Domains.scalar{i}(chosen) and read{i}(tree, leaf, true) and read{i}(tree, other, false)"#
        )
    });
}

#[test]
fn recursive_member_comparison_uses_one_list_projection() {
    recursive_member_comparison("[item]", "[leaf]", false);
}

#[test]
fn recursive_member_comparison_uses_cons_projection_in_reverse() {
    recursive_member_comparison("[item | _]", "[leaf]", true);
}

#[test]
fn recursive_member_comparison_descends_nested_lists() {
    recursive_member_comparison("[[item]]", "[[leaf]]", false);
}

#[test]
fn recursive_member_comparison_descends_nested_lists_in_reverse() {
    recursive_member_comparison("[[item]]", "[[leaf]]", true);
}
