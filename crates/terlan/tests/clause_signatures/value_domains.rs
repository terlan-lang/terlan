//! Exercise the same dispatch boundaries for primitive and user-defined values.
use super::{fs, provider_project, run};

// Never has no runtime value. Its observable empty list still carries
// element evidence through the provider's return signature.
const DOMAINS: [(&str, &str, &str, &str); 20] = [
    ("Int", "String", "-7", "31"),
    ("Float", "Bool", "1.5", "2.75"),
    ("Bool", "String", "true", "false"),
    ("String", "Int", "\"left\"", "\"right\""),
    ("Binary", "Int", "\"a\"", "\"z\""),
    ("Atom", "Int", "Atom[\"on\"]", "Atom[\"off\"]"),
    ("Unit", "Int", "Unit", "Unit"),
    ("Number", "String", "1", "3.25"),
    ("Term", "Bool", "\"term\"", "9"),
    ("Dynamic", "Bool", "\"open\"", "2.5"),
    ("List[Never]", "String", "[]", "[]"),
    (
        "Bytes",
        "String",
        "Bytes.from_utf8(\"x\")",
        "Bytes.from_utf8(\"y\")",
    ),
    (
        "BitString",
        "String",
        "BitString.from_bytes(Bytes.from_utf8(\"x\"), 4)",
        "BitString.from_bytes(Bytes.from_utf8(\"y\"), 6)",
    ),
    (
        "Row",
        "Other",
        "Row {label: \"one\"}",
        "Row {label: \"two\"}",
    ),
    (
        "Ticket[Row]",
        "Ticket[Other]",
        "Ticket(\"one\")",
        "Ticket(\"two\")",
    ),
    ("Signal", "Bool", "Atom[\"red\"]", "Atom[\"green\"]"),
    (
        "{Bool, String}",
        "{Bool, Int}",
        "{true, \"a\"}",
        "{false, \"b\"}",
    ),
    (
        "{label: String}",
        "{label: Bool}",
        "{label: \"a\"}",
        "{label: \"b\"}",
    ),
    ("Option[String]", "Option[Int]", "Some(\"a\")", "None"),
    (
        "Result[Bool, String]",
        "Result[Int, String]",
        "Ok(true)",
        "Err(\"bad\")",
    ),
];

fn write_provider(root: &std::path::Path) {
    write_domains(root, true);
}

fn write_domains(root: &std::path::Path, overloaded: bool) {
    let src = provider_project(root);
    let mut provider = String::from(
        r#"import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
module provider.Domains.
pub struct Row { label: String }.
pub struct Other { label: String }.
pub opaque type Ticket[T] = String.
pub type Signal = Atom["red"] | Atom["green"].
"#,
    );
    if overloaded {
        provider.push_str(
            r#"pub reject(v: {String, Float, Bool}): Bool -> true.
pub reject(v: {Int, Float, Bool}): Bool -> true.
"#,
        );
    }
    for (index, (ty, other, left, right)) in DOMAINS.into_iter().enumerate() {
        provider.push_str(&format!(
            r#"
pub left{index}(): {ty} -> {left}.
pub right{index}(): {ty} -> {right}.
"#
        ));
        if !overloaded {
            continue;
        }
        provider.push_str(&format!(
            r#"pub scalar{index}(v: {ty}): Bool -> true.
pub scalar{index}(v: {other}): Bool -> false.
pub items{index}(v: List[{other}]): Bool -> false.
pub items{index}(v: List[{ty}]): Bool -> true.
pub fixed{index}(v: Array[2, {ty}]): Bool -> true.
pub fixed{index}(v: Array[2, {other}]): Bool -> false.
pub protect{index}(value: {ty}): Bool ->
    try value {{ v -> scalar{index}(v) catch _ -> false }}.
"#
        ));
    }
    fs::write(src.join("Domains.terl"), provider).unwrap();
}

/// Run each lowering path in one package so a single generic declaration
/// has to specialize for every domain, including distinct layouts in one VM.
fn run_domains(declarations: &str, body: impl Fn(usize) -> String) {
    run_with_modules(&[], declarations, body);
}

fn run_with_modules(modules: &[(&str, &str)], declarations: &str, body: impl Fn(usize) -> String) {
    run_domain_range(0..DOMAINS.len(), modules, declarations, body);
}

