//! Preserve inferred contracts from the source parser through imported native calls.
use std::fs;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
        .current_dir(root)
        .args(["--cache-dir", "cache"])
        .args(args)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{args:?} {errors}");
    if success {
        String::from_utf8(output.stdout).unwrap()
    } else {
        errors.into_owned()
    }
}

fn provider_project(root: &Path) -> std::path::PathBuf {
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
fn inferred_contracts_survive_formatting_exports_and_native_specialization() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    provider_project(root);
    let provider = "src/provider/Label.terl";
    fs::write(
        root.join(provider),
        r#"module provider.Label.
pub label(0) -> "zero"; label(_) -> "other".
pub identity(value) -> value.
"#,
    )
    .unwrap();
    let caller = "src/provider/LabelTest.terl";
    fs::write(
        root.join(caller),
        r#"/** Call the inferred exports. */
module provider.LabelTest.
import provider.Label.
@test
pub inferred_calls(): Bool ->
    Label.label(0) == "zero" and Label.label(7) == "other"
        and Label.identity(41) == 41 and Label.identity("value") == "value".
"#,
    )
    .unwrap();
    for formatted in [false, true] {
        if formatted {
            run(root, &["fmt", "--write", provider], true);
            run(root, &["fmt", "--check", provider], true);
            run(root, &["fmt", "--write", caller], true);
            run(root, &["fmt", "--check", caller], true);
            let source = fs::read_to_string(root.join(caller)).unwrap();
            assert!(source.starts_with(
                "import provider.Label.\n\n/**\n * Call the inferred exports.\n */\nmodule provider.LabelTest.\n"
            ), "{source}");
            assert!(!fs::read_to_string(root.join(provider))
                .unwrap()
                .contains("Dynamic"));
        }
        let output = run(root, &["emit-core", provider], true);
        let report: serde_json::Value = serde_json::from_str(&output).unwrap();
        let interface = report["interface_source"].as_str().unwrap();
        assert!(!interface.contains("Dynamic"), "{interface}");
        let functions = report["core"]["functions"].as_array().unwrap();
        let label = functions.iter().find(|f| f["name"] == "label").unwrap();
        assert_eq!(label["params"][0]["ty"], "Int");
        assert_eq!(label["return_type"], "String");
        let identity = functions.iter().find(|f| f["name"] == "identity").unwrap();
        let generic = identity["generic_params"].as_array().unwrap();
        assert_eq!(generic.len(), 1);
        assert_eq!(identity["params"][0]["ty"], generic[0]);
        assert_eq!(identity["return_type"], generic[0]);
        let result = run(root, &["test", caller], true);
        assert!(result.contains("test inferred_calls ... ok"), "{result}");
    }
    for body in [
        "pub bad(): String -> Label.label(true).",
        "pub bad(): Int -> Label.label(0).",
        "pub bad(): String -> Label.identity(1).",
    ] {
        fs::write(
            root.join(caller),
            format!("module provider.LabelTest.\nimport provider.Label.\n{body}\n"),
        )
        .unwrap();
        let error = run(root, &["check", "src"], false);
        assert!(error.contains("type_mismatch"), "{body} {error}");
    }
}

#[test]
fn missing_evidence_never_publishes_dynamic() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for body in [
        r#"pub choose(0) -> "zero"; choose(_) -> 77."#,
        "pub choose(x) -> choose(x).",
        "pub make[T](): List[T] -> []. pub choose() -> make().",
        "pub erased(x: Dynamic): Dynamic -> x. pub choose(x) -> erased(x).",
    ] {
        fs::write(
            root.join("sample.terl"),
            format!("module sample.\n{body}\n"),
        )
        .unwrap();
        let error = run(root, &["check", "sample.terl"], false);
        assert!(error.contains("declare a typed header"), "{body} {error}");
        assert_eq!(error.matches("error[").count(), 1, "{error}");
    }
    fs::write(
        root.join("sample.terl"),
        "module sample.\npub empty() -> [].\n",
    )
    .unwrap();
    let output = run(root, &["emit-core", "sample.terl"], true);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["core"]["functions"][0]["return_type"], "List[Never]");
    fs::write(
        root.join("sample.terl"),
        "module sample.\npub choose(x: Dynamic): Dynamic -> x.\n",
    )
    .unwrap();
    run(root, &["fmt", "--write", "sample.terl"], true);
    let output = run(root, &["emit-core", "sample.terl"], true);
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    let declared = &report["core"]["functions"][0];
    assert_eq!(declared["params"][0]["ty"], "Dynamic");
    assert_eq!(declared["return_type"], "Dynamic");
}

