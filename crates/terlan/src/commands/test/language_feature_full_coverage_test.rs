//! Runs the compiler's own source corpus through the normal VM test command.

use crate::support::test_fs::{repo_root, TestDirectory};
use crate::{CliCommand, CliState};
use std::process::ExitCode;

/// The coverage matrices check declared anchors. Require executable behavior
/// for every positive file, including new files added outside the corpus.
#[test]
fn source_programs_execute_on_the_vm() {
    let root = repo_root();
    let mut corpus = Vec::new();
    for suite in [
        "tests/language",
        "tests/types",
        "tests/binary",
        "tests/operator",
        "tests/comparison",
        "tests/pattern",
        "tests/template",
        "tests/test_model/positive",
        "std/core",
        "std/collections",
        "std/vm/BytesTest.terl",
        "std/vm/BitStringTest.terl",
        "std/vm/TaskTest.terl",
        // The lifetime test starts a POSIX child and checks it with signal zero.
        #[cfg(unix)]
        "std/vm/PortTest.terl",
        "std/service/ServiceFoundationTest.terl",
        "std/test/GenTest.terl",
        "std/test/PropertyTest.terl",
        "std/time",
        "std/binary",
        "std/crypto/HashTest.terl",
        "std/http/ResponseTest.terl",
    ] {
        let path = root.join(suite);
        if path.is_dir() {
            super::collect_test_files(&path, &mut corpus).expect("discover VM test files");
        } else {
            assert!(path.is_file(), "missing suite {}", path.display());
            corpus.push(path);
        }
    }
    for matrix in [
        "language_feature_coverage_matrix.json",
        "operator_coverage_matrix.json",
        "pattern_matching_support_matrix.json",
    ] {
        let path = root.join("docs/compiler/type_spec").join(matrix);
        let contents =
            std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        let matrix: serde_json::Value = serde_json::from_slice(&contents).expect("coverage matrix");
        let files = matrix["positive_test_files"]
            .as_array()
            .expect("positive test files");
        assert!(
            !files.is_empty(),
            "{} has no positive test files",
            path.display()
        );
        for file in files {
            let file = root.join(file.as_str().expect("test file path"));
            assert!(
                file.is_file() && super::is_test_source_path(&file.to_string_lossy()),
                "invalid test file {}",
                file.display()
            );
            corpus.push(file);
        }
    }
    corpus.sort();
    corpus.dedup();
    assert!(!corpus.is_empty());

    // Balance independent images by module count. Never split one project
    // between workers or let workers share mutable output and cache paths.
    let mut groups = super::suite::group_test_files(corpus);
    groups.sort_by_key(|(_, files)| std::cmp::Reverse(files.len()));
    let workers = crate::compiler_workers::limit(groups.len(), 3);
    let mut batches = vec![Vec::new(); workers];
    for (_, files) in groups {
        batches
            .iter_mut()
            .min_by_key(|batch| batch.len())
            .unwrap()
            .extend(files);
    }
    crate::compiler_workers::for_each_mut("source-to-vm", &mut batches, workers, |files| {
        let output = TestDirectory::new("language-features", "source-to-vm");
        let mut args = vec!["--target".to_owned(), "terlan-vm".to_owned()];
        args.extend(files.iter().map(|file| file.display().to_string()));
        let status = super::run(
            CliCommand {
                verb: Some("test".into()),
                args,
            },
            CliState {
                out_dir: output.join("out"),
                cache_dir: Some(output.join("cache")),
                ..CliState::default()
            },
        );
        if status != ExitCode::SUCCESS {
            return Err(format!("VM corpus failed for {files:?}"));
        }
        Ok(())
    })
    .expect("execute every VM suite");
}

