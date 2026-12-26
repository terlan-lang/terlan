//! Declaration selection, argument order and defaults must agree across call forms.

use std::{fs, path::Path, process::Command};

fn run(root: &Path, command: &str, success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args([
            "--cache-dir",
            "cache",
            command,
            "src/provider/ReadTest.terl",
        ])
        .output()
        .unwrap();
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{report}");
    report
}

fn project(root: &Path) -> std::path::PathBuf {
    let src = root.join("src/provider");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("terlan.toml"),
        r#"[package]
name = "provider"
namespace = "provider"
version = "0.0.1"
[build]
source_roots = ["src"]
artifact = "library"
"#,
    )
    .unwrap();
    src
}

#[test]
fn named_arguments_belong_to_the_selected_receiver_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let declarations = r#"
pub struct Clean { value: Int }.
pub struct Other[Item] { value: Item }.
pub other(): Other[Int] -> Other {value: 7}.
pub (item: Clean) inspect(amount: Int): Int -> item.value + amount.
pub (item: Other[Item]) inspect(factor: Int): {Item, Int} -> {item.value, factor}.
pub (item: Clean) combine(left: Int, right: Int): Int -> item.value + left + right.
pub (item: Other[Item]) combine(right: Int = 3, left: Int = 2): {Item, Int} -> {item.value, right * 10 + left}.
"#;
    fs::write(
        src.join("Items.terl"),
        format!("module provider.Items.\n{declarations}"),
    )
    .unwrap();
    for (imports, prefix) in [
        (declarations, ""),
        (
            "import provider.Items.{other, Other, inspect, combine}.",
            "",
        ),
        (
            "import provider.Items.\nimport provider.Items.{other, Other}.",
            "Items.",
        ),
    ] {
        let write = |expression: &str| {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
{imports}
@test
pub read(): Bool ->
    let item = other();
    {expression}.
"#
                ),
            )
            .unwrap()
        };
        let good = format!(
            r#"{prefix}inspect(item, factor = 3) == {{7, 3}}
        and {prefix}combine(item, left = 2, right = 3) == {{7, 32}}
        and {prefix}combine(item, right = 3, left = 2) == {{7, 32}}
        and {prefix}combine(item, left = 2) == {{7, 32}}
        and {prefix}combine(item, right = 5) == {{7, 52}}
        and item.combine(left = 2, right = 3) == {{7, 32}}"#
        );
        write(&good);
        assert!(run(root, "test", true).contains("test read ... ok"));
        write(&format!("{prefix}inspect(item, amount = 3) == {{7, 3}}"));
        let error = run(root, "check", false);
        assert!(
            error.contains("unknown named argument `amount`") && error.contains("amount = 3"),
            "{error}"
        );
        write(&format!(
            r#"{prefix}combine(item, left = "bad", right = 3) == {{7, 32}}"#
        ));
        let error = run(root, "check", false);
        assert!(
            error.contains("left = \"bad\"") && error.contains("Int"),
            "{error}"
        );
        write(&good);
        run(root, "check", true);
    }
}

#[test]
fn reversed_named_arguments_preserve_overload_purity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Items.terl"),
        r#"module provider.Items.