#[test]
fn imported_defaults_and_field_order_follow_the_selected_provider() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Layout.terl"),
        r#"module provider.Layout.
pub struct Pair[T] { first: T, second: String }.
pub number(a: Int = 1, b: Int = 2, c: Int = 3): Int -> a * 100 + b * 10 + c.
"#,
    )
    .unwrap();
    fs::write(
        src.join("Other.terl"),
        r#"module provider.Other.
pub number(c: Int = 4, a: Int = 5, b: Int = 6): Int -> a * 100 + b * 10 + c.
"#,
    )
    .unwrap();
    fs::write(
        src.join("ParamsTest.terl"),
        r#"module provider.ParamsTest.
import provider.Layout.{Pair, number}.
import provider.Other.
local(value: Int, extra: Int = 1): Int -> value + extra.
@test
pub arguments(): Bool ->
    let pair = Pair[Int](second = "two", first = local(number(c = 9)));
    pair.first == 130 and pair.second == "two"
        and Other.number(c = 9) == 569 and number() == 123 and Other.number() == 564.
"#,
    )
    .unwrap();
    let output = run(root, &["test", "src/provider/ParamsTest.terl"], true);
    assert!(output.contains("test arguments ... ok"), "{output}");
}

#[test]
fn dynamic_values_do_not_acquire_call_signatures_or_native_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for body in [
        "unchecked(x: Dynamic): (Int) -> Int -> x.",
        "apply(f: (Int) -> Int): Int -> f(41). unchecked(x: Dynamic): Int -> apply(x).",
        "unchecked(x: Dynamic): Bytes -> x.",
        "unchecked(x: Dynamic): Int -> x.",
        "keep[T](x: T): T -> x. unchecked(x: Dynamic): (Int) -> Int -> keep(x).",
        "unchecked(x: Dynamic): List[Int] -> [x].",
        r#"unchecked(x: Dynamic): Int -> case x { {n, Atom["none"]} -> n; _ -> 0 }."#,
        "unchecked(x: Dynamic): Int -> case x { [n, _] -> n; _ -> 0 }.",
        "small(i: Int): Int -> i. unchecked(x: Dynamic): (Dynamic) -> Int -> small.",
        "small(i: Int): Int -> i. accept(f: (Dynamic) -> Int): Int -> f(false). unchecked(x: Dynamic): Int -> let g = small; accept(g).",
        "accept(f: (Int) -> Int): Int -> f(42). erased(i: Int): Dynamic -> i. unchecked(x: Dynamic): Int -> accept(erased).",
    ] {
        let source = format!("import std.core.Unit.\nimport std.vm.Bytes.\n{body}\nlet _output = unchecked(12); Unit.\n");
        fs::write(root.join("Probe.terls"), &source).unwrap();
        for mode in ["check", "run"] {
            let error = run(root, &[mode, "Probe.terls"], false);
            assert!(
                error.contains("Dynamic")
                    && error.contains("Probe.terls:3:")
                    && !error.contains("native_ir.")
                    && !error.contains("managed_execution."),
                "{mode}: {source}\n{error}"
            );
        }
    }
    fs::write(
        root.join("Probe.terls"),
        r#"import std.core.Unit.
keep[T](value: T): T -> value.
open(value: Dynamic): Dynamic -> keep(value).
apply(f: (Int) -> Int): Int -> f(41).
inc(x: Int): Int -> x + 1.
assert(open(42) == 42); assert(apply(inc) == 42); Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Probe.terls"], true);
    }
}

#[test]
fn dynamic_arguments_cannot_select_concrete_overloads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // With two arguments the old native scorer tied. With three it silently
    // preferred the concrete overload even though the checker ruled it out.
    fs::write(
        root.join("Overloads.terls"),
        r#"import std.core.Unit.
pick(x: Int, y: Int): Int -> 10.
pick(x: Dynamic, y: Dynamic): Int -> 20.
pick(x: Dynamic, y: Dynamic, z: Dynamic): Int -> 30.
pick(x: Int, y: Int, z: Int): Int -> 40.
pair(x: Dynamic, y: Int): Int -> pick(x, y).
triple(x: Dynamic, y: Int, z: Int): Int -> pick(x, y, z).
assert(pair(1, 2) == 20); assert(triple(1, 2, 3) == 30); Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Overloads.terls"], true);
    }
}

