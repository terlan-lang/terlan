//! Check task payload identity at production, observation and overload selection.
use super::{fs, run, run_domains, write_provider, DOMAINS};

#[test]
fn suspended_completed_task_aliases_preserve_value_domains() {
    run_domains(
        r#"import std.core.Task.
import std.core.Result.{Ok}.
import std.vm.Process.
observe[T](task: Task[T], expected: T): Bool ->
    let alias = task;
    let _parked = Process.yield_now();
    alias.result() == Ok(expected) and task.result() == Ok(expected).
"#,
        |i| {
            format!(
                r#"let chosen = if {{ flag -> a; _ -> b }};
    Domains.scalar{i}(chosen) and observe(Task.done(chosen), chosen)"#
            )
        },
    );
}

#[test]
fn nested_completed_tasks_preserve_value_domains() {
    run_domains(
        r#"import std.core.Task.
import std.core.Result.{Ok}.
import std.vm.Process.
complete[T](value: T): Task[Task[T]] ->
    let _parked = Process.yield_now();
    Task.done(Task.done(value)).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    case complete(chosen).result() {{
        Ok(task) -> case task.result() {{
            Ok(value) -> Domains.scalar{i}(value) and value == chosen;
            _ -> false
        }};
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn typed_task_result_joins_preserve_value_domains() {
    run_domains(
        r#"import std.core.{Error, Result, Task}.
import std.core.Result.{Ok}.
observe[T](task: Task[T]): Result[T, Error] -> task.result().
equal[T](left: T, right: T): Bool -> left == right.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let observed = observe(Task.done(chosen));
    equal(Ok(chosen), observed) and equal(observed, Ok(chosen)) and
        (case observed {{ Ok(value) -> Domains.scalar{i}(value); _ -> false }})"#
            )
        },
    );
}

#[test]
fn task_payload_dispatch_respects_declared_and_explicit_domains() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from(
        "import provider.Domains.\nimport std.core.{Task, Unit}.\nimport std.core.Result.{Ok}.\n",
    );
    let mut tests = String::new();
    let module = root.join("src/provider/Domains.terl");
    let mut provider = fs::read_to_string(&module).unwrap();
    provider.insert_str(0, "import std.core.Task.\nimport std.collections.List.\n");
    for (index, (ty, _, _, _)) in DOMAINS.iter().enumerate() {
        provider.push_str(&format!(
            r#"pub completed{index}(value: {ty}): Task[{ty}] -> Task.done(value).
pub explicit{index}(value: {ty}): Task[{ty}] -> Task.done[{ty}](value).
"#
        ));
        source.push_str(&format!(
            r#"check{index}(flag: Bool): Bool ->
    let value = if {{flag -> Domains.left{index}(); _ -> Domains.right{index}()}};
    let task = if {{flag -> Domains.completed{index}(value); _ -> Domains.explicit{index}(value)}};
    case task.result() {{
        Ok(observed) -> Domains.scalar{index}(observed) and observed == value;
        _ -> false
    }}.
"#
        ));
        tests.push_str(&format!(
            "assert(check{index}(true)); assert(check{index}(false));\n"
        ));
    }
    fs::write(module, provider).unwrap();
    fs::write(root.join("Tasks.terls"), source + &tests + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Tasks.terls"], true);
    }
}

#[test]
fn widened_task_operands_keep_the_declared_overload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from("import std.core.{Task, Unit}.\nimport std.core.Result.{Ok}.\n");
    let mut checks = String::new();
    for ty in ["Number", "Term", "Dynamic"] {
        source.push_str(&format!(
            r#"select{ty}(v: Int): Bool -> false.
select{ty}(v: {ty}): Bool -> true.
make{ty}(value: {ty}): Task[{ty}] -> Task.done(value).
direct{ty}(): Bool ->
    case Task.done[{ty}](1).result() {{ Ok(value) -> select{ty}(value); _ -> false }}.
indirect{ty}(): Bool ->
    case make{ty}(1).result() {{ Ok(value) -> select{ty}(value); _ -> false }}.
"#
        ));
        checks.push_str(&format!("assert(direct{ty}()); assert(indirect{ty}());\n"));
    }
    fs::write(root.join("Widen.terls"), source + &checks + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Widen.terls"], true);
    }
}

#[test]
fn observing_a_completed_task_does_not_prefer_an_ambiguous_overload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from("import std.core.{Task, Unit}.\nimport std.core.Result.{Ok}.\n");
    for ty in ["Number", "Term", "Dynamic"] {
        source.push_str(&format!(
            r#"select{ty}(v: Int): Bool -> false.
select{ty}(v: {ty}): Bool -> true.
reject{ty}(input: Int): Bool ->
    case Task.done(input).result() {{ Ok(value) -> select{ty}(value); _ -> false }}.
"#
        ));
    }
    fs::write(root.join("Ambiguous.terls"), source + "Unit.\n").unwrap();
    let errors = run(root, &["check", "Ambiguous.terls"], false);
    for ty in ["Number", "Term", "Dynamic"] {
        assert!(
            errors.contains(&format!("ambiguous overload of select{ty} / 1")),
            "{errors}"
        );
    }
}

#[test]
fn incompatible_task_payloads_are_rejected_before_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from(
        "import provider.Domains.\nimport std.core.{Task, Unit}.\nimport std.core.Result.{Ok}.\n",
    );
    for index in 0..DOMAINS.len() {
        source.push_str(&format!(
            r#"bad{index}(): Bool ->
    case Task.done(Domains.left{index}()).result() {{
        Ok(value) -> Domains.reject(value);
        _ -> false
    }}.
"#
        ));
    }
    fs::write(root.join("Reject.terls"), source + "Unit.\n").unwrap();
    let errors = run(root, &["check", "Reject.terls"], false);
    assert_eq!(
        errors
            .matches("no overload of provider.Domains.reject / 1")
            .count(),
        DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn task_payloads_preserve_types_through_local_case_bindings() {
    let mut source = String::from(
        "import std.core.{Task, Result, Option}.\nimport std.core.Result.{Ok}.\nimport std.vm.{Process, Bytes, BitString}.\n",
    );
    for i in 0..DOMAINS.len() {
        let ty = super::caller_type(i);
        source.push_str(&format!(
            r#"later{i}(value: {ty}): Task[{ty}] ->
    let _parked = Process.yield_now();
    Task.done(value).
"#
        ));
    }
    run_domains(&source, |i| {
        let ty = super::caller_type(i);
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let direct = Task.done[{ty}](chosen);
    let pending = later{i}(chosen);
    let first = case direct.result() {{ Ok(item) -> Domains.scalar{i}(item) and item == chosen; _ -> false }};
    let second = case pending.result() {{ Ok(item) -> Domains.scalar{i}(item) and item == chosen; _ -> false }};
    first and second"#
        )
    });
}

#[test]
fn widened_completed_tasks_keep_scalar_and_managed_operands() {
    run_domains(
        r#"import std.core.Task.
import std.core.Result.{Ok}.
import std.vm.Process.
observe(first: Term, second: Dynamic): Bool ->
    let left = Task.done[Term](first);
    let right = Task.done[Dynamic](second);
    let _parked = Process.yield_now();
    case {left.result(), right.result()} {
        {Ok(a), Ok(b)} -> a == first and b == second and (a == b) == (first == second);
        _ -> false
    }.
"#,
        |_| {
            r#"let first = if {flag -> a; _ -> b};
    let second = if {flag -> b; _ -> a};
    observe(first, second)"#
                .into()
        },
    );
}