fn run_domain_range(
    domains: std::ops::Range<usize>,
    modules: &[(&str, &str)],
    declarations: &str,
    body: impl Fn(usize) -> String,
) {
    run_domain_cases(domains, modules, declarations, body, true);
}

/// A provider with overloads runs an extra contextual inference pass.
/// Exercise plain packages independently of that pass.
fn run_domain_cases(
    domains: std::ops::Range<usize>,
    modules: &[(&str, &str)],
    declarations: &str,
    body: impl Fn(usize) -> String,
    overloaded: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_domains(root, overloaded);
    for (name, source) in modules {
        fs::write(root.join(format!("src/provider/{name}.terl")), source).unwrap();
    }
    let mut caller = String::from(
        "import provider.Domains.\nimport std.core.Unit.\nimport std.collections.List.\n",
    );
    caller.push_str(declarations);
    let mut checks = String::new();
    for index in domains {
        caller.push_str(&format!(
            "check{index}(flag: Bool): Bool ->\n    let a = Domains.left{index}();\n    let b = Domains.right{index}();\n    {}.\n",
            body(index)
        ));
        checks.push_str(&format!(
            "assert(check{index}(true)); assert(check{index}(false));\n"
        ));
    }
    fs::write(root.join("DomainsTest.terls"), caller + &checks + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "DomainsTest.terls"], true);
    }
}

#[test]
fn incompatible_branch_domains_are_rejected_before_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut invalid = String::from("import provider.Domains.\nimport std.core.Unit.\n");
    for index in 0..DOMAINS.len() {
        invalid.push_str(&format!(
            "bad{index}(b: Bool): Bool -> Domains.reject(if {{ b -> Domains.left{index}(); _ -> Domains.right{index}() }}).\n"
        ));
    }
    fs::write(root.join("Bad.terls"), invalid + "Unit.\n").unwrap();
    let error = run(root, &["check", "Bad.terls"], false);
    assert_eq!(
        error
            .matches("no overload of provider.Domains.reject / 1")
            .count(),
        DOMAINS.len(),
        "{error}"
    );
}

#[test]
fn branch_and_collection_overloads_preserve_value_domains() {
    run_domains("", |index| {
        format!(
            r#"let value = if {{ flag -> a; _ -> b }};
    Domains.scalar{index}(value)
        and Domains.scalar{index}(case flag {{ true -> b; false -> a }})
        and Domains.items{index}([a, b])
        and Domains.items{index}([b, a])
        and Domains.items{index}([value | []])
        and Domains.fixed{index}(#[a, b])
        and Domains.fixed{index}(#[b, a])
        and prepend{index}(flag).
prepend{index}(flag: Bool): Bool ->
    let a = Domains.left{index}();
    let b = Domains.right{index}();
    let value = if {{ flag -> a; _ -> b }};
    Domains.items{index}([value | []])"#
        )
    });
}

#[test]
fn products_and_list_patterns_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let {{x, {{_, y}}}} = {{a, {{flag, b}}}};
    let values = [x, y];
    case values {{
        [first | rest] ->
            Domains.scalar{i}(first) and Domains.items{i}(rest)
                and Domains.items{i}(values.reverse())
                and values.reverse() == [b, a]
                and first == a and rest == [b];
        _ -> false
    }}"#
        )
    });
}

#[test]
fn generic_callbacks_and_recursive_calls_preserve_value_domains() {
    run_domains(
        r#"identity[T](value: T): T -> value.
relay[T](value: T, f: (T) -> T): T -> f(value).
walk[T](value: T, more: Bool): T ->
    if { more -> walk(value, false); _ -> value }.
"#,
        |i| {
            format!(
                r#"let x = identity(a);
    let y = relay(b, identity);
    let z = walk(if {{ flag -> x; _ -> y }}, true);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and Domains.scalar{i}(z)
        and x == a and y == b and z == (if {{ flag -> a; _ -> b }})"#
            )
        },
    );
}

#[test]
fn fixed_array_projections_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let values = #[a, b];
    let x = values[0];
    let y = values[1];
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == b"#
        )
    });
}