import std.time.Clock.
pub struct Clean { value: Int }.
pub struct Effectful { value: Int }.
pub clean_sample(): Clean -> Clean {value: 4}.
pub dirty_sample(): Effectful -> Effectful {value: 2}.
@pure
pub (item: Clean) inspect(other: Effectful): Int -> item.value * 10 + other.value.
pub (item: Effectful) inspect(other: Clean): Int -> Clock.unix_time_ns().
"#,
    )
    .unwrap();
    for (imports, function) in [
        ("import provider.Items.", "Items.inspect"),
        ("import provider.Items.{inspect}.", "inspect"),
    ] {
        for (args, pure) in [
            ("other = dirty, item = clean", true),
            ("other = clean, item = dirty", false),
            ("item = clean, other = dirty", true),
            ("item = dirty, other = clean", false),
        ] {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
{imports}
import provider.Items.{{Clean, Effectful, clean_sample, dirty_sample}}.
@pure
pub read(clean: Clean, dirty: Effectful): Int -> {function}({args}).
@test
pub verify(): Bool -> read(clean_sample(), dirty_sample()) == 42.
"#
                ),
            )
            .unwrap();
            if pure {
                let output = run(root, "test", true);
                assert!(output.contains("test verify ... ok"), "{output}");
            } else {
                let error = run(root, "check", false);
                assert!(
                    error.contains("effectful imported") && error.contains("@pure"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn callback_purity_follows_labels_in_every_call_form() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Items.terl"),
        r#"module provider.Items.
pub struct Clean { value: Int }.
pub sample(): Clean -> Clean {value: 4}.
@pure
pub (item: Clean) transform(callback: (Int) -> Int, other: Int): Int ->
    callback(item.value) + other.
@pure
pub plain(callback: (Int) -> Int, other: Int): Int ->
    callback(4) + other.
"#,
    )
    .unwrap();
    let calls = [
        "apply(other = 3, callback = increment)",
        "Items.transform(other = 3, callback = increment, item = value)",
        "transform(other = 3, callback = increment, item = value)",
        "value.transform(other = 3, callback = increment)",
        "Items.plain(other = 3, callback = increment)",
    ];
    let write = |operation: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.Items.
import provider.Items.{{Clean, sample, transform}}.
import std.time.Clock.
@pure
apply(callback: (Int) -> Int, other: Int): Int -> callback(4) + other.
@pure
increment(v: Int): Int -> v + 1.
sample_time(v: Int): Int -> Clock.unix_time_ns() + v.
@pure
pub read(value: Clean): Bool -> {operation}.
@test
pub verify(): Bool -> read(sample()).
"#
            ),
        )
        .unwrap()
    };
    write(&calls.map(|call| format!("{call} == 8")).join(" and "));
    let output = run(root, "test", true);
    assert!(output.contains("test verify ... ok"), "{output}");
    for call in calls {
        write(&format!(
            "{} == 8",
            call.replace("increment", "sample_time")
        ));
        let error = run(root, "check", false);
        assert!(
            error.contains("effectful") && error.contains("@pure"),
            "{error}"
        );
    }
}

#[test]
fn overloaded_references_require_an_unambiguous_callback_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let functions = r#"
pub pick(n: Int): Int -> n + 1.
pub pick(n: String): String -> n.
pub pick(n: Int, by: Int): Int -> n + by.
"#;
    fs::write(
        src.join("Functions.terl"),
        format!("module provider.Functions.\n{functions}"),
    )
    .unwrap();
    for (imports, name) in [
        (functions, "pick"),
        ("import provider.Functions.{pick}.", "pick"),
        ("import provider.Functions.{pick as choose}.", "choose"),
        ("import provider.Functions.", "Functions.pick"),
    ] {
        let write = |expr: &str| {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
{imports}
struct Box[Item] {{ item: Item }}.
(value: Box[Item]) apply[Output](callback: (Item) -> Output): Output -> callback(value.item).
textual(f: (String) -> String): Bool -> f("sample") == "sample".
two(f: (Int, Int) -> Int): Int -> f(4, 3).
wrong(f: (String) -> Bool): Bool -> f("sample").
integer(n: Int): Bool -> n == 4.
@test
pub verify(): Bool ->
    {expr}.
"#
                ),
            )
            .unwrap()
        };
        write(&format!(
            "let box = Box {{item: 4}}; box.apply({name}) == 5 and two({name}) == 7 and textual({name})"
        ));
        run(root, "test", true);
        for (expr, reason) in [
            (format!("wrong({name})"), "does not match expected"),
            (format!("integer({name})"), "ambiguous"),
            (format!("let _f = {name}; true"), "ambiguous"),
        ] {
            write(&expr);
            let report = run(root, "check", false);
            assert!(
                report.contains("error[type_error]")
                    && report.contains(name)
                    && report.contains(reason),
                "{report}"
            );
        }
    }
}

#[test]
fn nested_callback_contracts_survive_type_checking_and_native_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Functions.terl"),
        r#"module provider.Functions.
pub pick(n: Int): Int -> n + 1.
pub pick(n: Int, by: Int): Int -> n + by.
"#,
    )
    .unwrap();
    let prelude = r#"module provider.ReadTest.
