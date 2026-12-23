//! Native application checks for bounded structured pattern matching.

use crate::{
    terlan_hir::resolve_syntax_module_output,
    terlan_syntax::parse_module_as_syntax_output,
    terlan_typeck::{
        lower_syntax_module_output_to_core, CoreCaseClause, CoreExpr, CorePattern,
        CoreTupleTypeElem, CoreType,
    },
};

use super::{NativeExpr, NativeModule};

#[test]
fn recursive_list_prepend_retains_named_record_after_guard() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.Activity.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
type Activity = {event_id: Int, kind: String}.
read(id: Int): Result[Int, String] -> Ok(id).
group_rows(rows: List[Int], current: List[Activity]): Result[List[Activity], String] ->
    case rows {
        [] -> Ok(current);
        [row | rest] -> when { Ok(id) <- read(row) } else { Err(error) -> Err(error) };
            group_rows(rest, [{event_id: id, kind: "created"} | current])
    }.
pub check(): Bool ->
    case group_rows([2, 1], []) {
        Ok([first, second]) -> first.event_id == 1 and second.event_id == 2 and second.kind == "created";
        _ -> false
    }.
"#]);
}

#[test]
fn list_patterns_preserve_named_tuple_field_types() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.PageFields.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
type Task = {id: Int, title: String}.
type Page = {data: List[Task], total: Int}.
read(): Result[Page, String] -> Ok({data: [{id: 1, title: "Task 1"}], total: 1}).
matches(page: Page): Bool -> case page.data {
    [first] -> first.id == 1 and first.title == "Task 1";
    _ -> false
}.
pub check(): Bool ->
    when { Ok(page) <- read() } else { _ -> false };
    page.total == 1 and matches(page)
        and (case page.data { [first] -> first.title == "Task 1"; _ -> false })
        and not matches({data: [], total: 0}).
"#]);
}