#[test]
fn filtered_and_nested_comprehensions_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let xs = [a, b];
    let filtered = [v | v <- xs, flag];
    let repeated = [v | _x <- xs, v <- xs];
    Domains.items{i}(filtered) and Domains.items{i}(repeated)
        and repeated == [a, b, a, b]
        and (if {{ flag -> filtered == xs; _ -> filtered == [] }})"#
        )
    });
}

#[test]
fn grouped_constructor_and_tuple_bindings_preserve_value_domains() {
    run_domains(
        r#"import std.core.Option.{Some}.
import std.core.Result.{Ok}.
"#,
        |i| {
            format!(
                r#"let values = [{{a, b}}];
    when {{
        [recent | _] <- values;
        {{x, y}} <- recent;
        Some(v) <- Some(x);
        Ok(w) <- Ok(y)
    }} else {{ _ -> false }};
    Domains.scalar{i}(v) and Domains.scalar{i}(w) and {{v,w}} == {{a,b}}"#
            )
        },
    );
}

#[test]
fn constructors_receivers_and_record_projections_preserve_value_domains() {
    run_domains(
        r#"struct Box[T] { item: T }.
constructor Box[T] { (item: T): Box[T] -> Box { item: item } }.
(box: Box[T]) read(): T -> box.item.
"#,
        |i| {
            format!(
                r#"let box = Box(item = a);
    let x = box.read();
    let pair = {{item: x, other: b}};
    Domains.scalar{i}(x) and Domains.scalar{i}(pair.item) and Domains.scalar{i}(pair.other)
        and pair.item == a and pair.other == b"#
            )
        },
    );
}