import provider.Functions.{pick as choose}.
import std.collections.List.{List}.
struct Box[Item] { item: Item }.
struct Handler[Item] { callbacks: List[(Item) -> Int], input: Item }.
(box: Box[Item]) apply(callbacks: List[(Item) -> Int]): Int ->
    case callbacks { [f] -> f(box.item); _ -> 0 }.
"#;
    let write =
        |body: &str| fs::write(src.join("ReadTest.terl"), format!("{prelude}{body}\n")).unwrap();
    write(
        r#"
(box: Box[Item]) transform(f: (Item) -> Int): Int -> f(box.item).
increment(n: Int): Int -> n + 2.
local_array(): Array[1, (Int) -> Int] -> #[increment].
pair(): {Int, (Int) -> Int} -> {4, choose}.
fixed(): Array[1, (Int, Int) -> Int] -> #[choose].
single(): List[(Int) -> Int] -> [choose | []].
prepend(n: Int): List[Int] -> let none = []; [n | none].
@test
pub verify(): Bool ->
    let {n, f} = pair();
    let box = Box {item: n};
    let callbacks = fixed();
    let add = callbacks[0];
    let direct = local_array();
    let plus_two = direct[0];
    let handler = Handler {callbacks: [choose], input: n};
    f(n) == 5 and add(2, 3) == 5 and box.apply([choose]) == 5
        and box.apply(single()) == 5 and box.apply(handler.callbacks) == 5
        and plus_two(n) == 6 and prepend(n) == [4]
        and box.transform(if { n > 0 -> choose; _ -> increment }) == 5
        and box.transform(case n { 4 -> increment; _ -> choose }) == 6.
"#,
    );
    run(root, "test", true);
    for (body, reason) in [
        (
            "bad(): {Int, (Int) -> Bool} -> {4, choose}.",
            "does not match expected",
        ),
        (
            "bad(): List[(Int) -> Bool] -> [choose].",
            "does not match expected",
        ),
        (
            "bad(): Array[1, (Int) -> Bool] -> #[choose].",
            "does not match expected",
        ),
        (
            "bad(n: Int): List[Int] -> [n | [\"wrong\"]].",
            "list cons tail",
        ),
        ("bad(n: Int): List[Int] -> [n | 0].", "list cons tail"),
    ] {
        write(body);
        let report = run(root, "check", false);
        assert!(
            report.contains("error[type_error]") && report.contains(reason),
            "{report}"
        );
    }
}

#[test]
fn imported_types_and_absent_exports_are_not_callable_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Items.terl"),
        "module provider.Items.\npub struct Token { value: Int }.\n",
    )
    .unwrap();
    for (name, expression) in [
        ("Token", "number(Token)"),
        ("Token", "invoke(Token)"),
        ("missing", "invoke(missing)"),
        ("missing", "let _ignored = missing; true"),
    ] {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.Items.{{{name}}}.
number(n: Int): Bool -> n == 4.
invoke(f: (Int) -> Bool): Bool -> f(4).
pub verify(): Bool -> {expression}.
"#
            ),
        )
        .unwrap();
        let report = run(root, "check", false);
        assert!(
            report.contains("error[type_error]")
                && report.contains(&format!("unknown value `{name}`")),
            "{report}"
        );
    }
}

#[test]
fn lowercase_providers_and_shadowing_keep_distinct_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("functions.terl"),
        r#"module provider.functions.
pub step(n: Int): Int -> n + 1.
pub step(n: Int, by: Int): Int -> n + by.
pub type Maybe[T] = Atom["empty"] | {Atom["probe_some"], T}.
pub constructor Empty {
    (): Maybe[Int] -> Atom["empty"]
}.
"#,
    )
    .unwrap();
    let write = |expr: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.functions.
import provider.functions.{{Empty, Maybe}}.
struct Box {{ item: Int }}.
(value: Box) step(n: Int): Int -> value.item + n.
apply(f: (Int) -> Int): Int -> f(4).
shadow(functions: Box): Int -> functions.step(4).
absent(value: Maybe[Int]): Bool -> value == Atom["empty"].
@test
pub verify(): Bool -> {expr}.
"#
            ),
        )
        .unwrap()
    };
    write("functions.step(4) == 5 and functions.step(2, 4) == 6 and apply(functions.step) == 5 and shadow(Box {item: 6}) == 10 and absent(Empty())");
    run(root, "test", true);
    write("functions.step(\"wrong\") == 5");
    let report = run(root, "check", false);
    assert!(
        report.contains("error[type_mismatch]")
            && report.contains("expected: Int")
            && report.contains("Binary"),
        "{report}"
    );
    write("absent(Empty)");
    let report = run(root, "check", false);
    assert!(
        report.contains("error[type_error]") && report.contains("unknown value `Empty`"),
        "{report}"
    );
}