#[test]
fn bare_propagation_native_results_preserve_error_payloads() {
    super::source_constructor_test::check_sources(&[r#"
module propagation.NativeLayouts.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
pub struct Failure { message: String, code: Int }.
pub map(input: Result[Int, String]): Result[Bool, String] ->
    Ok(value) <- input;
    Ok(value > 0).
pub map_record(input: Result[Int, Failure]): Result[Bool, Failure] ->
    Ok(value) <- input;
    Ok(value > 0).
pub check(): Bool ->
    let success = case map(Ok(7)) { Ok(value) -> value; Err(_) -> false };
    let failure = case map(Err("kept")) { Err(error) -> error == "kept"; Ok(_) -> false };
    let record = case map_record(Err(Failure {message: "record", code: 17})) {
        Err(error) -> error.message == "record" and error.code == 17;
        Ok(_) -> false
    };
    success and failure and record.
"#]);
}

fn lower(source: &str) -> Vec<NativeModule> {
    let syntax = parse_module_as_syntax_output(source).expect("parse structured case source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    NativeModule::lower_application(&[&core]).expect("structured case NativeIR")
}

fn lower_without_parameter_payload(source: &str, function_name: &str) -> Vec<NativeModule> {
    let syntax = parse_module_as_syntax_output(source).expect("parse structured case source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let function = core
        .functions
        .iter_mut()
        .find(|function| function.name == function_name)
        .unwrap_or_else(|| panic!("missing {function_name}"));
    for parameter in &mut function.params {
        parameter.core_ty = None;
    }
    NativeModule::lower_application(&[&core]).expect("structured case parameter fallback")
}

fn contains_managed_operation(expr: &NativeExpr, magic: &[u8; 4], tag: u8) -> bool {
    match expr {
        NativeExpr::ManagedOperation { encoded, args } => {
            (encoded.starts_with(magic) && encoded.get(6) == Some(&tag))
                || args
                    .iter()
                    .any(|argument| contains_managed_operation(argument, magic, tag))
        }
        NativeExpr::Construct { fields, .. }
        | NativeExpr::MakeClosure {
            captures: fields, ..
        }
        | NativeExpr::Call { args: fields, .. }
        | NativeExpr::TailCall { args: fields, .. }
        | NativeExpr::ContinuationTailCall { args: fields, .. } => fields
            .iter()
            .any(|field| contains_managed_operation(field, magic, tag)),
        NativeExpr::InvokeClosure { callee, args, .. } => {
            contains_managed_operation(callee, magic, tag)
                || args
                    .iter()
                    .any(|argument| contains_managed_operation(argument, magic, tag))
        }
        NativeExpr::InvokeClosureThen {
            callee,
            args,
            values,
            ..
        } => {
            contains_managed_operation(callee, magic, tag)
                || args
                    .iter()
                    .chain(values)
                    .any(|argument| contains_managed_operation(argument, magic, tag))
        }
        NativeExpr::CallThen { args, values, .. } => args
            .iter()
            .chain(values)
            .any(|value| contains_managed_operation(value, magic, tag)),
        NativeExpr::Neg(value)
        | NativeExpr::FloatNeg(value)
        | NativeExpr::FloatFloor(value)
        | NativeExpr::FloatCeil(value)
        | NativeExpr::Reraise(value)
        | NativeExpr::IntToFloat(value)
        | NativeExpr::Not(value) => contains_managed_operation(value, magic, tag),
        NativeExpr::Binary { left, right, .. } => {
            contains_managed_operation(left, magic, tag)
                || contains_managed_operation(right, magic, tag)
        }
        NativeExpr::Let { bindings, body } => {
            bindings
                .iter()
                .any(|binding| contains_managed_operation(binding, magic, tag))
                || contains_managed_operation(body, magic, tag)
        }
        NativeExpr::If { clauses } => clauses.iter().any(|(condition, body)| {
            contains_managed_operation(condition, magic, tag)
                || contains_managed_operation(body, magic, tag)
        }),
        NativeExpr::Try {
            protected,
            success,
            failure,
            cleanup,
        } => {
            contains_managed_operation(protected, magic, tag)
                || contains_managed_operation(success, magic, tag)
                || contains_managed_operation(failure, magic, tag)
                || cleanup
                    .iter()
                    .any(|value| contains_managed_operation(value, magic, tag))
        }
        NativeExpr::Suspend {
            arguments, values, ..
        } => arguments
            .iter()
            .chain(values)
            .any(|value| contains_managed_operation(value, magic, tag)),
        NativeExpr::Unit
        | NativeExpr::Int(_)
        | NativeExpr::Float(_)
        | NativeExpr::Bool(_)
        | NativeExpr::AtomLiteral(_)
        | NativeExpr::ManagedLiteral { .. }
        | NativeExpr::Param(_) => false,
    }
}

#[test]
fn tuple_list_and_map_patterns_lower_to_bounded_managed_matchers() {
    let modules = lower(
        "module structured_case_source.\n\n\
         pub tuple_sum(value: {Int, Int}): Int ->\n\
             case value { {left, right} -> left + right }.\n\n\
         pub list_head(values: List[Int]): Int ->\n\
             case values { [head | _tail] -> head; [] -> 0 }.\n\n\
         pub map_value(values: Map[String, Int]): Int ->\n\
             case values { {answer: found} -> found; _ -> 0 }.\n",
    );

    let function = |name: &str| {
        modules
            .iter()
            .flat_map(|module| &module.functions)
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    assert!(contains_managed_operation(
        &function("tuple_sum").body,
        b"TVMP",
        1
    ));
    assert!(contains_managed_operation(
        &function("list_head").body,
        b"TVMC",
        5
    ));
    assert!(contains_managed_operation(
        &function("map_value").body,
        b"TVMC",
        8
    ));
}

#[test]
fn structural_union_list_patterns_select_the_concrete_list_semantic() {
    let modules = lower(
        "module structured_recursive_list_union.\n\n\
         pub opaque type Leaf.\n\
         pub type Node = Leaf | List[Node].\n\n\
         pub is_list(value: Node): Bool ->\n\
             case value { [] -> true; [_head | _tail] -> true; _leaf -> false }.\n\n\
         pub leaf_or(value: Node, fallback: Leaf): Leaf ->\n\
             case value { [] -> fallback; [_head | _tail] -> fallback; leaf -> leaf }.\n",
    );

    let function = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "is_list")
        .expect("lower recursive structural list-union matcher");
    assert!(contains_managed_operation(&function.body, b"TVMP", 1));
    assert!(contains_managed_operation(&function.body, b"TVMC", 5));
    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "leaf_or"));
}

#[test]
fn list_patterns_recover_checked_parameter_contracts_after_payload_loss() {
    let modules = lower_without_parameter_payload(
        "module structured_list_parameter_fallback.\n\n\
         import std.core.Option.{None, Some}.\n\n\
         pub descend(values: List[Int], next: Option[Int]): Bool ->\n\
             case values {\n\
                 [] -> true;\n\
                 [_value | remaining] -> case remaining {\n\
                     [] -> true;\n\
                     [_next | _tail] -> case next {\n\
                         None -> false;\n\
                         Some(value) -> descend(remaining, Some(value))\n\
                     }\n\
                 }\n\
             }.\n",
        "descend",
    );

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "descend"));
}