#[test]
fn stored_callbacks_and_non_tail_calls_preserve_value_domains() {
    run_domains(
        r#"identity[T](value: T): T -> value.
call[T](item: T, f: (T) -> T): T ->
    let callbacks = #[f];
    let invoke = callbacks[0];
    invoke(item).
walk[T](v: T, more: Bool): T ->
    if { more -> identity(walk(v, false)); _ -> v }.
"#,
        |i| {
            format!(
                r#"let x = call(a, identity);
    let y = walk(if {{flag -> a; _ -> b}}, true);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a
        and y == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn generic_option_payloads_preserve_value_domains() {
    run_domains(
        r#"import std.core.Option.{Option, Some, None}.
wrap[T](value: T): Option[T] -> Some(value).
"#,
        |i| {
            format!(
                r#"let selected = if {{ flag -> a; _ -> b }};
    case wrap(selected) {{
        Some(v) -> Domains.scalar{i}(v) and v == selected;
        None -> false
    }}"#
            )
        },
    );
}

#[test]
fn protected_bindings_preserve_value_domains() {
    run_domains("", |i| {
        format!(r#"Domains.protect{i}(a) and Domains.protect{i}(b)"#)
    });
}

#[test]
fn captured_callbacks_and_recursive_forwarding_preserve_value_domains() {
    run_domains(
        r#"matches[T](target: T): (T) -> Bool -> (value: T) -> value == target.
apply[T](value: T, f: (T) -> Bool): Bool -> f(value).
forward[T](value: T, more: Bool, f: (T) -> T): T ->
    if { more -> forward(f(value), false, f); _ -> f(value) }.
"#,
        |i| {
            format!(
                r#"let answer = forward(a, flag, (_v) -> a);
    Domains.scalar{i}(answer) and answer == a
        and apply(a, matches(a)) and apply(b, matches(b))"#
            )
        },
    );
}

#[test]
fn suspended_callbacks_and_tail_calls_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
bounce[T](value: T, f: (T) -> T): T ->
    Process.yield_now();
    let result = f(value);
    Process.yield_now();
    result.
identity[T](v: T): T -> v.
tail[T](v: T): T -> bounce(v, identity).
"#,
        |i| {
            format!(
                r#"let x = tail(a);
    let y = bounce(b, (v) -> v);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == b"#
            )
        },
    );
}

#[test]
fn resumed_branch_results_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
bounce[T](v: T): T ->
    Process.yield_now();
    v.
"#,
        |i| {
            format!(
                r#"let x = bounce(a);
    let y = if {{ flag -> bounce(a); _ -> bounce(b) }};
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn constructor_alternatives_preserve_value_domains() {
    run_domains(
        r#"import std.core.Option.{Some, None}.
import std.core.Result.{Ok, Err}.
"#,
        |i| {
            format!(
                r#"let optional = if {{ flag -> Some(a); _ -> None }};
    let result = if {{ flag -> Ok(a); _ -> Err(b) }};
    let present = case optional {{
        Some(v) -> Domains.scalar{i}(v) and v == a;
        None -> not flag
    }};
    present and (case result {{
        Ok(v) -> Domains.scalar{i}(v) and v == a;
        Err(e) -> Domains.scalar{i}(e) and e == b
    }})"#
            )
        },
    );
}

#[test]
fn named_multiple_argument_calls_preserve_value_domains() {
    run_domains(
        r#"select[T](first: T, other: T, keep: Bool = true): T ->
    if {keep -> first; _ -> other}.
"#,
        |i| {
            format!(
                r#"let x = select(other = b, first = a);
    let y = select(keep = false, first = a, other = b);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == b"#
            )
        },
    );
}

#[test]
fn recursive_capture_replacements_preserve_value_domains() {
    run_domains(
        r#"forward[T](value: T, more: Bool, f: (T) -> T): T ->
    if { more -> forward(f(value), false, f); _ -> f(value) }.
"#,
        |i| {
            format!(
                r#"let answer = forward(a, flag, (_v) -> b);
    Domains.scalar{i}(answer) and answer == b"#
            )
        },
    );
}

#[test]
fn branch_list_results_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let v = if {{ flag -> [a, b]; _ -> [b,a] }};
    let expected = if {{ flag -> [b,a]; _ -> [a,b] }};
    Domains.items{i}(v) and v.reverse() == expected"#
        )
    });
}

#[test]
fn defaulted_receiver_calls_preserve_value_domains() {
    run_domains(
        r#"struct Holder[T] { value: T }.
(box: Holder[T]) choose[T](fallback: T, use_value: Bool = true): T ->
    case use_value { true -> box.value; false -> fallback }.
"#,
        |i| {
            format!(
                r#"let holder = Holder {{value: a}};
    let x = holder.choose(b);
    let y = holder.choose(b, false);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == b"#
            )
        },
    );
}

#[test]
fn protected_results_preserve_value_domains() {
    run_domains(
        r#"protected[T](a: T, b: T): T -> try a { v -> v catch _ -> b }.
"#,
        |i| {
            format!(
                r#"let x = protected(a,b);
    Domains.scalar{i}(x) and x == a"#
            )
        },
    );
}

#[test]
fn callback_factories_preserve_value_domains() {
    run_domains(
        r#"matches[T](target: T): (T) -> Bool -> (value: T) -> value == target.
apply[T](value: T, f: (T) -> Bool): Bool -> f(value).
"#,
        |i| {
            format!(
                r#"let chosen = if {{ flag -> a; _ -> b }};
    Domains.scalar{i}(chosen) and apply(chosen, matches(chosen)) and (apply(a, matches(b)) == (a == b))"#
            )
        },
    );
}

#[test]
fn explicit_open_arguments_retain_tags_after_specialization() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(
        root.join("Open.terls"),
        r#"import provider.Domains.
import std.core.Unit.
choose[T](a: T, b: T, flag: Bool): T -> if {flag -> a; _ -> b}.
increment(value: Term): Int ->
    case value { v where is_type(v, Int) -> v + 1; _ -> 0 }.
let a = Domains.left8();
let b = Domains.right8();
let c = Domains.left9();
let d = Domains.right9();
assert(choose[Term](a,b,true) == "term");
assert(9 == choose[Term](a,b,false));
assert(choose[Dynamic](c,d,true) == "open");
assert(choose[Dynamic](c,d,false) == 2.5);
assert(increment(a) == 0);
assert(increment(b) == 10);
assert(is_type(c, String));
assert(is_type(d, Float));
assert(choose[Int | String](42,"ok",true) == 42);
Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Open.terls"], true);
    }
}