#[test]
fn nested_open_inputs_keep_independent_storage_positions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Storage.terl"),
        r#"module provider.Storage.
pub nested(xs: List[List[Dynamic]]): Int ->
    case xs { [[x | _] | _] where is_type(x, Int) -> x; _ -> 0 }.
pub pair(xs: {Dynamic, Dynamic}): Int ->
    case xs {
        {x, y} where is_type(x, Int) -> x;
        {x, y} where is_type(y, Int) -> y;
        _ -> 0
    }.
pub numeric(xs: List[Number]): Bool ->
    case xs { [value | _] -> value > 0; _ -> false }.
pub terms(xs: List[Term]): Bool ->
    case xs { [] -> false; [_ | _] -> true }.
pub keep[T](x: T, values: List[Dynamic]): T -> x.
"#,
    )
    .unwrap();
    let consumer = "src/provider/StorageTest.terl";
    fs::write(
        root.join(consumer),
        r#"module provider.StorageTest.
import provider.Storage.{nested, pair, numeric, terms, keep}.
@test
pub verify(): Bool ->
    nested([[42]]) == 42 and nested([["two"]]) == 0
        and pair({3, "two"}) == 3 and pair({"one", 2}) == 2
        and numeric([1, 2]) and numeric([-2.5]) == false
        and terms([]) == false and terms([true])
        and keep[Int](10, ["text"]) == 10 and keep[String]("word", [1]) == "word".
"#,
    )
    .unwrap();
    run(root, &["check", consumer], true);
    run(root, &["test", consumer], true);
    run(
        root,
        &[
            "test",
            consumer,
            "--coverage",
            "--coverage-source",
            consumer,
            "--coverage-source",
            "src/provider/Storage.terl",
            "--coverage-threshold",
            "100",
        ],
        true,
    );
}

#[test]
fn dynamic_guards_supply_only_prior_branch_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"import std.core.Unit.
read(value: Dynamic): Int ->
    case value {
        i where is_type(i, Int) and i + 1 > 0 -> i;
        _ -> 0
    }.
select(i: Dynamic): Int ->
    if { is_type(i, Int) and i + 1 > 0 -> i; _ -> 0 }.
number(i: Number): Int ->
    if { is_type(i, Int) and i + 1 > 0 -> i; _ -> 0 }.
assert(number(42) == 42); assert(number(3.5) == 0);
assert(read(42) == 42); assert(read("other") == 0);
assert(select(42) == 42); assert(select("other") == 0); Unit.
"#;
    let guard = "is_type(i, Int) and i + 1 > 0";
    for replacement in [
        "i + 1 > 0 and is_type(i, Int)",
        "is_type(i, Int) or true",
        "i > 0",
    ] {
        for program in [
            source.replacen(guard, replacement, 1),
            source
                .replace(guard, replacement)
                .replacen(replacement, guard, 1),
        ] {
            fs::write(root.join("Guard.terls"), &program).unwrap();
            for mode in ["check", "run"] {
                let error = run(root, &[mode, "Guard.terls"], false);
                assert!(
                    error.contains("Dynamic")
                        && error.contains("Guard.terls:")
                        && !error.contains("native_ir."),
                    "{program}\n{error}"
                );
            }
        }
    }
    let extended = source
        .replace("select(i: Dynamic)", "select(i: Dynamic, enabled: Bool)")
        .replace("select(42)", "select(42, true)")
        .replace("select(\"other\")", "select(\"other\", true)")
        .replacen("if { is_type", "if { enabled and is_type", 1)
        .replace("if { is_type", "if { true and is_type");
    let extended = format!(
        "{}assert(select(42, false) == 0); assert(select({{4, 5}}, true) == 0); assert(read([41]) == 0); Unit.\n",
        extended.strip_suffix("Unit.\n").unwrap()
    );
    for program in [source, &extended] {
        fs::write(root.join("Guard.terls"), program).unwrap();
        for mode in ["check", "run"] {
            run(root, &[mode, "Guard.terls"], true);
        }
    }
}

#[test]
fn imported_open_aliases_preserve_shadowing_under_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Values.terl"),
        r#"module provider.Values.