#[test]
fn recursive_nominal_list_keeps_type_across_receiver_and_option_cases() {
    let modules = lower(
        "module structured_nominal_list_option.\n\n\
         import std.core.Option.{None, Option, Some}.\n\
         import std.collections.List.{List}.\n\n\
         pub trait Validate[T] { (value: T) validate(): Bool. }.\n\n\
         pub struct Bar implements Validate { sequence: Int }.\n\n\
         pub (bar: Bar) validate(): Bool -> bar.sequence >= 0.\n\n\
         pub checked_next(value: Int): Option[Int] -> Some(value + 1).\n\n\
         pub valid_bars(bars: List[Bar], expected: Int): Bool ->\n\
             case bars {\n\
                 [] -> true;\n\
                 [bar] -> bar.validate() and bar.sequence == expected;\n\
                 [bar | remaining] ->\n\
                     bar.validate()\n\
                         and bar.sequence == expected\n\
                         and (case remaining { [] -> true; [_next | _tail] -> true })\n\
                         and (case checked_next(expected) {\n\
                             None -> false;\n\
                             Some(next) -> valid_bars(remaining, next)\n\
                         })\n\
             }.\n",
    );

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "valid_bars"));
}

#[test]
fn none_pattern_accepts_immediate_and_managed_zero_field_option_variants() {
    let modules = lower(
        "module structured_option_source.\n\n\
         import std.core.Option.{None, Option, Some}.\n\n\
         pub is_none(value: Option[Int]): Bool ->\n\
             case value { None -> true; Some(_value) -> false }.\n",
    );
    let function = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "is_none")
        .expect("missing option matcher");

    assert!(contains_managed_operation(&function.body, b"TVMP", 2));
}

#[test]
fn option_pattern_recovers_the_checked_type_of_a_record_field() {
    let modules = lower(
        "module structured_record_option_source.\n\n\
         import std.core.Option.{None, Option, Some}.\n\n\
         pub struct Request { selected: Option[String] }.\n\n\
         pub selected(request: Request): Bool ->\n\
             case request.selected { Some(_value) -> true; None -> false }.\n",
    );
    let function = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "selected")
        .expect("missing record-field option matcher");

    assert!(contains_managed_operation(&function.body, b"TVMP", 2));
}

#[test]
fn exact_some_function_head_projects_payload_without_union_widening() {
    let modules = lower(
        "module exact_some_function_head.\n\n\
         pub type SomeInt = {Atom[\"some\"], value: Int}.\n\n\
         pub constructor Some {\n\
             (value: Int): SomeInt -> {Atom[\"some\"], value}\n\
         }.\n\n\
         pub value(Some(value): SomeInt): Int -> value.\n",
    );

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "value"));
}

#[test]
fn binary_layout_patterns_lower_to_one_checked_plan_and_field_extractors() {
    let modules = lower(
        "module native_binary_pattern.\n\n\
         pub port(value: Binary): Int ->\n\
             case value {\n\
                 Binary[big] { port: UInt[8], _: Rest } -> port;\n\
                 _ -> 0\n\
             }.\n",
    );
    let body = &modules[0]
        .functions
        .iter()
        .find(|function| function.name == "port")
        .expect("port function")
        .body;
    assert!(contains_managed_operation(body, b"TVPB", 1));
    assert!(contains_managed_operation(body, b"TVPB", 2));
}

