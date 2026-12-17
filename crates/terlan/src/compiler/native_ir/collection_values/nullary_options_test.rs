use super::*;

#[test]
fn none_cast_infers_its_option_layout_without_constructor_inventory() {
    use crate::compiler::native_ir::expression::infer_native_type_with_constructors;
    use crate::compiler::native_ir::{native_type, NativeType};
    use crate::terlan_typeck::core_type_from_text;
    use std::collections::HashMap;

    for target in [
        CoreType::Apply {
            constructor: "std.core.Option.Option".into(),
            args: vec![CoreType::String],
        },
        core_type_from_text("Atom[\"none\"] | {Atom[\"some\"], value: String}").unwrap(),
    ] {
        let expected = native_type(Some(&target), &target.contract_text());
        assert!(matches!(expected, Some(NativeType::ManagedRef(_))));
        for (value, result) in [
            (CoreExpr::Atom("none".into()), expected),
            (CoreExpr::Atom("missing".into()), None),
            (CoreExpr::Var("none".into()), None),
        ] {
            assert_eq!(
                infer_native_type_with_constructors(
                    &CoreExpr::Cast {
                        expr: Box::new(value),
                        target_type: target.clone(),
                    },
                    &HashMap::from([("none".into(), NativeType::Int)]),
                    &HashMap::new(),
                    &Default::default(),
                ),
                result,
            );
        }
    }
}

#[test]
fn source_union_nullary_arguments_keep_managed_storage() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module union_arguments.
import std.collections.List.
type Done.
type Value = {Atom["value"], item: Int}.
type Entry = Value | Done.
type State = Atom["open"] | Atom["closed"].
append(values: List[Entry], entry: Entry): List[Entry] -> List.concat(values, [entry]).
state(value: State): State -> value.
preserve(done: Entry): Entry -> done.
not_done(done: Entry): Bool -> done != Done.
pub check(): Bool ->
    let values = append(append([], Value(42)), Done);
    let matched = case values { [Value(42), Done] -> true; _ -> false };
    matched and values[0] != Done and values[1] == Done
        and Done == values[1] and Done != values[0]
        and not_done(preserve(Value(42))) and not not_done(preserve(Done))
        and state(Atom["open"]) == Atom["open"]
        and state(Atom["closed"]) == Atom["closed"].
"#]);
}

#[test]
fn none_in_an_atom_union_keeps_its_scalar_representation() {
    let value = CoreExpr::Atom("none".into());
    let same_site = CoreType::Union(
        ["lax", "strict", "none"]
            .into_iter()
            .map(|name| CoreType::AtomLiteral(name.into()))
            .collect(),
    );
    assert!(!is_none_option_value(&value, &same_site));
    assert!(is_none_option_value(
        &value,
        &CoreType::Apply {
            constructor: "Option".into(),
            args: vec![same_site],
        }
    ));
}

#[test]
fn specialized_record_retains_both_option_variants_across_recursion() {
    use crate::compiler::native_ir::source_constructor_test::check_sources;
    use crate::runtime::native_image::managed::decode_aggregate_layout;
    use std::collections::BTreeSet;

    let modules = check_sources(&[
        r#"
module sample.Consumer.
import std.core.Option.{None}.
import std.core.Result.{Ok}.
import sample.Progress.{Ticket, Checkpoint, Invalid}.
pub check(): Bool ->
    case Checkpoint(2, 4, None, 12) {
        Ok(value) -> value.count == 7;
        _ -> false
    }.
"#,
        r#"
module sample.Progress.
import std.core.Option.{Option, None, Some}.
import std.core.Result.{Result, Err, Ok}.
pub struct Ticket { id: Int }.
pub struct Checkpoint[P, S] { owner: P, state: S, active: Option[Ticket], count: Int }.
pub type Invalid.
advance(n: Int): Result[Int, Invalid] ->
    if { n < 0 -> Err(Invalid); n == 0 -> Ok(7); true -> advance(n - 1) }.
pub constructor Checkpoint[P, S] {
    (owner: P, state: S, prior: Option[{Ticket, Int}], n: Int): Result[Checkpoint[P, S], Invalid] ->
        let active = case prior {
            None -> None;
            Some({ticket, _history}) -> Some(ticket)
        };
        case advance(n) {
            Err(reason) -> Err(reason);
            Ok(current) -> Ok(Checkpoint {owner: owner, state: state, active: active, count: current})
        }
}.
"#,
    ]);
    let variants = modules
        .iter()
        .flat_map(|module| &module.managed_layouts)
        .map(|bytes| decode_aggregate_layout(bytes).expect("aggregate metadata"))
        .filter(|layout| layout.canonical_type() == "Apply(Option;Named(sample.Progress.Ticket))")
        .filter_map(|layout| layout.variant_name().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    assert_eq!(variants, BTreeSet::from(["None".into(), "Some".into()]));
}