pub constant(value: Dynamic): Int -> 3.
pub inc(value: Int): Int -> value + 1.
"#,
    )
    .unwrap();
    let caller = "src/provider/CallsTest.terl";
    fs::write(
        root.join(caller),
        r#"module provider.CallsTest.
import provider.Values.{constant as handle, inc}.
apply(f: (Int) -> Int): Int -> f(20).
shadow(handle: (Int) -> Int): Int ->
    let local = handle;
    apply(local).
@test
pub saved(): Bool ->
    let local = handle;
    let alias = local;
    apply(alias) == 3 and local(42) == 3 and alias("other") == 3 and shadow(inc) == 21.
"#,
    )
    .unwrap();
    let ordinary = run(root, &["test", caller], true);
    assert!(ordinary.contains("test saved ... ok"), "{ordinary}");
    let covered = run(
        root,
        &["test", caller, "--coverage", "--coverage-source", caller],
        true,
    );
    assert!(covered.contains("test saved ... ok"), "{covered}");
}

#[test]
fn constructor_clauses_share_one_declaration_and_keep_their_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"import std.core.Unit.
struct Parcel { id: Int }.
constructor Parcel {
    (id: Int): Parcel -> Parcel { id: id };
    (size: Int, extra: Int): Parcel -> Parcel { id: size + extra }
}.
assert(Parcel(6).id == 6); assert(Parcel(4, 5).id == 9); Unit.
"#;
    let file = "Construct.terls";
    fs::write(root.join(file), source).unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, file], true);
    }
    let split = source.replace("};\n    (size", "} }.\nconstructor Parcel { (size");
    let same_arity = split
        .replace(", extra: Int", "")
        .replace("size + extra", "size")
        .replace("Parcel(4, 5)", "Parcel(9)");
    for program in [split, same_arity] {
        fs::write(root.join(file), program).unwrap();
        for mode in ["check", "run"] {
            let error = run(root, &[mode, file], false);
            assert!(
                error.contains("duplicate constructor declaration `Parcel`")
                    && error.contains("Construct.terls:")
                    && !error.contains("native_ir."),
                "{error}"
            );
        }
    }
}

#[test]
fn guarded_boolean_values_preserve_short_circuit_order() {
    let dir = tempfile::tempdir().unwrap();
    let file = "Logical.terls";
    fs::write(
        dir.path().join(file),
        r#"import std.core.Unit.
import std.io.Console.{println}.

struct Sample { flag: Bool }.
mark(label: String): Bool -> let _printed = println(label); true.
positive(i: Dynamic): Bool -> is_type(i, Int) and i + 1 > 0.
nested(i: Dynamic): Bool -> (is_type(i, Int) and i + 1 > 0) or false.
read(value: Dynamic, flag: Int): Int ->
    case value {
        i where flag > 0 and is_type(i, Int) and i + 1 > 0 -> i;
        _ -> 0
    }.
select(i: Dynamic, skip: Bool): Int ->
    if {
        skip -> 7;
        mark("before") and is_type(i, Int) and mark("inside") and i + 1 > 0 -> i;
        _ -> 0
    }.

assert(positive(2)); assert(positive("abc") == false);
assert(nested(2)); assert(nested(Sample(flag = true)) == false);
assert(read(1, 1) == 1); assert(read("other", 1) == 0);
assert(read(Unit, 1) == 0); assert(read(Sample(flag = false), 1) == 0);
assert(select("other", true) == 7); assert(select("other", false) == 0);
assert(select(9, false) == 9); Unit.
"#,
    )
    .unwrap();
    run(dir.path(), &["check", file], true);
    let output = run(dir.path(), &["run", file], true);
    assert_eq!(output, "before\nbefore\ninside\n");
}

#[test]
fn nested_imported_guards_require_explicit_type_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    let file = "src/provider/ShapesTest.terl";
    fs::write(
        root.join(file),
        r#"module provider.ShapesTest.
import provider.Shapes.{Tagged as Success}.
read(input: Dynamic): Int ->
    case input { Success(value) -> value; _ -> 0 }.
@test
pub saved(): Bool ->
    read({Atom["ok"], 2}) == 2 and read({Atom["ok"], -1}) == 0
        and read({Atom["ok"], "other"}) == 0.
"#,
    )
    .unwrap();
    let provider = r#"module provider.Shapes.