/// Check every discovered type case against the entry actually run in the VM.
/// Generic helpers and exact forwarders can be specialized away, so their
/// source names need not survive as individual native functions.
#[test]
fn type_cases_enter_their_own_compiled_functions() {
    let mut files = Vec::new();
    super::collect_test_files(&repo_root().join("tests/types"), &mut files)
        .expect("discover type suites");
    assert!(!files.is_empty());
    files.push(repo_root().join("tests/fixtures/valued-identity/tests/owner/ImportedTest.terl"));
    files.sort();
    for path in files {
        check_type_suite(&path);
    }
}

pub(super) fn check_type_suite(path: &std::path::Path) {
    use crate::runtime::native_image::debug::tvm_debug_source_sha256;
    use crate::terlan_syntax::parse_module_as_syntax_output;

    let source = std::fs::read_to_string(path).unwrap();
    let formatted =
        crate::terlan_syntax::format_validated_source_module(&source).expect("format type cases");
    assert_eq!(formatted, source, "the executed type cases must round-trip");
    let digest = tvm_debug_source_sha256(source.as_bytes());
    let module = parse_module_as_syntax_output(&source).expect("type case syntax");
    let expected = super::discover_tests(&module).expect("valid type cases");
    assert!(!expected.is_empty());
    let dir = TestDirectory::new("language-features", "type-cases");
    let manifest = dir.join("results.json");
    let status = super::run(
        CliCommand {
            verb: Some("test".into()),
            args: vec![
                path.display().to_string(),
                "--target".into(),
                "terlan-vm".into(),
                "--coverage-source".into(),
                path.display().to_string(),
                "--coverage-threshold".into(),
                "100".into(),
                "--emit-test-result-manifest".into(),
                manifest.display().to_string(),
            ],
        },
        CliState {
            out_dir: dir.join("out"),
            cache_dir: Some(dir.join("cache")),
            ..CliState::default()
        },
    );
    assert_eq!(status, ExitCode::SUCCESS, "{}", path.display());
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    assert_eq!(report["target"], "terlan-vm");
    assert_eq!(report["passed"], expected.len());
    assert_eq!(report["failed"], 0);
    assert_eq!(report["not_executed"], 0);
    let functions = report["native_callable_evidence"]["declarations"]
        .as_array()
        .unwrap();
    let tests = report["tests"].as_array().unwrap();
    assert_eq!(tests.len(), expected.len());
    for test in expected {
        let case = tests
            .iter()
            .find(|case| case["name"] == test.name)
            .unwrap_or_else(|| panic!("missing {}", test.name));
        assert_eq!(case["status"], "passed", "{}", test.name);
        let entered = case["entered_native_callables"].as_array().unwrap();
        assert!(
            functions.iter().any(|entry| {
                entry["module"] == report["module_name"]
                    && entry["function"] == test.name
                    && entry["source_sha256"] == digest
                    && entered.contains(&entry["callable_id"])
            }),
            "no matching VM entry for {}",
            test.name
        );
    }
}

