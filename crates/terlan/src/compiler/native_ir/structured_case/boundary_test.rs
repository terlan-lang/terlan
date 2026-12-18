//! Case boundaries retain their checked union carrier without library-specific rewrites.

use super::super::source_constructor_test::check_sources;

#[test]
fn local_case_record_preserves_its_fields_across_composed_calls() {
    check_sources(&[r#"module record_prefix.
import std.collections.List.
import std.core.String.
import std.core.Result.{Result, Ok, Err}.
type Primary.
type ByProduct.
type Target = Primary | ByProduct.
type Key = {columns: String, values: List[String], changes: List[String]}.
conflict(input: List[String], target: Target = Primary): Result[Key, String] ->
    let key = case target {
        Primary -> {names: ["id"], columns: "project, code"};
        ByProduct -> {names: ["product"], columns: "project, product_code"}
    };
    let values = [field | name <- key.names, field <- input, field == name];
    when { true <- values.length() == key.names.length() }
    else { _ -> Err("missing") };
    let changes = [field | field <- input, field != "id", [name | name <- key.names, name == field] == []];
    Ok({columns: key.columns, values: values, changes: changes}).
ok(target: Target, expected: String): Bool ->
    case conflict(["id", "product", "name"], target) {
        Ok(key) -> key.columns == expected and key.values.length() == 1 and key.changes.length() > 0;
        Err(_) -> false
    }.
pub check(): Bool -> ok(Primary, "project, code") and ok(ByProduct, "project, product_code").
"#]);
}

#[test]
fn case_returns_box_nullary_variants_and_preserve_payloads_and_guards() {
    check_sources(&[
        r#"module case_boundary.
import std.core.Option.{Some, None}.
import std.core.Option.
type Skipped.
type Chosen = {Atom["chosen"], value: Int}.
type Decision = Skipped | Chosen.
decide(value: Option[Int]): Decision ->
    case value {
        Some(number) where number > 0 -> Chosen(number);
        Some(_) -> Skipped;
        None -> Skipped
    }.
nested(value: Option[Int]): Decision ->
    let offset = 1;
    case value {
        Some(number) -> case number { 0 -> Skipped; _ -> Chosen(number + offset) };
        None -> Skipped
    }.
read(value: Decision): Int -> case value { Skipped -> -1; Chosen(number) -> number }.
pub check(): Bool -> read(decide(None)) == -1 and read(decide(Some(0))) == -1
    and read(decide(Some(42))) == 42 and read(nested(None)) == -1
    and read(nested(Some(0))) == -1 and read(nested(Some(41))) == 42.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn escaping_case_callback_preserves_managed_result_contract() {
    check_sources(&[
        r#"module case_callback_boundary.
import std.core.Option.{Some, None}.
import std.core.Option.
type Skipped.
type Chosen = {Atom["chosen"], value: Int}.
type Decision = Skipped | Chosen.
factory(): (Option[Int]) -> Decision ->
    (value) -> case value { Some(number) -> Chosen(number); None -> Skipped }.
read(value: Decision): Int -> case value { Skipped -> -1; Chosen(number) -> number }.
pub check(): Bool -> let callback = factory();
    read(callback(None)) == -1 and read(callback(Some(42))) == 42.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

#[test]
fn local_case_record_preserves_list_and_string_layout_for_projection() {
    check_sources(&[
        r#"module case_record.
import std.collections.List.
type Primary.
type Alternate.
type Key = Primary | Alternate.
fields(target: Key): List[String] ->
    let chosen = case target {
        Primary -> {names: ["id"], columns: "code"};
        Alternate -> {names: ["sku"], columns: "product_code"}
    };
    chosen.names.
pub check(): Bool -> fields(Primary) == ["id"] and fields(Alternate) == ["sku"].
"#,
        include_str!("../../../../../../std/collections/List.terl"),
    ]);
}

/// A pattern-bound field gives the anonymous record a layout that is
/// absent from every function signature. Keep it through the yield.
#[test]
fn local_case_record_retains_payload_layout_after_yield() {
    check_sources(&[
        r#"module record_resume.
import std.core.Option.
import std.core.Option.{Some, None}.
import std.vm.Process.
select(value: Option[Int]): Int ->
    let chosen = case value {
        Some(id) -> {name: "found", id: id};
        None -> {name: "absent", id: 0}
    };
    Process.yield_now();
    if { chosen.name == "found" -> chosen.id; _ -> -1 }.
pub check(): Bool -> select(Some(3)) == 3 and select(None) == -1.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
    ]);
}

/// The two children have the same owner but reach the list through
/// different expansion paths. Neither element should acquire a union box.
#[test]
fn recursive_list_combines_parameter_and_matched_record() {
    check_sources(&[
        r#"module recursive_pair.
import std.collections.List.
import std.core.Option.
import std.core.Option.{Some, None}.
struct Node { name: String, children: List[Node] }.
struct Parsed { valid: Bool, node: Option[Node] }.
make(name: String, children: List[Node]): Node ->
    Node {name: name, children: children}.
parse(name: String): Parsed ->
    Parsed {valid: true, node: Some(make(name, []))}.
join(left: Node, name: String): Parsed ->
    let parsed = parse(name);
    case parsed.node {
        Some(right) -> Parsed {valid: parsed.valid, node: Some(make("pair", [left, right]))};
        None -> parsed
    }.
pub check(): Bool ->
    let result = join(make("left", []), "right");
    case result.node {
        Some(parent) -> case parent.children {
            [first, second] -> first.name == "left" and second.name == "right";
            _ -> false
        };
        None -> false
    }.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/collections/List.terl"),
    ]);
}