pub shape Positive(value) = value where is_type(value, Int) and value > 0.
pub shape Tagged(value) = {Atom["ok"], Positive(value)}.
"#;
    fs::write(
        src.join("Shapes.terl"),
        provider.replace("is_type(value, Int) and ", ""),
    )
    .unwrap();
    for mode in ["check", "test"] {
        let diagnostic = run(root, &[mode, file], false);
        assert!(
            diagnostic.contains("Dynamic") && !diagnostic.contains("native_ir."),
            "{diagnostic}"
        );
    }
    fs::write(src.join("Shapes.terl"), provider).unwrap();
    run(root, &["check", file], true);
    run(root, &["test", file], true);
    run(
        root,
        &["test", file, "--coverage", "--coverage-source", file],
        true,
    );
}

#[test]
fn ordering_requires_a_shared_scalar_domain_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let file = "Order.terls";
    for (ty, expr, value) in [
        ("Dynamic", "i > 0", "\"abc\""),
        ("Dynamic", "0 < i", "\"abc\""),
        ("Dynamic", "i <= i", "{2, 1}"),
        ("Term", "i >= 0", "\"abc\""),
        ("List[Int]", "i < i", "[2]"),
        ("{flag: Bool}", "i > i", "{flag: true}"),
        ("Sample", "i >= i", "Sample(flag = true)"),
        ("{Int, Int}", "i < i", "{2, 1}"),
        ("Array[2, Int]", "i <= i", "#[2, 1]"),
        ("Int | String", "i < i", "\"abc\""),
        ("T", "i > i", "{2, 1}"),
    ] {
        let generic = if ty == "T" { "[T]" } else { "" };
        let source = format!(
            r#"import std.core.Unit.
import std.collections.List.
struct Sample {{ flag: Bool }}.
ordered{generic}(i: {ty}): Bool -> {expr}.
let _result = ordered({value}); Unit.
"#
        );
        fs::write(dir.path().join(file), &source).unwrap();
        for mode in ["check", "run"] {
            let diagnostic = run(dir.path(), &[mode, file], false);
            assert!(
                diagnostic.contains("ordered comparison") && !diagnostic.contains("native_ir."),
                "{source}\n{diagnostic}"
            );
        }
    }
    fs::write(
        dir.path().join(file),
        r#"import std.core.Unit.
type Count = Int.
positive(i: Count): Bool -> 0 < i and i > 0.
fraction(i: Number): Bool -> 0 < i and i > 0.
same(i: Atom): Bool -> i <= i.
assert(positive(2)); assert(fraction(1.5)); assert(fraction(3));
assert(same(Atom["ok"])); assert("b" > "a"); assert(true >= false);
assert(Unit <= Unit); assert([1, 2] == [1, 2]); Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(dir.path(), &[mode, file], true);
    }
}

#[test]
fn numeric_unions_preserve_finite_domains_and_runtime_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let file = "Numeric.terls";
    let source = r#"import std.core.Unit.
type Numeric = Int | Float.
type Choice = 1 | 2.
positive(i: Numeric): Bool -> i > 0.
label(i: 1 | 2): Int -> case i { 1 -> 101; 2 -> 102 }.
finite(i: Choice): Bool -> i > 0.
select(i: Float | Int): Int ->
    case i { x where is_type(x, Int) -> x; _ -> 0 }.
echo(i: Int | Float): Int | Float -> i.
assert(positive(2)); assert(positive(-1.25) == false);
assert(label(1) == 101); assert(label(2) == 102); assert(finite(2));
assert(select(7) == 7); assert(select(1.25) == 0);
assert(echo(7) == 7); assert(echo(1.25) == 1.25); Unit.
"#;
    for (program, expected) in [
        (source.replace("label(1)", "label(3)"), "type_mismatch"),
        (source.replace("; 2 -> 102", ""), "non-exhaustive"),
    ] {
        fs::write(dir.path().join(file), program).unwrap();
        let error = run(dir.path(), &["check", file], false);
        assert!(error.contains(expected), "{error}");
    }
    fs::write(dir.path().join(file), source).unwrap();
    run(dir.path(), &["check", file], true);
    let output = run(dir.path(), &["emit-core", file], true);
    let document: serde_json::Value = serde_json::from_str(&output).unwrap();
    let functions = document["core"]["functions"].as_array().unwrap();
    for name in ["label", "select"] {
        let function = functions.iter().find(|f| f["name"] == name).unwrap();
        let arms = function["params"][0]["core_ty"]["Union"]
            .as_array()
            .unwrap();
        if name == "label" {
            assert_eq!(
                arms,
                &vec![
                    serde_json::json!({"IntLiteral": 1}),
                    serde_json::json!({"IntLiteral": 2})
                ]
            );
        } else {
            assert_eq!(
                arms,
                &vec![serde_json::json!("Float"), serde_json::json!("Int")]
            );
        }
    }
    run(dir.path(), &["run", file], true);
}