#[test]
fn record_and_constructor_patterns_lower_to_checked_aggregate_matchers() {
    let modules = lower(
        "module native_aggregate_patterns.\n\n\
         pub struct Point { x: Int, y: Int }.\n\n\
         pub type Ok[T] = {Atom[\"ok\"], value: T}.\n\
         pub type Error[E] = {Atom[\"error\"], reason: E}.\n\
         pub type Result[T, E] = Ok[T] | Error[E].\n\n\
         pub constructor Point {\n\
             (x: Int, y: Int): Point -> Point { x: x, y: y }\n\
         }.\n\n\
         pub constructor Ok {\n\
             (value: Int): Result[Int, Int] -> {Atom[\"ok\"], value}\n\
         }.\n\n\
         pub constructor Error {\n\
             (reason: Int): Result[Int, Int] -> {Atom[\"error\"], reason}\n\
         }.\n\n\
         pub point_x(value: Point): Int ->\n\
             case value { Point { x: found } -> found; _ -> 0 }.\n\n\
         pub unwrap(value: Result[Int, Int]): Int ->\n\
             case value { Ok(found) -> found; _ -> 0 }.\n",
    );
    let function = |name: &str| {
        modules
            .iter()
            .flat_map(|module| &module.functions)
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    };

    assert!(contains_managed_operation(
        &function("point_x").body,
        b"TVMP",
        1
    ));
    assert!(contains_managed_operation(
        &function("unwrap").body,
        b"TVMP",
        2
    ));
}

/// Literal payload constraints do not erase a checked union constructor tag.
#[test]
fn constructor_patterns_with_literal_payloads_keep_the_union_discriminant() {
    let modules = lower(
        r#"module native_literal_constructor_patterns.

pub struct Clock { tick: Int }.
pub constructor Clock { (tick: Int): Clock -> Clock { tick: tick } }.

pub type Event =
      {Atom["accepted"], Int, Int, String, Clock}
    | {Atom["recorded"], String}.

pub constructor Accepted {
    (command: Int, attempt: Int, reference: String, at: Clock): Event ->
        {Atom["accepted"], command, attempt, reference, at}
}.
pub constructor Recorded {
    (reference: String): Event -> {Atom["recorded"], reference}
}.

pub matches(value: Event): Bool ->
    case value {
        Accepted(_command, 1, "ref-99", Clock(18)) -> true;
        Recorded("ref-99") -> true;
        _ -> false
    }.
"#,
    );

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "matches"));
}

#[test]
fn structured_when_inside_if_result_branch_lowers() {
    let modules = lower(
        r#"module nested_structured_when.

pub type MaybeInt = {Atom["present"], Int} | Atom["missing"].
pub constructor Present {
    (value: Int): MaybeInt -> {Atom["present"], value}
}.
pub constructor Missing {
    (): MaybeInt -> Atom["missing"]
}.

checked(value: Int): MaybeInt ->
    if { value >= 0 -> Present(value); true -> Missing() }.

pub struct Limit {
    units: Int,
}.

pub (limit: Limit) value(): Int -> limit.units.

pub struct State {
    peak: Int,
    last: Int,
    halted: Bool,
}.

pub observe(current: State, valid: Bool, limit: Limit, equity: Int): State ->
    let next_peak =
        if { equity > current.peak -> equity; true -> current.peak };
    let drawdown =
        if {
            next_peak <= 0 -> 10_000;
            true -> when {
                Present(delta) <- checked(next_peak - equity);
                Present(scaled) <- checked(delta * 10_000 / next_peak)
            } else {
                _ -> 10_000
            };
            scaled
        };
    State {
        peak: next_peak,
        last: equity,
        halted: current.halted or not valid or drawdown >= limit.value(),
    }.
"#,
    );

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "observe"));
}

#[test]
fn structured_pattern_depth_budget_has_stable_prelink_rejection() {
    let syntax = parse_module_as_syntax_output(
        "module structured_depth.\n\npub run(value: Int): Int -> value.\n",
    )
    .expect("parse structured-depth source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut ty = CoreType::Int;
    let mut pattern = CorePattern::Var("found".to_string());
    for _ in 0..=64 {
        ty = CoreType::Tuple(vec![CoreTupleTypeElem::Type(ty)]);
        pattern = CorePattern::Tuple(vec![pattern]);
    }
    let function = &mut core.functions[0];
    function.params[0].ty = ty.contract_text();
    function.params[0].core_ty = Some(ty);
    function.clauses[0].body.core_expr = Some(CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Var("value".to_string())),
        clauses: vec![CoreCaseClause {
            binding_success: false,
            pattern,
            guard: None,
            body: CoreExpr::Var("found".to_string()),
        }],
    });
    let error = NativeModule::lower_application(&[&core]).expect_err("reject deep pattern");

    assert_eq!(
        error,
        "error[native_ir.structured_pattern_depth]: pattern exceeds 64 layers; while lowering \
         `structured_depth.run/1`"
    );
}