#[test]
fn mapped_and_sequenced_effects_preserve_value_domains() {
    run_domains(
        r#"import std.core.Effect.
replace[T](value: T, other: T): T ->
    let plan = Effect.map(Effect.succeed(value), (_v) -> other);
    let next = Effect.flat_map(plan, (v) -> Effect.succeed(v));
    Effect.run(next).
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let answer = replace(b,selected);
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn generic_tuple_projections_preserve_value_domains() {
    run_domains(
        r#"second[T](pair: {T,T}): T -> let {_, v} = pair; v.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let answer = second({{a, selected}});
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn local_lambda_applications_preserve_value_domains() {
    run_domains(
        r#"second[T](pair: {T,T}): T -> let {_, v} = pair; v.
"#,
        |i| {
            format!(
                r#"let project = ((v) -> second({{a, v}}));
    let saved = project;
    let first = saved(a);
    let selected = if {{ flag -> a; _ -> b }};
    let answer = project(selected);
    Domains.scalar{i}(first) and Domains.scalar{i}(answer) and first == a and answer == selected"#
            )
        },
    );
}

#[test]
fn local_lambda_argument_order_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let choose = ((a, other) -> if {{flag -> other; _ -> a}});
    let answer = choose(b,a);
    Domains.scalar{i}(answer) and (if {{flag -> answer == a; _ -> answer == b}})"#
        )
    });
}

#[test]
fn suspended_local_lambda_results_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
first[T](pair: {T, T}): T -> let {v, _} = pair; v.
"#,
        |i| {
            format!(
                r#"let take = ((v) -> let _p = Process.yield_now(); first({{v, b}}));
    let selected = if {{flag -> a; _ -> b}};
    let answer = take(selected);
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn partially_typed_local_lambda_arguments_preserve_value_domains() {
    run_domains("", |i| {
        format!(
            r#"let project = ((use_value: Bool, v) -> if {{use_value -> v; _ -> a}});
    let selected = if {{flag -> a; _ -> b}};
    let answer = project(true, selected);
    Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn annotated_local_lambda_results_preserve_value_domains() {
    run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
second[T](pair: {T, T}): T -> let {_, v} = pair; v.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let project = ((v: {ty}) -> second({{a, v}}));
    let selected = if {{flag -> a; _ -> b}};
    let answer = project(selected);
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn one_local_lambda_can_dispatch_on_each_call_domain() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut caller = String::from(
        "import provider.Domains.\nimport std.core.Unit.\nlet identity = ((value) -> value);\n",
    );
    for i in 0..DOMAINS.len() {
        caller.push_str(&format!(
            "assert(Domains.scalar{i}(identity(Domains.left{i}())));\n"
        ));
    }
    fs::write(root.join("Local.terls"), caller + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Local.terls"], true);
    }
}

#[test]
fn explicit_lambda_domains_govern_dispatch_with_narrower_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Dispatch.terl"),
        r#"module provider.Dispatch.
pub numeric(v: Int): Bool -> false.
pub numeric(v: Number): Bool -> true.
pub unrestricted(v: Int): Bool -> false.
pub unrestricted(v: Term): Bool -> true.
"#,
    )
    .unwrap();
    fs::write(
        root.join("Numbers.terls"),
        r#"import provider.Dispatch.
import std.core.Unit.
let check = ((v: Number) -> Dispatch.numeric(v));
let unrestricted = ((v: Term) -> Dispatch.unrestricted(v));
assert(unrestricted(1));
let partial = ((v: Number, keep) -> keep and Dispatch.numeric(v));
assert(check(1));
assert(partial(1, true));
Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Numbers.terls"], true);
    }
}

#[test]
fn local_calls_share_the_static_expansion_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
    );
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            "let identity{i} = ((v) -> v);\nlet typed{i} = ((v: {ty}) -> v);\n"
        ));
    }
    // Typed, inferred and immediately applied lambdas share one budget
    // across all domains. Keep the two boundaries exactly 128 and 129.
    let mut inline = source.clone();
    for index in 0..64 {
        let i = index % DOMAINS.len();
        let ty = caller_type(i);
        let inferred = format!("assert(identity{i}(Domains.left{i}()) == Domains.left{i}());\n");
        source.push_str(&inferred);
        inline.push_str(&inferred);
        source.push_str(&format!(
            "assert(typed{i}(Domains.right{i}()) == Domains.right{i}());\n"
        ));
        inline.push_str(&format!(
            "assert(((v: {ty}) -> v)(Domains.right{i}()) == Domains.right{i}());\n"
        ));
    }
    fs::write(root.join("Limit.terls"), format!("{source}Unit.\n")).unwrap();
    run(root, &["run", "Limit.terls"], true);
    for text in [source, inline] {
        fs::write(
            root.join("Limit.terls"),
            format!("{text}assert(identity0(3) == 3);\nUnit.\n"),
        )
        .unwrap();
        let error = run(root, &["run", "Limit.terls"], false);
        assert!(error.contains("native_ir.specialization_limit"), "{error}");
    }
}