#[test]
fn integer_singletons_keep_overload_identity_until_storage_selection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    let provider = "src/provider/Numbers.terl";
    let consumer = "src/provider/NumbersTest.terl";
    let declarations = r#"
pub pick(n: 1): Int -> 10.
pub pick(n: 2): Int -> 20.
pub classify(n: 1 | 3): Int -> 30.
pub classify(n: 2 | 4): Int -> 40.
"#;
    fs::write(
        src.join("Numbers.terl"),
        format!("module provider.Numbers.\n{declarations}"),
    )
    .unwrap();
    let core = run(root, &["emit-core", provider], true);
    let report: serde_json::Value = serde_json::from_str(&core).unwrap();
    let functions = report["core"]["functions"].as_array().unwrap();
    let mut values = functions
        .iter()
        .filter(|f| f["name"] == "pick")
        .map(|f| f["params"][0]["core_ty"]["IntLiteral"].as_i64().unwrap())
        .collect::<Vec<_>>();
    values.sort_unstable();
    assert_eq!(values, [1, 2]);
    for functions in [declarations, "import provider.Numbers.{pick, classify}."] {
        let program = format!(
            r#"module provider.NumbersTest.
{functions}
forward(n: 2): Int -> pick(n).
@test
pub verify(): Bool ->
    let one = 1;
    pick(one) == 10 and pick(2) == 20 and forward(2) == 20
        and classify(3) == 30 and classify(4) == 40.
"#
        );
        for invalid in [
            program.replace("pick(one)", "pick(3)"),
            program.replace("forward(n: 2)", "forward(n: Int)"),
        ] {
            fs::write(root.join(consumer), invalid).unwrap();
            let error = run(root, &["check", consumer], false);
            assert!(
                error.contains("no overload") && !error.contains("native_ir."),
                "{error}"
            );
        }
        fs::write(root.join(consumer), program).unwrap();
        run(root, &["check", consumer], true);
        run(root, &["test", consumer], true);
    }
}

#[test]
fn imported_overloads_preserve_visibility_through_native_selection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    // Private signatures deliberately score higher than the public alternatives.
    let private = r#"
pick(n: Int): Int -> 0.
pair(n: {Int, Int}): Int -> 0.
items(n: List[Int]): Int -> 0.
local(n: Int): Int -> n + 2.
"#;
    let public = r#"
pub pick(n: Number): Int -> 42.
pub pick(n: String): Int -> 7.
pub pair(n: {Number, Int}): Int -> 42.
pub items(n: Dynamic): Int -> 42.
pub local(n: Bool): Int -> 1.
pub from_owner(): Int -> local(40).
"#;
    for (first, second) in [(private, public), (public, private)] {
        fs::write(
            src.join("Choices.terl"),
            format!("module provider.Choices.\n{first}\n{second}"),
        )
        .unwrap();
        for program in [
            r#"import std.core.Unit.
import provider.Choices.{pick as choose, pair, items, from_owner}.
assert(choose(1) == 42);
assert(choose("x") == 7);
assert(pair({1, 2}) == 42);
assert(items([1]) == 42);
assert(from_owner() == 42);
Unit."#,
            r#"import std.core.Unit.
import provider.Choices.
assert(Choices.pick(1) == 42);
Unit."#,
        ] {
            fs::write(root.join("Choice.terls"), program).unwrap();
            for mode in ["check", "run"] {
                run(root, &[mode, "Choice.terls"], true);
            }
        }
        fs::write(
            root.join("Choice.terls"),
            "import std.core.Unit. import provider.Choices.{local}. let n = local(1); Unit.",
        )
        .unwrap();
        for mode in ["check", "run"] {
            let error = run(root, &[mode, "Choice.terls"], false);
            assert!(
                error.contains("expected: Bool") && !error.contains("native_ir."),
                "{error}"
            );
        }
    }
}

#[test]
fn branch_alternatives_survive_overload_selection_before_layout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Choices.terl"),
        r#"module provider.Choices.