#[test]
fn list_pattern_reads_a_generic_record_field_after_result_binding() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.Window.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
pub type Page[T] = {items: List[T], total: Int}.
read(): Result[Page[Int], String] -> Ok({items: [1, 2], total: 2}).
pub check(): Bool ->
    when { Ok(page) <- read(); [first, second] <- page.items } else { _ -> false };
    page.total == 2 and first == 1 and second == 2.
"#]);
}

/// A recursive branch must return its payload to the enclosing pattern once.
#[test]
fn nested_case_joins_recursive_lookup_before_matching_the_payload() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.Selection.

pub type None = Atom["none"].
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].

pub struct Path { values: List[Int] }.
pub struct Choice { direct: Path, paths: List[{Int, Path}] }.

find(id: Int, paths: List[{Int, Path}]): Option[Path] ->
    case paths {
        [] -> None;
        [{key, path} | rest] -> if {
            id == key -> Some(path);
            true -> find(id, rest)
        }
    }.

(choice: Choice) matches(ids: List[Option[Int]], expected: Int): Bool ->
    case ids {
        [] -> true;
        [id | rest] ->
            when {
                Some(path) <- case id {
                    None -> Some(choice.direct);
                    Some(key) -> find(key, choice.paths)
                };
                [first | _tail] <- path.values;
                true <- first == expected
            } else {
                _ -> false
            };
            choice.matches(rest, expected)
    }.

pub check(): Bool ->
    let choice = Choice { direct: Path { values: [7] }, paths: [{1, Path { values: [8] }}, {2, Path { values: [7] }}] };
    choice.matches([None, Some(2)], 7) and not choice.matches([Some(3)], 7) and not choice.matches([Some(1)], 7).
"#]);
}

#[test]
fn guarded_recursive_call_keeps_none_distinct_from_both_result_variants() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.Guarded.
import std.core.Option.{None, Some, Option}.
import std.core.Result.{Ok, Err, Result}.

lookup(n: Int): Result[Int, Int] ->
    if { n < 0 -> Err(n); n == 0 -> Ok(9); _ -> lookup(n - 1) }.

select(value: Option[Int]): Int ->
    case value {
        None -> 0;
        Some(x) ->
            let status = when { true <- x != 3 } else { _ -> None };
                lookup(x);
            case status { Ok(n) -> n; Err(code) -> code; None -> 33 }
    }.

pub check(): Bool ->
    select(None) == 0 and select(Some(2)) == 9 and select(Some(-1)) == -1 and select(Some(3)) == 33.
"#]);
}

/// A shared Err arm can specialize its receiver only on the Result binding.
#[test]
fn grouped_failure_specializes_receivers_on_the_matching_binding() {
    super::source_constructor_test::check_sources(&[r#"
module patterns.GroupedFailure.

import std.core.Option.{None, Option, Some}.
import std.core.Result.{Err, Ok, Result}.

pub type Source.
pub type Other.
pub type Failure[T] = {Source, T} | {Other, Int}.

pub (failure: Failure[T]) stage[T](): Int ->
    case failure {
        {Source, _value} -> 2;
        {Other, _code} -> 3
    }.

lookup(n: Int): Option[Int] ->
    if { n == 0 -> None; true -> Some(n) }.

read(n: Int): Result[Int, Failure[String]] ->
    if { n == 1 -> Err({Source, "bad"}); n == 2 -> Err({Other, 7}); true -> Ok(n) }.

select(n: Int): Int ->
    when {
        Some(id) <- lookup(n);
        Ok(value) <- read(id)
    } else {
        Err(reason) -> reason.stage();
        _ -> 1
    };
    value.

pub check(): Bool ->
    select(0) == 1 and select(1) == 2 and select(2) == 3 and select(4) == 4.

"#]);
}