fn caller_type(i: usize) -> &'static str {
    match DOMAINS[i].0 {
        "Row" => "Domains.Row",
        "Ticket[Row]" => "Domains.Ticket[Domains.Row]",
        "Signal" => "Domains.Signal",
        ty => ty,
    }
}

fn constructor_lists(element: &str, values: &str, pattern: &str) {
    run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#,
        |i| {
            let ty = caller_type(i);
            let element = element.replace('$', ty);
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    consume{i}({values}, selected).
consume{i}(items: List[{element}], selected: {ty}): Bool ->
    case items {{
        {pattern} -> Domains.scalar{i}(v) and v == selected;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn option_list_arguments_preserve_value_domains() {
    constructor_lists("Option[$]", "[Some(selected), None]", "[Some(v), None]");
}

#[test]
fn result_list_arguments_preserve_value_domains() {
    constructor_lists("Result[$, $]", "[Ok(selected), Err(b)]", "[Ok(v), Err(_)]");
}

#[test]
fn nested_constructor_list_arguments_preserve_value_domains() {
    constructor_lists(
        "Option[Result[$, $]]",
        "[Some(Ok(selected)), None, Some(Err(b))]",
        "[Some(Ok(v)), None, Some(Err(_))]",
    );
}

#[test]
fn suspended_valued_union_branches_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
type Mode: Int = LEFT = 0 | RIGHT = 1.
select[T](mode: Mode, a: T, b: T): T ->
    case mode {
        Mode.LEFT -> let _p = Process.yield_now(); a;
        Mode.RIGHT -> let _p = Process.yield_now(); b
    }.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let answer = select(if {{flag -> Mode.LEFT; _ -> Mode.RIGHT}}, a, b);
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[test]
fn suspended_non_tail_recursive_results_preserve_value_domains() {
    run_domains(
        r#"import std.vm.Process.
walk[T](a: T, b: T, n: Int): T ->
    if {
        n == 0 -> a;
        _ ->
            let _p = Process.yield_now();
            let saved = walk(b, a, n - 1);
            let _q = Process.yield_now();
            if {n == 1 -> b; _ -> saved}
    }.
"#,
        |i| {
            format!(
                r#"let selected = if {{flag -> a; _ -> b}};
    let answer = walk(a, b, if {{flag -> 2; _ -> 3}});
    Domains.scalar{i}(answer) and answer == selected"#
            )
        },
    );
}

#[path = "value_domains/traits.rs"]
mod traits;

#[path = "value_domains/inherited.rs"]
mod inherited;

#[path = "value_domains/commands.rs"]
mod commands;

#[path = "value_domains/handlers.rs"]
mod handlers;

#[path = "value_domains/open_results.rs"]
mod open_results;
#[path = "value_domains/patterns.rs"]
mod patterns;
#[path = "value_domains/phantoms.rs"]
mod phantoms;
#[path = "value_domains/products.rs"]
mod products;
#[path = "value_domains/recovery.rs"]
mod recovery;

#[path = "value_domains/callables.rs"]
mod callables;

#[path = "value_domains/constructors.rs"]
mod constructors;

#[path = "value_domains/tasks.rs"]
mod tasks;

#[path = "value_domains/effects.rs"]
mod effects;

#[path = "value_domains/projections.rs"]
mod projections;

#[path = "value_domains/providers.rs"]
mod providers;

#[path = "value_domains/receivers.rs"]
mod receivers;

#[path = "value_domains/recursive.rs"]
mod recursive;

#[path = "value_domains/services.rs"]
mod services;

#[path = "value_domains/conversions.rs"]
mod conversions;

#[path = "value_domains/applied.rs"]
mod applied;

#[path = "value_domains/evidence.rs"]
mod evidence;