#[test]
fn constructors_supply_context_to_overloaded_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let provider = r#"
pub struct Job[T] { output: T }.
pub constructor Job[T] {
    (start: T, step: (T) -> T): Job[T] -> Job {output: step(start)}
}.
"#;
    fs::write(
        src.join("Job.terl"),
        format!("module provider.Job.\n{provider}"),
    )
    .unwrap();
    fs::write(
        src.join("Steps.terl"),
        r#"module provider.Steps.
pub step(n: Int): Int -> n + 1.
pub step(n: Int, by: Int): Int -> n + by.
pub step(s: String): String -> s + "!".
"#,
    )
    .unwrap();
    for (imports, name) in [
        (provider, "Job"),
        ("import provider.Job.{Job}.", "Job"),
        ("import provider.Job.{Job as Work}.", "Work"),
        ("import provider.Job.", "Job.new"),
    ] {
        let write = |expr: &str| {
            fs::write(
                src.join("ReadTest.terl"),
                format!(
                    r#"module provider.ReadTest.
import provider.Steps.{{step}}.
{imports}
@test
pub verify(): Bool -> {expr}.
"#
                ),
            )
            .unwrap()
        };
        write(&format!(
            r#"{name}(6, step).output == 7 and {name}("a", step).output == "a!""#
        ));
        run(root, "check", true);
        let report = run(root, "test", true);
        assert!(report.contains("test verify ... ok"), "{report}");
        write(&format!("{name}(true, step).output"));
        let error = run(root, "check", false);
        assert!(
            error.contains("does not match expected (Bool) -> Bool"),
            "{error}"
        );
    }
}

#[test]
fn lexical_fields_shadow_module_values_and_their_purity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("functions.terl"),
        r#"module provider.functions.
@pure
pub step(n: Int): Int -> n + 100.
@pure
pub step(n: Int, by: Int): Int -> n + by.
@pure
pub only(n: Int): Int -> n + 200.
"#,
    )
    .unwrap();
    let write = |field: &str, body: &str, test: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.functions.
struct Box {{ item: Int, only: (Int) -> Int, step: {field} }}.
@pure
apply(f: (Int) -> Int): Int -> f(4).
@pure
only(n: Int): Int -> n + 3.
@pure
qualified(): Int -> apply(functions.only).
{body}
@test
pub verify(): Bool -> {test}.
"#
            ),
        )
        .unwrap()
    };
    write(
        "(Int) -> Int",
        r#"shadow(functions: Box): Bool ->
    let callback = functions.only;
    functions.item == 7 and apply(callback) == 7 and apply(functions.step) == 7.
nested(value: Box): Int ->
    let functions = value;
    apply(functions.only)."#,
        r#"let box = Box {item: 7, only: only, step: only};
    shadow(box) and nested(box) == 7 and apply(functions.step) == 104 and qualified() == 204"#,
    );
    run(root, "test", true);
    write(
        "Bool",
        "shadow(functions: Box): Int -> apply(functions.step).",
        "shadow(Box {item: 7, only: only, step: true}) == 7",
    );
    for command in ["check", "test"] {
        let report = run(root, command, false);
        assert!(
            report.contains("Bool") && !report.contains("native_ir."),
            "{report}"
        );
    }
    for body in [
        "apply(functions.only)",
        "functions.only(4)",
        "let only = functions.only; apply(only)",
    ] {
        write(
            "Bool",
            &format!("@pure\nshadow(functions: Box): Int -> {body}."),
            "true",
        );
        let report = run(root, "check", false);
        assert!(
            report.contains("function shadow annotated @pure must be pure"),
            "{report}"
        );
    }
}

