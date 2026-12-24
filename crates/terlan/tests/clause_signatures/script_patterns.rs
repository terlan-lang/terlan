//! Check standalone scripts with and without explicit standard imports.
use super::{fs, run};

#[test]
fn implicit_unit_patterns_match_filesystem_results_in_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let script = "UnitProbe.terls";
    fs::write(
        root.join(script),
        r#"import std.core.Result.{Ok}.
import std.io.{Directory, File}.
ready(): Bool ->
    when { Ok(Unit) <- Directory.create_all("target") } else { _ -> false };
    true.
assert(ready());
assert(ready());
assert(case File.write_text("target/check.txt", "ok") { Ok(Unit) -> true; _ -> false });
Unit.
"#,
    )
    .unwrap();
    run(root, &["check", script], true);
    assert!(!root.join("target").exists());
    run(root, &["run", script], true);
    assert_eq!(fs::read(root.join("target/check.txt")).unwrap(), b"ok");
}

#[test]
fn conditional_collection_commands_rebind_only_their_lexical_owners() {
    let dir = tempfile::tempdir().unwrap();
    let script = "Branches.terls";
    fs::write(
        dir.path().join(script),
        r#"import std.collections.{Map, Set}.
added(keys: Set[String], enabled: Bool): Bool ->
    let prior = keys;
    let done = if { enabled -> keys.add("a"); _ -> Unit };
    done == Unit and prior.size() == 0
        and keys.size() == (if { enabled -> 1; _ -> 0 }).
split(flag: Bool): Bool ->
    let keys = Set("base");
    let values = Map({1, "a"});
    let done = case flag { true -> keys.add("x"); false -> values.put(2, "b") };
    done == Unit and keys.contains("x") == flag and values.contains_key(2) == (not flag).
shadow(flag: Bool): Bool ->
    let keys = Set("base");
    let done = if {
        flag -> let keys = Set("local"); keys.add("other");
        _ -> keys.add("outer")
    };
    done == Unit and keys.contains("base") and keys.contains("outer") == (not flag)
        and not keys.contains("other").
assert(added(Set(),true)); assert(added(Set(),false));
assert(split(true)); assert(split(false));
assert(shadow(true)); assert(shadow(false));
Unit.
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(dir.path(), &[mode, script], true);
    }
}

#[test]
fn implicit_unit_patterns_respect_scrutinee_types_and_visible_constructors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, source) in [
        ("Implicit.terls", "same(value: Unit): Bool -> case value { Unit -> true; _ -> false }.\nassert(same(Unit)); Unit.\n"),
        ("Explicit.terls", r#"import std.core.Result.{Ok, Result}.
type Unit = {Atom["other"], Int}.
extract(value: Result[Unit, Int]): Int -> case value { Ok(Unit(n)) -> n; _ -> 0 }.
assert(extract(Ok(Unit(42))) == 42); Unit.
"#),
    ] {
        fs::write(root.join(name), source).unwrap();
        run(root, &["run", name], true);
    }
    for (name, payload, pattern) in [
        ("Mismatched.terls", "Int", "Unit"),
        ("Unknown.terls", "Unit", "Missing"),
    ] {
        let source = format!(
            "import std.core.Result.{{Ok, Result}}.\ninvalid(value: Result[{payload}, String]): Bool -> case value {{ Ok({pattern}) -> true; _ -> false }}.\nUnit.\n"
        );
        fs::write(root.join(name), source).unwrap();
        let error = run(root, &["check", name], false);
        assert!(
            error.contains(&format!("{name}:2:")) && error.contains(pattern),
            "{error}"
        );
    }
}

#[test]
fn implicit_unit_patterns_preserve_the_providers_return_type() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"import std.core.Result.{Ok}.
import std.io.Directory.
type Unit = {Atom["other"], Int}.
extract(value: Unit): Int -> case value { Unit(n) -> n; _ -> 0 }.
ready(): Bool -> case Directory.create_all("target") { Ok(Unit) -> true; _ -> false }.
assert(ready()); assert(extract(Unit(42)) == 42); Unit.
"#;
    fs::write(root.join("Shadow.terls"), source).unwrap();
    run(root, &["check", "Shadow.terls"], true);
    run(root, &["run", "Shadow.terls"], true);
    fs::write(
        root.join("Payload.terls"),
        source.replace("Ok(Unit) -> true", "Ok(Unit(n)) -> n == 7"),
    )
    .unwrap();
    let error = run(root, &["check", "Payload.terls"], false);
    assert!(
        error.contains("Payload.terls:5:") && error.contains("Ok(Unit(n))"),
        "{error}"
    );
}