pub pick(n: 1 | 3 | 5): Int -> 42.
pub pick(n: 2 | 4): Int -> 0.
pub pair(n: {1 | 3, Int}): Int -> 42.
pub pair(n: {2 | 4, Int}): Int -> 0.
pub whole(n: {1, Int} | {3, Int}): Int -> 42.
pub whole(n: {2, Int} | {4, Int}): Int -> 0.
pub mixed(n: 1 | String): Int -> 42.
pub mixed(n: 2 | Float): Int -> 0.
pub scalar(n: Int): Int -> n.
pub scalar(n: String): Int -> 0.
"#,
    )
    .unwrap();
    let program = r#"import provider.Choices.{pick, pair, whole, mixed, scalar}.
import std.core.Unit.
forward(n: 1 | 3): Int -> pick(n).
valid(b: Bool): Bool ->
    let value = if { b -> 1; _ -> 3 };
    pick(value) == 42
        and pick(case b { true -> 3; false -> 1 }) == 42
        and pair({value, 0}) == 42
        and whole(if { b -> {1, 0}; _ -> {3, 0} }) == 42
        and mixed(if { b -> 1; _ -> "word" }) == 42
        and scalar(value) == value.
assert(valid(true)); assert(valid(false)); assert(forward(3) == 42); Unit.
"#;
    let input = root.join("Choice.terls");
    for invalid in [
        program.replace("pick(value)", "pick(if { b -> 1; _ -> 4 })"),
        program.replace("3; false -> 1", "3; false -> 2"),
    ] {
        fs::write(&input, invalid).unwrap();
        let error = run(root, &["check", "Choice.terls"], false);
        assert!(
            error.contains("no overload") && !error.contains("native_ir."),
            "{error}"
        );
    }
    fs::write(input, program).unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Choice.terls"], true);
    }
}

#[test]
fn collection_overloads_follow_checked_element_domains() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src = provider_project(root);
    fs::write(
        src.join("Sequences.terl"),
        r#"module provider.Sequences.
pub items(n: List[Int]): Int -> 42.
pub items(n: List[1 | 3]): Int -> 0.
pub fixed(n: Array[1, 1 | 3]): Int -> 0.
pub fixed(n: Array[1, Int]): Int -> 42.
pub cons(n: List[Int]): Int -> 42.
pub cons(n: List[String]): Int -> 0.
pub mixed(n: List[Int | String]): Int -> 42.
pub mixed(n: List[Bool | Float]): Int -> 0.
pub pair(n: Array[2, Int | String]): Int -> 42.
pub pair(n: Array[2, Bool | Float]): Int -> 0.
pub nested(n: List[List[Int] | List[String]]): Int -> 42.
pub nested(n: List[Bool | Float]): Int -> 0.
pub tuples(n: List[{Int, String} | {String, Int}]): Int -> 42.
pub tuples(n: List[Bool | Float]): Int -> 0.
pub numeric(n: List[Int | Float]): Int ->
    case n { [v | _] where is_type(v, Int) -> v; _ -> 0 }.
pub numeric(n: List[String | Bool]): Int -> 0.
"#,
    )
    .unwrap();
    let program = r#"import provider.Sequences.{items, fixed, cons, mixed, pair, nested, tuples, numeric}.
import std.core.Unit.
assert(items([1]) == 42);
assert(items([1 | [3]]) == 42);
assert(fixed(#[1]) == 42);
assert(cons([3 | []]) == 42);
assert(cons(["word" | []]) == 0);
assert(mixed([1, "word"]) == 42);
assert(mixed(["word", 1]) == 42);
assert(mixed([true, 2.0]) == 0);
assert(pair(#[1, "word"]) == 42);
assert(nested([[1], ["word"]]) == 42);
assert(tuples([{1, "word"}, {"word", 1}]) == 42);
assert(numeric([42, 2.0]) == 42);
assert(numeric([2.0, 42]) == 0);
Unit.
"#;
    let input = root.join("Sequence.terls");
    fs::write(&input, program.replace("[1, \"word\"]", "[1, true]")).unwrap();
    let error = run(root, &["check", "Sequence.terls"], false);
    assert!(
        error.contains("no overload") && !error.contains("native_ir."),
        "{error}"
    );
    fs::write(input, program).unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Sequence.terls"], true);
    }
}

#[path = "clause_signatures/value_domains.rs"]
mod value_domains;

#[path = "clause_signatures/script_patterns.rs"]
mod script_patterns;