#[test]
fn callback_contracts_resolve_aliases_and_nested_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("functions.terl"),
        r#"module provider.functions.
pub type Transform = (Int) -> Int.
@pure
pub step(n: Int): Int -> n + 100.
@pure
pub step(n: Int, by: Int): Int -> n + by.
@pure
pub only(n: Int): Int -> n + 200.
@pure
pub aliased(f: Transform): Int -> f(4).
@pure
pub explicit(f: (Int) -> Int): Int -> f(4).
"#,
    )
    .unwrap();
    let write = |body: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.functions.
import provider.functions.{{aliased}}.
import std.time.Clock.
struct Box {{ only: (Int) -> Int }}.
@pure
apply(f: (Int) -> Int): Int -> f(4).
@pure
run(value: Box, f: (Box) -> Int): Int -> f(value).
@pure
only(n: Int): Int -> n + 3.
effect(n: Int): Int -> Clock.unix_time_ns() + n.
@pure
checked(value: Box): Int -> {body}.
@test
pub verify(): Bool -> checked(Box {{only: effect}}) == 104.
"#
            ),
        )
        .unwrap()
    };
    write(
        r#"let increment = functions.only;
    let a = apply(functions.step);
    let b = apply((n: Int) -> apply(functions.only));
    let c = aliased(only);
    let d = functions.aliased(only);
    if { a == 104 and b == 204 and c == 7 and d == 7 and increment(4) == 204 -> a; _ -> 0 }"#,
    );
    run(root, "test", true);
    for body in [
        "apply((n: Int) -> value.only(n))",
        "run(value, (functions: Box) -> functions.only(4))",
        "run(value, (functions) -> functions.only(4))",
        "let only = value.only; only(4)",
        "functions.aliased(effect)",
        "aliased(effect)",
        "functions.explicit(effect)",
    ] {
        write(body);
        let report = run(root, "check", false);
        assert!(
            report.contains("function checked annotated @pure must be pure"),
            "{body}: {report}"
        );
    }
}

#[test]
fn receiver_callback_effects_follow_the_same_contract_in_both_call_forms() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("functions.terl"),
        r#"module provider.functions.
pub type Transform = (Int) -> Int.
pub struct Cell { n: Int }.
pub cell(n: Int): Cell -> Cell {n: n}.
@pure
pub (cell: Cell) update(f: Transform): Int -> f(cell.n).
@pure
pub step(n: Int): Int -> n + 100.
@pure
pub step(n: Int, by: Int): Int -> n + by.
"#,
    )
    .unwrap();
    let write = |body: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import provider.functions.
import provider.functions.{{Cell, Transform}}.
import std.time.Clock.
struct Box {{ n: Int }}.
@pure
(box: Box) change(f: Transform): Int -> f(box.n).
effect(n: Int): Int -> Clock.unix_time_ns() + n.
@pure
checked(box: Box, cell: Cell): Int -> {body}.
@test
pub verify(): Bool -> checked(Box {{n: 4}}, functions.cell(4)) == 416.
"#
            ),
        )
        .unwrap()
    };
    write(
        r#"box.change(functions.step) + change(box, functions.step)
        + cell.update(functions.step) + functions.update(cell, functions.step)"#,
    );
    run(root, "test", true);
    for body in [
        "box.change(effect)",
        "change(box, effect)",
        "change(f = effect, box = box)",
        "cell.update(effect)",
        "functions.update(cell, effect)",
        "functions.update(f = effect, cell = cell)",
    ] {
        write(body);
        let report = run(root, "check", false);
        assert!(
            report.contains("function checked annotated @pure must be pure"),
            "{body}: {report}"
        );
    }
}