/// A failed build alone could hide an unrelated lowering error. Require the
/// intended type diagnostic as well as rejection by the executable test path.
#[test]
fn invalid_contracts_stop_before_vm_execution() {
    use crate::terlan_hir::{
        checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
    };
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::{type_check_syntax_module_output, DiagSeverity};

    let blanket = "pub trait Portable[T] { (value: T) measure(): Int. }.\npub impl Portable for T { (value: T) measure(): Int -> 42. }.\npub struct LocalOnly { value: Int }.\n";
    let direct = format!("{blanket}pub impl not Portable[LocalOnly].\ninvalid(value: LocalOnly): Int -> value.measure().");
    let forwarded = format!("{blanket}pub impl not Portable[LocalOnly].\nuse_value[T: Portable](value: T): Int -> value.measure().\ninvalid[T](value: T): Int -> use_value(value).");
    let callback = format!("{blanket}pub impl not Portable[LocalOnly].\nuse_value[T: Portable](value: T): Int -> value.measure().\napply[T](value: T, f: (T) -> Int): Int -> f(value).\ninvalid(value: LocalOnly): Int -> apply(value, use_value).");
    let nested = format!("{blanket}pub struct Box[T] {{ item: T }}.\npub impl not Portable[Box[LocalOnly]].\ninvalid[T](value: T): Int -> (Box {{item: value}}).measure().");
    let carry = "pub trait Carry[T] { (value: T) carry[Item](item: Item): Item. }.\n";
    let explicit = |method: &str| {
        format!(
            "{carry}pub struct Reading {{ n: Int }}.\npub impl Carry for Reading {{ {method} }}."
        )
    };
    let declared = |method: &str| {
        format!("{carry}pub struct Reading implements Carry[Reading] {{ n: Int }}.\npub {method}")
    };
    let extra = "(value: Reading) carry[Item, More](item: Item): Item -> item.";
    let stronger = "(value: Reading) carry[Element: Carry](item: Element): Element -> item.";
    let mutable = "(value: Reading) carry[Item](mut item: Item): Item -> item.";
    for (body, expected, actual) in [
        (direct.as_str(), "explicitly denied", "Portable[LocalOnly]"),
        (&explicit(extra), "carry", "expects 1 method type parameter"),
        (&declared(extra), "carry", "expects 1 method type parameter"),
        (&explicit(stronger), "additional bound", "Carry"),
        (&declared(stronger), "additional bound", "Carry"),
        (&explicit(mutable), "carry", "must be immutable"),
        (&declared(mutable), "carry", "must be immutable"),
        (&explicit("(mut value: Reading) carry[Item](item: Item): Item -> item."), "parameter 1", "must be immutable"),
        (&explicit("(value: String) carry[Item](item: Item): Item -> item."), "Reading", "declared as `T`"),
        (
            "pub trait Hold[T] { (value: T) hold[Item](item: Item): Item. }.\npub struct Box[Element] { data: Element }.\npub impl Hold for Box[Element] { (value: Box[Element]) hold[Element](item: Element): Element -> item. }.",
            "shadows an implementation parameter",
            "Element",
        ),
        (callback.as_str(), "explicitly denied", "Portable[LocalOnly]"),
        (forwarded.as_str(), "expected trait bound", "Portable["),
        (nested.as_str(), "expected trait bound", "Portable[Box["),
        (
            "import std.vm.Process.{ActorMessage, Process as Handle}.\nimport std.vm.{Message, Process}.\npub struct LocalOnly { value: Int }.\npub impl not ActorMessage[LocalOnly].\ninvalid[T](p: Handle[T], value: T): Unit -> Process.send[T](p, Message.wrap[T](value)).",
            "expected trait bound",
            "ActorMessage[",
        ),
        (
            "import std.vm.Cluster.{Session, SendAcrossNode, SendResult, send}.\npub struct LocalOnly { value: Int }.\npub impl not SendAcrossNode[LocalOnly].\ninvalid[T](session: Session, value: T): SendResult -> session.send(\"test\", value).",
            "expected trait bound",
            "SendAcrossNode[",
        ),
        (
            "import std.vm.PersistentActor.{ActorId, SchemaId, SnapshotPlan, snapshot}.\ninvalid[T](actor: ActorId, schema: SchemaId, value: T): SnapshotPlan -> actor.snapshot(schema, 1, value).",
            "non_persistable_state",
            "missing Persistable evidence",
        ),
        (
            "import std.vm.PersistentActor.{ActorId, SchemaId, SnapshotPlan, snapshot}.\npub struct Envelope[T] { items: List[T] }.\ninvalid[T](actor: ActorId, schema: SchemaId, value: Envelope[T]): SnapshotPlan -> actor.snapshot(schema, 1, value).",
            "non_persistable_state",
            "missing Persistable evidence",
        ),
        (
            "pub trait First[Item] extends Second[Item] { (value: Item) foo(): Int. }.\npub trait Second[Payload] extends First[Payload] { (value: Payload) bar(): Int. }.",
            "cyclic inheritance",
            "First",
        ),
        (
            "pub trait Check[A] { (value: A) agrees(other: A): Bool. }.\npub trait Test[B] extends Check[B] { (value: B) valid(): Bool. }.\npub struct Reading { n: Int }.\npub impl Test for Reading { (value: Reading) agrees(other: String): Bool -> true. (value: Reading) valid(): Bool -> true. }.",
            "method `agrees` parameter 2",
            "Reading",
        ),
        (
            "pub trait Compare[T] { (value: T) before(other: T): Bool. }.\ninvalid[A: Compare, B: Compare](a: A, b: B): Bool -> a.before(b).",
            "Compare",
            "before",
        ),
        (
            "pub trait Compare[T] { (value: T) before(other: T): Bool. }.\nordered[T: Compare](a: T, b: T): Bool -> a.before(b).\ninvalid[A: Compare, B](a: A, b: B): Bool -> ordered(b, b).",
            "expected trait bound",
            "Compare",
        ),
        (
            "choose[T](a: T, b: T): T -> a.\ninvalid[A, B](a: A, b: B): A -> let unused = choose(a, b); a.",
            "generic parameters",
            "independent",
        ),
        (
            "only(value: Int): Int -> value.\ninvalid[A](value: A): Int -> only(value).",
            "generic parameter",
            "Int",
        ),
        (
            "only(value: Int): Int -> value.\ninvalid[A, B]({left, right}: A, other: B): Int -> only(other).",
            "generic parameter `B`",
            "Int",
        ),
        (
            "pub struct Pair[A, B] { first: A, second: B }.\npub constructor Pair[A, B] { (a: A, b: B): Pair[A, B] -> Pair {first: b, second: a} }.",
            "generic parameters",
            "independent",
        ),
        ("import std.core.Option.{Option, Some}.\nconvert[A, B](value: A, f: (A) -> B): B -> f(value).\ncheck(value: Option[String]): Bool -> value == Some(\"seven\").\ninvalid(): Bool -> convert(Some(7), check).", "some, Int", "some, Binary"),
        ("import std.core.Result.{Ok, Result}.\nconvert[A, B](value: A, f: (A) -> B): B -> f(value).\ninvalid(): Bool -> convert(Ok(7), (item: Result[String, Int]) -> item == Ok(\"seven\")).", "ok, Int", "ok, Binary"),
        ("invalid(v: Dynamic): String -> case v { x where is_type(x, Int) -> x; _ -> \"other\" }.", "Binary", "Int"),
        ("invalid(): Bool -> is_type(3, 5).", "Type", "5"),
        ("invalid(): Bool -> not_present(123).", "unknown function", "not_present/1"),
        ("import std.collections.Map.{ToMap}.\nimport std.collections.{Map, List}.\nimport std.core.Option.{Option}.\ninvalid(): Option[String] -> [{\"a\", 1}].to_map().get(\"a\").", "some, Binary", "some, Int"),
        ("import std.collections.Map.{ToMap}.\nimport std.collections.{Map, List}.\ninvalid(): Map[String, String] -> [{\"a\", 1}].to_map().", "expected Binary", "found Int"),
        ("type Mode: Int = ON = 1.\ninvalid(): Mode -> 1.", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("type Mode: Int = ON = 1.\ninvalid(row: {mode: Int}): Mode -> case row { {mode: x} -> x }.", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("type Mode: Int = ON = 1.\ninvalid(values: Array[2, Int]): Mode -> values[1].", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("type Mode: Int = ON = 1.\ntype Other: Int = STOP = 1.\ninvalid(values: {Other, Mode}): Mode -> values[0].", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("type Mode: Int = ON = 1.\nright[A, B](_a: A, b: B): B -> b.\ninvalid(): Mode -> right(Mode.ON, 1).", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("type Mode: Int = ON = 1.\nid[T](v: T): T -> v.\ninvalid(v: Dynamic): Mode -> id(v).", "IMPLICIT_VALUED_UNION_CONVERSION", "Mode"),
        ("invalid(n: Number): Int -> n.", "Int", "Number"),
        ("invalid(n: Number): Float -> n.", "Float", "Number"),
        ("only(n: Int): Int -> n.\ninvalid(n: Number): Int -> only(n).", "Int", "Number"),
        ("invalid(n: Number): Int -> n div 2.", "Int", "Number"),
        ("invalid(flag: Bool): Number -> if { flag -> 0.5; _ -> \"no\" }.", "Number", "Binary"),
        ("invalid(): Int -> {1, \"bad\"}[1].", "Int", "Binary"),
        ("invalid(): Int -> {1, 2}[2].", "out of bounds", "index 2"),
        ("invalid(n: Number): Int -> #[1, 2][n].", "Int", "Number"),
        ("invalid(): ((String) -> Int) -> (value) -> value div 2.", "Int", "Binary"),
        ("invalid(): Int -> [\"bad\"][0].", "Int", "Binary"),
        ("invalid(): Int -> {1, \"bad\"}[3 div 2].", "Int", "Binary"),
        ("invalid(): Int -> 42[0].", "IndexGet", "42"),
        ("invalid[T]({x, y}: T): Int -> x + y.", "Int", "Number"),
        ("overflow(value: 9_223_372_036_854_775_808): Int -> 3.", "invalid type signature", "overflow"),
        ("nested(value: List[9_223_372_036_854_775_808]): Int -> 3.", "invalid type signature", "nested"),
        ("invalid(call: (Int) -> Int, n: Number): Int -> call(n).", "Int", "Number"),
        ("invalid(): Int -> #[1].", "Int", "Array[1, Int]"),
        ("invalid(): Int -> #[1, 2][2].", "out of bounds", "Array[2, Int]"),
        ("take(v: Array[2, Int]): Int -> v[1].\ninvalid(): Int -> take(#[1, 2, 3]).", "Array[2, Int]", "Array[3, Int]"),
        ("only(value: 7): Int -> value.\ninvalid(n: Int): Int -> only(n).", "7", "Int"),
        ("invalid(n: Int): 7 -> n.", "7", "Int"),
        ("invalid(tag: Atom): Atom[\"ready\"] -> tag.", "ready", "Atom"),
        ("only(value: true): true -> value.\ninvalid(): Bool -> only(false).", "true", "false"),
        ("pub opaque type Box[T].\npub type Hidden = exists T. Box[T].\ntake(value: Box[Int]): Int -> 3.\ninvalid(value: Hidden): Int -> take(value).", "Box[Int]", "exists"),
        ("pub opaque type ClockEffect.\npure_call(f: (Int) -> Int): Int -> f(1).\ninvalid(f: Callable[{Int}, Int, Effects[ClockEffect]]): Int -> pure_call(f).", "EmptyEffects", "ClockEffect"),
    ] {
        let source = format!("module types.RejectedTest.\n{body}\n@test\npub unreachable_test(): Bool -> true.\n");
        let module = parse_module_as_syntax_output(&source).expect("valid test syntax");
        let interfaces = checked_in_std_interfaces_for_module(&module);
        let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
        let diagnostics = type_check_syntax_module_output(&module, &resolved);
        assert!(diagnostics.iter().any(|d| {
            matches!(d.severity, DiagSeverity::Error) && d.message.contains(expected) && d.message.contains(actual)
        }), "{body}: {diagnostics:?}");

        let dir = TestDirectory::new("language-features", "rejected-types");
        let path = dir.join("RejectedTest.terl");
        std::fs::write(&path, source).unwrap();
        let status = super::run(
            CliCommand {
                verb: Some("test".into()),
                args: vec![path.display().to_string(), "--target".into(), "terlan-vm".into()],
            },
            CliState {
                out_dir: dir.join("out"),
                cache_dir: Some(dir.join("cache")),
                ..CliState::default()
            },
        );
        assert_eq!(status, ExitCode::from(1), "{body}");
    }
}
