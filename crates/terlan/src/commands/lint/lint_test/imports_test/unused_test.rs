use std::path::Path;

use super::super::lint_source;

/// Verifies unused selected value imports emit a stable diagnostic.
#[test]
fn lint_reports_unused_selected_value_import() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.{print, println}.

pub main(): Unit ->
    println("hello").
"#,
    );

    let rendered = diagnostics
        .iter()
        .map(super::super::super::render_diagnostic)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Sample.terl:4:1"));
    assert!(rendered.contains("warning[TL0606:imports.unused-selected]"));
    assert!(rendered.contains("selected import name is unused"));
}

/// Verifies selected imports used by value name stay accepted.
#[test]
fn lint_accepts_used_selected_value_imports() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.{print, println}.

pub main(): Unit ->
    print("hello");
    println("world").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0606"),
        "used selected value imports must be accepted: {diagnostics:?}"
    );
}

/// Verifies selected type imports count type annotations as use sites.
#[test]
fn lint_accepts_used_selected_type_import() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.collections.{List}.

pub value(items: List[Int]): Int ->
    items.length().
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0606"),
        "used selected type imports must be accepted: {diagnostics:?}"
    );
}

/// Verifies constructor-shaped imports are not reported by the textual lint.
#[test]
fn lint_accepts_constructor_shaped_selected_import_without_textual_use() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.core.Option.{None, Option, Some}.

pub value(): Int ->
    1.
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0606"),
        "constructor-shaped selected imports are resolved by compiler: {diagnostics:?}"
    );
}

/// Verifies selected import aliases are checked through their visible name.
#[test]
fn lint_accepts_used_selected_import_alias() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.{println as write_line}.

pub main(): Unit ->
    write_line("hello").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0606"),
        "used selected import alias must be accepted: {diagnostics:?}"
    );
}

/// Verifies ordinary unused module imports emit a stable diagnostic.
#[test]
fn lint_reports_unused_module_import() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.

pub main(): Unit ->
    1.
"#,
    );

    let rendered = diagnostics
        .iter()
        .map(super::super::super::render_diagnostic)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("Sample.terl:4:1"));
    assert!(rendered.contains("warning[TL0607:imports.unused-module]"));
    assert!(rendered.contains("module import is unused"));
}

/// Verifies ordinary module imports used by visible module name stay accepted.
#[test]
fn lint_accepts_used_module_import_by_visible_name() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.

pub main(): Unit ->
    Console.println("hello").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0607"),
        "visible module use must satisfy ordinary imports: {diagnostics:?}"
    );
}

/// Verifies ordinary module imports used by full module path stay accepted.
#[test]
fn lint_accepts_used_module_import_by_qualified_path() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.

pub main(): Unit ->
    std.io.Console.println("hello").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0607"),
        "fully qualified module use must satisfy ordinary imports: {diagnostics:?}"
    );
}

/// Verifies ordinary module import aliases are checked through their alias.
#[test]
fn lint_accepts_used_module_import_alias() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console as C.

pub main(): Unit ->
    C.println("hello").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0607"),
        "module import alias use must satisfy ordinary imports: {diagnostics:?}"
    );
}

/// Verifies selected imports are owned by the selected-import lint rule.
#[test]
fn lint_accepts_selected_imports_for_module_unused_rule() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import std.io.Console.{println}.

pub main(): Unit ->
    println("hello").
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0607"),
        "selected imports must not be reported by module rule: {diagnostics:?}"
    );
}

/// Type annotations count as uses of an ordinary module import.
#[test]
fn lint_counts_type_uses_and_excludes_assets_from_module_unused_rule() {
    let diagnostics = lint_source(
        Path::new("Sample.terl"),
        r#"
module sample.

import css "./app.css" as AppCss.
import file "./logo.txt" as Logo.
import std.collections.List.

pub value(items: List[Int]): List[Int] ->
    items.
"#,
    );

    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.rule_id != "TL0607"),
        "type use must keep the module import live; assets use their own rule: {diagnostics:?}"
    );
}