#[test]
fn dynamic_values_require_callable_evidence_before_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let write = |ty: &str, body: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
struct Holder {{ next: {ty} }}.
relay(value: {ty}): {ty} -> value.
increment(value: Int): Int -> value + 1.
invoke(value: {ty}): Int -> {body}.
@test
pub verify(): Bool -> invoke(increment) == 42.
"#
            ),
        )
        .unwrap();
    };
    for body in [
        "(value)(41)",
        "(relay(value))(41)",
        "let holder = Holder {next: value}; holder.next(41)",
        "let holder = Holder {next: value}; (holder.next)(41)",
        "value(41)",
    ] {
        write("(Int) -> Int", body);
        let report = run(root, "test", true);
        assert!(report.contains("test verify ... ok"), "{body}: {report}");
        write("Dynamic", body);
        for command in ["check", "test"] {
            let report = run(root, command, false);
            assert!(
                report.contains("cannot call a value of type Dynamic"),
                "{body}: {report}"
            );
            assert!(report.contains("ReadTest.terl:5:"), "{body}: {report}");
            assert!(!report.contains("native_ir."), "{body}: {report}");
        }
    }
    write("Dynamic", "(unknown(value))(41)");
    let report = run(root, "check", false);
    assert!(report.contains("unknown function unknown/1"), "{report}");
    assert!(
        !report.contains("cannot call a value of type Dynamic"),
        "{report}"
    );
}

#[test]
fn bracket_dispatch_requires_checked_operands() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    let write = |declaration: &str| {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
import std.collections.Index.{{IndexGet, IndexSet}}.
import std.collections.List.
pub struct Cell {{ value: Int }}.
pub impl IndexGet[Int, Int] for Cell {{
    (cell: Cell) get_at(key: Int): Int -> cell.value + key.
}}.
pub (mut cell: Cell) replace(n: Int): Unit -> Cell {{value: n}}.
pub impl IndexSet[Int, Int] for Cell {{
    (mut cell: Cell) set_at(key: Int, n: Int): Unit -> cell.replace(n + key).
}}.
{declaration}
@test
pub verify(): Bool -> Cell {{value: 41}}[1] == 42.
"#
            ),
        )
        .unwrap();
    };
    for (declaration, cause) in [
        ("read(c: Dynamic): Int -> c[0].", "IndexGet.get_at"),
        ("read(c: Cell, k: Dynamic): Int -> c[k].", "IndexGet.get_at"),
        (
            "read(c: Array[2, Int], k: Dynamic): Int -> c[k].",
            "sequence index requires Int",
        ),
        (
            "read(c: List[Int], k: Dynamic): Int -> c[k].",
            "sequence index requires Int",
        ),
        ("write(c: Dynamic): Unit -> c[0] = 1.", "IndexSet.set_at"),
        (
            "write(c: Cell, k: Dynamic): Unit -> c[k] = 1.",
            "IndexSet.set_at",
        ),
        (
            "write(c: Cell, n: Dynamic): Unit -> c[0] = n.",
            "IndexSet.set_at",
        ),
    ] {
        write(declaration);
        for command in ["check", "test"] {
            let report = run(root, command, false);
            assert!(
                report.contains(cause) && report.contains("Dynamic"),
                "{declaration}: {report}"
            );
            assert!(report.contains("ReadTest.terl:12:"), "{report}");
            assert!(!report.contains("native_ir."), "{report}");
        }
    }
    for declaration in [
        "read(c: Cell, k: Dynamic): Int -> c.get_at(k).",
        "write(c: Cell, k: Dynamic): Unit -> c.set_at(k, 1).",
        "read[T: IndexGet[Int, Int]](c: T, k: Dynamic): Int -> c[k].",
        "read[T: IndexGet[Int, Int]](c: T, k: Dynamic): Int -> c.get_at(k).",
    ] {
        write(declaration);
        for command in ["check", "test"] {
            let report = run(root, command, false);
            assert!(
                report.contains("ReadTest.terl:12:"),
                "{declaration}: {report}"
            );
            assert!(
                report.contains("get_at") || report.contains("set_at"),
                "{report}"
            );
            assert!(!report.contains("native_ir."), "{report}");
        }
    }
    write("write(): Unit -> absent[0] = 1.");
    let report = run(root, "check", false);
    assert!(
        report.contains("unknown value") && !report.contains("IndexSet.set_at"),
        "{report}"
    );
}

#[test]
fn explicit_dynamic_index_contract_is_callable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("ReadTest.terl"),
        r#"module provider.ReadTest.
import std.collections.Index.{IndexGet}.
pub impl IndexGet[Int, Int] for Dynamic {
    (cell: Dynamic) get_at(key: Int): Int ->
        case cell { text where is_type(text, String) -> text.length() + key; _ -> 0 }.
}.
read(value: Dynamic): Int -> value[1].
@test
pub verify(): Bool -> read("abc") == 4 and read(42) == 0.
"#,
    )
    .unwrap();
    let report = run(root, "test", true);
    assert!(report.contains("test verify ... ok"), "{report}");
}

