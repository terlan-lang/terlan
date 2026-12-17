use super::*;
use crate::terlan_typeck::CoreTupleTypeElem;

fn tagged(tag: &str, payload: CoreType) -> CoreType {
    CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.to_string())),
        CoreTupleTypeElem::Type(payload),
    ])
}

#[test]
fn concrete_context_replaces_descriptive_phantom_type_through_tuple_cast() {
    let core = crate::compiler::native_ir::source_constructor_test::checked_provider(
        r#"
module sample.Phantom.
pub make[Reason](code: Int): {Atom["specific"], Reason} | {Atom["general"], Int} ->
    {Atom["general"], code}.
"#,
    );
    let template = core
        .functions
        .iter()
        .find(|function| function.name == "make")
        .expect("generic phantom producer")
        .clone();
    let mut templates = CallableTemplates::new(std::slice::from_ref(&core));
    templates
        .functions
        .insert(("sample.Phantom.make".to_string(), 1), vec![template]);
    let symbolic_failure = CoreType::Union(vec![
        tagged("specific", CoreType::Named("Reason".to_string())),
        tagged("general", CoreType::Int),
    ]);
    let concrete_failure = CoreType::Union(vec![
        tagged("specific", CoreType::String),
        tagged("general", CoreType::Int),
    ]);
    let symbolic_result = CoreType::Union(vec![tagged("error", symbolic_failure)]);
    let concrete_result = CoreType::Union(vec![tagged("error", concrete_failure)]);
    let mut value = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Tuple(vec![
            CoreExpr::Atom("error".to_string()),
            CoreExpr::Call {
                function: "sample.Phantom.make".to_string(),
                type_args: vec![CoreType::Named("Reason".to_string())],
                args: vec![CoreExpr::Int(42)],
            },
        ])),
        target_type: symbolic_result,
    };

    seed(
        &mut value,
        &concrete_result,
        &HashMap::new(),
        &templates,
        "sample.Consumer",
    );

    let CoreExpr::Cast { expr, target_type } = value else {
        panic!("expected retained result cast")
    };
    assert_eq!(target_type, concrete_result);
    let CoreExpr::Tuple(items) = *expr else {
        panic!("expected tagged result tuple")
    };
    let CoreExpr::Call { type_args, .. } = &items[1] else {
        panic!("expected nested generic producer")
    };
    assert_eq!(type_args, &vec![CoreType::String]);
}

#[test]
fn equality_seeds_nested_variant_constructors() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module probe.Comparison.
import std.core.Result.{Result, Ok, Err}.
pub type Initial.
pub type Ready.
pub type Stage = Initial | {Ready, Int}.
pub struct Sample[State] { current: State, }.
pub constructor Sample[State] {
    (current: State): Sample[State] -> Sample {current: current}
}.
state(): Stage -> {Ready, 9}.
wide(): Sample[Stage] -> Sample(state()).
wrap[T](value: T): Result[Sample[T], Int] -> Ok(Sample(value)).
pub check(): Bool ->
    wrap(state()) == Ok(Sample({Ready, 9}))
        and Ok(Sample({Ready, 9})) == wrap(state())
        and wide() == Sample({Ready, 9})
        and Sample({Ready, 7}) != wide().
"#,
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn stored_comparison_preserves_narrow_local() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module probe.Stored.
pub type Initial.
pub type Ready.
pub type Stage = Initial | {Ready, Int}.
pub struct Sample[State] { current: State, count: Int, }.
pub constructor Sample[State] {
    (current: State, count: Int): Sample[State] -> Sample {current: current, count: count + 1}
}.
wide(value: Stage, count: Int): Sample[Stage] -> Sample(value, count).
exact(value: Sample[{Ready, Int}]): Int -> value.count.
pub check(): Bool ->
    let sample = Sample({Ready, 9}, 4);
    wide({Ready, 9}, 4) == sample
        and sample == wide({Ready, 9}, 4)
        and sample != wide({Ready, 8}, 4)
        and wide({Ready, 9}, 3) != sample
        and sample != wide(Initial, 4)
        and exact(sample) == 5.
"#]);
}

#[test]
fn returning_a_matched_record_widens_only_its_exact_variant() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module probe.Returned.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
pub type Initial.
pub type Ready.
pub type Stage = Initial | {Ready, Int}.
pub struct Sample[State] { current: State, count: Int }.
pub constructor Sample[State] {
    (current: State, count: Int): Option[Sample[State]] ->
        if { count < 0 -> None; _ -> Some(Sample {current: current, count: count + 1}) }
}.
wrap(n: Int): Result[Sample[Stage], Int] ->
    case Sample({Ready, n}, n) {
        None -> Err(1);
        Some(sample) -> Ok(sample)
    }.
pub check(): Bool ->
    case wrap(9) {
        Ok(sample) -> sample.current == {Ready, 9} and sample.count == 10 and wrap(-1) == Err(1);
        Err(_) -> false
    }.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
        include_str!("../../../../../../std/core/Ordering.terl"),
    ]);
}