#[test]
fn checked_dispatch_only_counts_the_selected_receiver_provider() {
    use crate::support::test_fs::{temp_dir, write_file};
    let root = temp_dir("lint", "receiver_imports").join("probe");
    std::fs::create_dir_all(&root).unwrap();
    for name in ["Item", "Other"] {
        write_file(&root.join(format!("{name}.terl")), &format!(
            "module probe.{name}.\npub struct {name} {{ value: Int }}.\npub create(): {name} -> {name} {{ value: 3 }}.\npub (item: {name}) answer(): Int -> item.value.\n"
        ));
    }
    write_file(
        &root.join("Factory.terl"),
        "module probe.Factory.\nimport probe.Item.{Item, create}.\npub make(): Item -> create().\n",
    );
    let source = "module probe.Consumer.\nimport probe.Factory.{make}.\nimport probe.Item.\nimport probe.Other.\npub read(): Int -> make().answer().\n";
    let path = root.join("Consumer.terl");
    write_file(&path, source);
    let warnings = super::super::super::rules::lint_source_only(&path, source, "TL0607");
    assert_eq!(
        warnings.iter().map(|w| w.line).collect::<Vec<_>>(),
        [4],
        "{warnings:?}"
    );
}

#[test]
fn cli_accepts_import_rules_individually() {
    for rule in [
        "TL0602", "TL0603", "TL0604", "TL0605", "TL0606", "TL0607", "TL0608", "TL0609",
    ] {
        let args = [
            "--only".to_owned(),
            rule.to_owned(),
            "Sample.terl".to_owned(),
        ];
        assert!(super::super::super::parse_args(&args).is_ok(), "{rule}");
    }
}

#[test]
fn warm_consumer_rechecks_dispatch_after_only_the_provider_changes() {
    use crate::commands::lint::incremental::{analyze, open_cache};
    use terlan_source_cache::CacheStatus;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("probe");
    std::fs::create_dir(&dir).unwrap();
    let item = dir.join("Item.terl");
    let provider = "module probe.Item.\npub struct Item { value: Int }.\npub (item: Item) answer(): Int -> item.value.\n";
    std::fs::write(&item, provider).unwrap();
    let path = dir.join("Consumer.terl");
    std::fs::write(dir.join("Factory.terl"), "module probe.Factory.\nimport probe.Item.{Item}.\npub make(): Item -> Item { value: 3 }.\n").unwrap();
    let text = "module probe.Consumer.\nimport probe.Factory.{make}.\nimport probe.Item.\npub read(): Int -> make().answer().\n";
    std::fs::write(&path, text).unwrap();
    let cache = open_cache(root.path()).unwrap();
    let ids = ["TL0607".to_owned(), "TL0006".to_owned()];
    let check = |source: &str| {
        let mut scan = cache.scan();
        let result = analyze(&path, source, &ids, Some(&mut scan)).unwrap();
        scan.finish();
        assert_eq!(result.0, analyze(&path, source, &ids, None).unwrap().0);
        result
    };
    let (cold, status) = check(text);
    assert_eq!(status, CacheStatus::Miss);
    assert_eq!(cold.len(), 1, "{cold:?}");
    assert_eq!(cold[0].rule_id, "TL0006");
    std::fs::write(&item, provider.replace("answer", "changed")).unwrap();
    let (warm, status) = check(text);
    assert_eq!(status, CacheStatus::Hit);
    assert_eq!(
        warm.iter().map(|d| d.rule_id.as_str()).collect::<Vec<_>>(),
        ["TL0607", "TL0006"]
    );
    std::fs::write(&item, provider).unwrap();
    assert_eq!(check(text), (cold, CacheStatus::Hit));
    assert_eq!(
        check(&text.replace("pub read", "/** Read. */\npub read")),
        (vec![], CacheStatus::Miss)
    );
}