#[test]
fn mutable_implementation_must_supply_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    for body in ["Unit", "noop()", "if { n > 0 -> Unit; _ -> noop() }"] {
        fs::write(
            src.join("ReadTest.terl"),
            format!(
                r#"module provider.ReadTest.
pub struct Cell {{ value: Int }}.
pub trait Replace[T] {{ (mut cell: T) replace(n: Int): Unit. }}.
noop(): Unit -> Unit.
pub impl Replace for Cell {{
    (mut cell: Cell) replace(n: Int): Unit -> {body}.
}}.
@test
pub verify(): Bool ->
    let cell = Cell {{value: 0}};
    cell.replace(42);
    cell.value == 42.
"#
            ),
        )
        .unwrap();
        for command in ["check", "test"] {
            let report = run(root, command, false);
            assert!(
                report.contains("type_mismatch") && report.contains("Cell"),
                "{body}: {report}"
            );
            assert!(!report.contains("native_ir."), "{report}");
        }
    }
}

#[test]
fn trait_receivers_supply_callback_domains_before_checking_lambda_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Source.terl"),
        r#"module provider.Source.
pub struct Parcel[Item] { item: Item }.
pub constructor Parcel[Item] { (item: Item): Parcel[Item] -> Parcel { item: item } }.
pub trait Project[T] {
    (value: T) project[U](convert: (T) -> U): U -> convert(value).
}.
pub impl Project for Parcel[Item] {}.
pub trait Visit[T, Input] {
    (value: T) visit[U](convert: (Input) -> U): U.
}.
pub struct Runner { count: Int }.
pub constructor Runner { (count: Int): Runner -> Runner { count: count } }.
pub impl Visit[Parcel[Int]] for Runner {
    (value: Runner) visit[U](convert: (Parcel[Int]) -> U): U ->
        convert(Parcel(value.count)).
}.
"#,
    )
    .unwrap();
    let path = src.join("ReadTest.terl");
    let source = r#"module provider.ReadTest.
import provider.Source.{Parcel, Runner, Project, Visit}.
drive[X: Visit[Parcel[Int]]](x: X): Bool -> x.visit[Bool]((p) -> p.item == 42).
@test
pub verify(): Bool ->
    let parcel = Parcel(42);
    let runner = Runner(42);
    parcel.project((x) -> x.item == 42)
        and parcel.project[Bool]((x) -> x.item == 42)
        and runner.visit((p) -> p.item == 42)
        and drive(runner).
"#;
    fs::write(&path, source).unwrap();
    let report = run(root, "test", true);
    assert!(report.contains("test verify ... ok"), "{report}");
    for method in ["project", "visit"] {
        let invalid = source.replace(&format!("{method}[Bool]"), &format!("{method}[String]"));
        fs::write(&path, invalid).unwrap();
        let report = run(root, "check", false);
        assert!(report.contains("error[type_error]"), "{report}");
        assert!(
            !report.contains("field access requires struct receiver"),
            "{report}"
        );
    }
}

#[test]
fn nested_trait_receiver_binders_follow_structure_across_modules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Source.terl"),
        r#"module provider.Source.
pub trait Project[F[_]] {
    (p: F[{A, B}]) project[U](f: ({A, B}) -> U): U.
}.
"#,
    )
    .unwrap();
    let path = src.join("ReadTest.terl");
    let source = r#"module provider.ReadTest.
import provider.Source.Project.
pub struct Parcel[Item] { item: Item }.
pub impl Project for Parcel {
    (p: Parcel[{X, Y}]) project[U](f: ({X, Y}) -> U): U -> f(p.item).
}.
confirm(pair: {Int, Bool}): Bool -> pair == {42, true}.
@test
pub verify(): Bool ->
    let parcel = Parcel { item: {42, true} };
    parcel.project(confirm)
        and parcel.project[Bool](confirm)
        and parcel.project[Int, Bool, Bool](confirm).
"#;
    for params in ["[X, Y, U]", "[U]", ""] {
        fs::write(
            &path,
            source.replace("project[U]", &format!("project{params}")),
        )
        .unwrap();
        let report = run(root, "test", true);
        assert!(report.contains("test verify ... ok"), "{params}: {report}");
    }
    for wrong in ["{Y, X}", "{X, X}"] {
        fs::write(
            &path,
            source.replace("f: ({X, Y})", &format!("f: ({wrong})")),
        )
        .unwrap();
        let report = run(root, "check", false);
        assert!(
            report.contains("type_error") && report.contains("project"),
            "{report}"
        );
    }
}

#[test]
fn rejected_arguments_preserve_a_known_receiver_result() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = project(root);
    fs::write(
        src.join("Source.terl"),
        r#"module provider.Source.
pub type ReadMode: Int = FIRST = 0 | LAST = 1.
pub type WriteMode: Int = FIRST = 0 | LAST = 1.
pub opaque type Handle = Int.
pub open(mode: ReadMode): Handle -> Handle(42).
pub (handle: Handle) ready(): Bool -> true.
pub (handle: Handle) value(): Int -> 42.
"#,
    )
    .unwrap();
    let path = src.join("ReadTest.terl");
    for callee in ["open", "Source.open", "local_open"] {
        let good = format!(
            r#"import provider.Source.
import provider.Source.{{Handle, ReadMode, WriteMode, open, ready, value}}.
module provider.ReadTest.
local_open(mode: ReadMode): Handle -> open(mode).
@test
pub verify(): Bool ->
    let handle = {callee}(ReadMode.LAST);
    handle.ready() and handle.value() == 42.
"#
        );
        fs::write(&path, &good).unwrap();
        assert!(run(root, "test", true).contains("test verify ... ok"));
        let bad = good.replace("ReadMode.LAST", "WriteMode.LAST");
        fs::write(
            &path,
            format!("{bad}pub independent(other: Dynamic): Bool -> other.ready().\n"),
        )
        .unwrap();
        let report = run(root, "check", false);
        assert!(
            report.contains("expected: provider.Source.ReadMode"),
            "{report}"
        );
        assert!(
            report.contains("found:    provider.Source.WriteMode"),
            "{report}"
        );
        assert_eq!(
            report.matches("narrow the receiver first").count(),
            1,
            "{report}"
        );
        assert!(report.contains("other.ready()"), "{report}");
        assert_eq!(report.matches("error[").count(), 2, "{report}");
    }
}

#[test]
fn named_arguments_on_transitive_generic_receivers_ignore_unrelated_modules() {
    let root = tempfile::tempdir().unwrap();
    let src = project(root.path());
    fs::write(
        src.join("Rows.terl"),
        r#"module provider.Rows.
pub struct Rows[T] { item: T }.
pub constructor Rows[T] { (value: T): Rows[T] -> Rows {item: value} }.
pub (rows: Rows[T]) take(limit: Int, offset: Int = 0): Int -> limit + offset.
"#,
    )
    .unwrap();
    fs::write(
        src.join("Reads.terl"),
        r#"module provider.Reads.
import provider.Rows.Rows.
pub type Selection = Rows[Int].
pub selected(): Selection -> Rows[Int](42).
"#,
    )
    .unwrap();
    fs::write(
        src.join("Other.terl"),
        r#"module provider.Other.
pub struct Other { id: Int }.
pub (other: Other) take(limit: Int, count: Int): Int -> limit + count.
"#,
    )
    .unwrap();
    fs::write(
        src.join("ReadTest.terl"),
        r#"module provider.ReadTest.
import provider.Other.Other.
import provider.Reads.{Selection, selected}.
@test
pub read(): Bool ->
    let rows = selected();
    rows.take(2, offset = 1) == 3 and rows.take(2) == 2.
"#,
    )
    .unwrap();
    run(root.path(), "check", true);
    assert!(run(root.path(), "test", true).contains("test read ... ok"));
    fs::write(
        src.join("ReadTest.terl"),
        r#"module provider.ReadTest.
import provider.Other.Other.
import provider.Reads.{Selection, selected}.
pub read(): Int -> selected().take(2, count = 1).
"#,
    )
    .unwrap();
    assert!(run(root.path(), "check", false).contains("no receiver method `take`"));
}
