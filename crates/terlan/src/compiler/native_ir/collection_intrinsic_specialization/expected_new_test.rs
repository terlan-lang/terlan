//! Expected struct fields must reach collection intrinsics before suspension splitting.

use super::*;
use crate::terlan_typeck::CoreStructTypeField;

#[test]
fn constructor_payloads_preserve_comprehension_element_context_idempotently() {
    let option = CoreType::Apply {
        constructor: "std.core.Option.Option".into(),
        args: vec![CoreType::String],
    };
    let list = CoreType::List(Box::new(option.clone()));
    let expected = CoreType::Apply {
        constructor: "std.core.Result.Result".into(),
        args: vec![list.clone(), list],
    };
    for name in ["Ok", "Err"] {
        let mut expression = CoreExpr::ConstructorCall {
            constructor: name.into(),
            constructor_identity: Some(format!("std.core.Result.{name}")),
            type_args: vec![],
            args: vec![CoreExpr::ListComprehension {
                expr: Box::new(CoreExpr::ConstructorCall {
                    constructor: "Some".into(),
                    constructor_identity: Some("std.core.Option.Some".into()),
                    type_args: vec![],
                    args: vec![CoreExpr::Var("value".into())],
                }),
                generators: vec![],
                guards: vec![],
                lift: None,
            }],
        };
        specialize_expected_collection_new(&mut expression, &expected, &HashMap::new(), "app");
        let CoreExpr::ConstructorCall { args, .. } = &expression else {
            panic!("constructor changed shape");
        };
        let CoreExpr::ListComprehension { expr, .. } = &args[0] else {
            panic!("comprehension changed shape");
        };
        assert!(
            matches!(expr.as_ref(), CoreExpr::Cast { target_type, .. } if target_type == &option)
        );
        let once = expression.clone();
        specialize_expected_collection_new(&mut expression, &expected, &HashMap::new(), "app");
        assert_eq!(expression, once);
    }
}

#[test]
fn unrelated_or_wrong_arity_constructors_do_not_acquire_payload_context() {
    let expected = CoreType::Apply {
        constructor: "std.core.Result.Result".into(),
        args: vec![CoreType::List(Box::new(CoreType::String)), CoreType::String],
    };
    for (name, arity) in [("Unrelated", 1), ("Ok", 0), ("Ok", 2)] {
        let mut expression = CoreExpr::ConstructorCall {
            constructor: name.into(),
            constructor_identity: Some(name.into()),
            type_args: vec![],
            args: vec![CoreExpr::List(vec![]); arity],
        };
        let before = expression.clone();
        specialize_expected_collection_new(&mut expression, &expected, &HashMap::new(), "app");
        assert_eq!(expression, before);
    }
}

#[test]
fn empty_map_schema_closes_only_unconstrained_standard_slots() {
    for owner in ["Map", "std.collections.Map.Map", "package.Map"] {
        for value in [CoreType::Deferred, CoreType::Dynamic, CoreType::Int] {
            let declared = CoreType::Apply {
                constructor: owner.into(),
                args: vec![CoreType::String, value.clone()],
            };
            let mut call = CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew),
                args: vec![],
                return_type: declared.clone(),
                effects: CoreEffectSet { effects: vec![] },
                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
            };
            super::super::normalize_empty_collection_constructor(&mut call);
            let expected = if owner != "package.Map" && value == CoreType::Deferred {
                CoreType::Apply {
                    constructor: owner.into(),
                    args: vec![CoreType::String, CoreType::Never],
                }
            } else {
                declared
            };
            assert_eq!(call.return_type, expected);
            super::super::normalize_empty_collection_constructor(&mut call);
            assert_eq!(
                call.return_type, expected,
                "normalization must be idempotent"
            );
        }
    }
}

#[test]
fn collection_call_results_instantiate_declared_generics() {
    let parameter = CoreType::Named("Element".into());
    let signature = FunctionSignature {
        generic_params: vec!["Element".into()],
        params: vec![parameter.clone(), parameter.clone()],
        result: CoreType::List(Box::new(parameter)),
    };
    let instantiate = |arguments: &[Option<CoreType>]| {
        super::super::instantiated_result_type(&signature, &[], arguments)
    };
    assert_eq!(
        instantiate(&[Some(CoreType::Int), Some(CoreType::Int)]),
        Some(CoreType::List(Box::new(CoreType::Int)))
    );
    assert_eq!(instantiate(&[None, None]), Some(signature.result.clone()));
    assert_eq!(
        instantiate(&[Some(CoreType::Int), Some(CoreType::String)]),
        None
    );
    assert_eq!(
        super::super::instantiated_result_type(
            &FunctionSignature {
                params: vec![],
                ..signature
            },
            &[CoreType::String],
            &[],
        ),
        Some(CoreType::List(Box::new(CoreType::String)))
    );
}

#[test]
fn empty_accumulator_preserves_the_callers_symbolic_element_type() {
    let key = CoreType::Named("Key".into());
    let list = |ty| CoreType::List(Box::new(ty));
    let keys = list(CoreType::Apply {
        constructor: "Option".into(),
        args: vec![key.clone()],
    });
    for mut params in [
        vec![keys.clone(), list(key.clone())],
        vec![list(key.clone()), keys.clone()],
    ] {
        let signature = FunctionSignature {
            generic_params: vec!["Key".into()],
            params: params.clone(),
            result: list(key.clone()),
        };
        let index = usize::from(params[0] == keys);
        params[index] = list(CoreType::Never);
        let args = params.into_iter().map(Some).collect::<Vec<_>>();
        for explicit in [&[][..], std::slice::from_ref(&key)] {
            assert_eq!(
                super::super::instantiated_result_type(&signature, explicit, &args),
                Some(list(key.clone()))
            );
        }
    }
}

#[test]
fn local_and_remote_calls_share_instantiated_collection_results() {
    let generic = CoreType::Named("Item".into());
    let signature = FunctionSignature {
        generic_params: vec!["Item".into()],
        params: vec![generic.clone()],
        result: CoreType::List(Box::new(generic)),
    };
    let functions = HashMap::from([(("fixture".into(), "singleton".into(), 1), signature)]);
    let mut calls = [
        CoreExpr::Call {
            function: "singleton".into(),
            args: vec![CoreExpr::Int(42)],
            type_args: vec![],
        },
        CoreExpr::RemoteCall {
            module: "fixture".into(),
            function: "singleton".into(),
            args: vec![CoreExpr::Int(42)],
            type_args: vec![],
        },
    ];
    for call in &mut calls {
        assert_eq!(
            super::super::specialize_expr(call, &HashMap::new(), &functions, "fixture"),
            Some(CoreType::List(Box::new(CoreType::Int)))
        );
    }
}

#[test]
fn explicit_tuple_context_types_empty_payloads_idempotently() {
    use crate::terlan_typeck::CoreTupleTypeElem;
    let list = CoreType::List(Box::new(CoreType::String));
    let mut expression = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Tuple(vec![
            CoreExpr::Atom("wrapped".into()),
            CoreExpr::List(vec![]),
        ])),
        target_type: CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("wrapped".into())),
            CoreTupleTypeElem::Field {
                name: "values".into(),
                ty: list.clone(),
            },
        ]),
    };
    super::super::specialize_expr(&mut expression, &HashMap::new(), &HashMap::new(), "fixture");
    let CoreExpr::Cast { expr, .. } = &expression else {
        panic!("retain tuple type")
    };
    let CoreExpr::Tuple(items) = expr.as_ref() else {
        panic!("retain tuple value")
    };
    assert!(matches!(&items[1], CoreExpr::Cast { target_type, .. } if target_type == &list));
    let once = expression.clone();
    for _ in 0..4 {
        super::super::specialize_expr(&mut expression, &HashMap::new(), &HashMap::new(), "fixture");
        assert_eq!(expression, once);
    }
}

#[test]
fn checked_text_literal_context_replaces_inferred_cast_without_retyping_values() {
    let mut literal = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Binary("\"a\"".to_string())),
        target_type: CoreType::String,
    };
    specialize_expected_collection_new(&mut literal, &CoreType::Binary, &HashMap::new(), "fixture");
    assert_eq!(
        literal,
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::Binary("\"a\"".to_string())),
            target_type: CoreType::Binary,
        }
    );
    let mut value = CoreExpr::Cast {
        expr: Box::new(CoreExpr::Var("text".to_string())),
        target_type: CoreType::String,
    };
    let original = value.clone();
    specialize_expected_collection_new(&mut value, &CoreType::Binary, &HashMap::new(), "fixture");
    assert_eq!(
        value, original,
        "a checked existing value cannot be reinterpreted"
    );
}

#[test]
fn repeated_collection_context_is_idempotent() {
    let list_type = CoreType::List(Box::new(CoreType::Int));
    let mut expression = CoreExpr::List(vec![CoreExpr::Int(7)]);
    let functions = HashMap::new();
    specialize_expected_collection_new(&mut expression, &list_type, &functions, "fixture");
    let once = expression.clone();
    for _ in 0..4 {
        specialize_expected_collection_new(&mut expression, &list_type, &functions, "fixture");
        super::super::specialize_expr(&mut expression, &HashMap::new(), &functions, "fixture");
        assert_eq!(expression, once);
    }
}

/// A custom push method cannot overwrite a nominal constructor's checked type.
#[test]
fn push_specialization_refines_empty_values_without_retyping_initializers() {
    let custom = CoreExpr::Cast {
        expr: Box::new(CoreExpr::ConstructorCall {
            type_args: Vec::new(),
            constructor: "Buffer".to_string(),
            constructor_identity: Some("fixture.Buffer".to_string()),
            args: vec![],
        }),
        target_type: CoreType::Named("fixture.Buffer".to_string()),
    };
    let mut bindings = vec![CoreLetBinding {
        pattern: CorePattern::Var("state".to_string()),
        value: custom.clone(),
    }];
    let body = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("state".to_string())),
        method: "push".to_string(),
        target: None,
        type_args: Vec::new(),
        args: vec![CoreExpr::Int(1)],
        effects: CoreEffectSet {
            effects: vec!["receiver_mutation".to_string()],
        },
    };
    specialize_collection_new_bindings(
        &mut bindings,
        &body,
        &HashMap::new(),
        &HashMap::new(),
        "fixture",
    );
    assert_eq!(bindings[0].value, custom);
    bindings[0].value = CoreExpr::List(vec![]);
    specialize_collection_new_bindings(
        &mut bindings,
        &body,
        &HashMap::new(),
        &HashMap::new(),
        "fixture",
    );
    assert_eq!(bindings[0].value, CoreExpr::List(vec![]));
    let mut mutation = body;
    assert_eq!(
        super::super::specialize_expr(
            &mut mutation,
            &HashMap::from([(
                "state".to_string(),
                CoreType::List(Box::new(CoreType::Never))
            )]),
            &HashMap::new(),
            "fixture",
        ),
        Some(CoreType::List(Box::new(CoreType::Int)))
    );
    let CoreExpr::Intrinsic(call) = mutation else {
        panic!("expected concrete persistent push");
    };
    assert_eq!(
        call.id,
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListPush)
    );
    assert!(
        matches!(&call.args[0], CoreExpr::Cast { target_type: CoreType::List(element), .. } if **element == CoreType::Int)
    );
    assert_eq!(call.args[1], CoreExpr::Int(1));
}

/// An unresolved list result follows the concrete type proven by mutation.
#[test]
fn unresolved_list_cast_tracks_specialized_mutation_result() {
    let concrete = CoreType::List(Box::new(CoreType::Int));
    for (unresolved, receiver) in [
        (
            CoreType::List(Box::new(CoreType::Deferred)),
            concrete.clone(),
        ),
        (
            CoreType::List(Box::new(CoreType::Never)),
            CoreType::List(Box::new(CoreType::Never)),
        ),
        (
            CoreType::List(Box::new(CoreType::Dynamic)),
            concrete.clone(),
        ),
        (
            CoreType::List(Box::new(CoreType::Named("Dynamic".to_string()))),
            concrete.clone(),
        ),
    ] {
        let mut expression = CoreExpr::Cast {
            expr: Box::new(CoreExpr::MutableReceiverCall {
                receiver: Box::new(CoreExpr::Var("state".to_string())),
                method: "push".to_string(),
                target: None,
                type_args: Vec::new(),
                args: vec![CoreExpr::Int(1)],
                effects: CoreEffectSet {
                    effects: vec!["receiver_mutation".to_string()],
                },
            }),
            target_type: unresolved.clone(),
        };

        assert_eq!(
            super::super::specialize_expr(
                &mut expression,
                &HashMap::from([("state".to_string(), receiver)]),
                &HashMap::new(),
                "fixture",
            ),
            Some(concrete.clone())
        );
        let CoreExpr::Cast { expr, target_type } = expression else {
            panic!("expected retained checked cast");
        };
        assert_eq!(target_type, concrete);
        assert!(matches!(
            expr.as_ref(),
            CoreExpr::Intrinsic(call)
                if call.return_type == target_type
                    && call.id == CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListPush)
        ));
    }
}

/// Qualified and local nominal constructors contextualize their collection fields.
#[test]
fn struct_constructor_specializes_collection_arguments_without_widening_foreign_names() {
    let concrete = CoreType::Apply {
        constructor: "Map".to_owned(),
        args: vec![CoreType::String, CoreType::Int],
    };
    let generic = CoreType::Named("Map".to_owned());
    let expected = CoreType::Struct {
        name: "fixture.State".to_owned(),
        fields: std::sync::Arc::from([CoreStructTypeField {
            name: "values".to_owned(),
            ty: concrete.clone(),
            is_private: false,
        }]),
    };
    for (constructor, identity, accepted) in [
        ("State", None, true),
        ("fixture.State", None, true),
        ("State", Some("fixture.State"), true),
        ("State", Some("State"), true),
        ("other.State", None, false),
        ("State", Some("other.State"), false),
    ] {
        let mut expression = CoreExpr::ConstructorCall {
            type_args: Vec::new(),
            constructor: constructor.to_owned(),
            constructor_identity: identity.map(str::to_owned),
            args: vec![CoreExpr::Intrinsic(CoreIntrinsicCall {
                id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::MapNew),
                args: Vec::new(),
                return_type: generic.clone(),
                effects: CoreEffectSet {
                    effects: Vec::new(),
                },
                span: crate::terlan_syntax::span::Span { start: 0, end: 0 },
            })],
        };
        specialize_expected_collection_new(&mut expression, &expected, &HashMap::new(), "fixture");
        let CoreExpr::ConstructorCall { args, .. } = expression else {
            panic!("expected unchanged constructor shape");
        };
        let CoreExpr::Intrinsic(call) = &args[0] else {
            panic!("expected map intrinsic");
        };
        assert_eq!(
            call.return_type,
            if accepted {
                concrete.clone()
            } else {
                generic.clone()
            }
        );
    }
}

#[test]
fn nested_output_waits_for_a_witness_before_casting() {
    let signature = FunctionSignature {
        generic_params: vec!["Provider".into(), "Output".into()],
        params: vec![CoreType::Named("Provider".into())],
        result: CoreType::Apply {
            constructor: "Entry".into(),
            args: vec![
                CoreType::Named("Provider".into()),
                CoreType::Named("Output".into()),
            ],
        },
    };
    let args = [Some(CoreType::Int)];
    assert_eq!(
        super::super::instantiated_result_type(&signature, &[], &args),
        None
    );
    assert_eq!(
        super::super::instantiated_result_type(&signature, &[CoreType::Int, CoreType::Bool], &args),
        Some(CoreType::Apply {
            constructor: "Entry".into(),
            args: vec![CoreType::Int, CoreType::Bool]
        }),
    );
}

#[test]
fn trait_result_reaches_nested_tuple_and_constructor_across_binders() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module output_bound.PathTest.
import std.core.Result.{Ok}.
import output_bound.Counter.{Counter, Reading, Failed}.
import output_bound.Source.{Source}.
import output_bound.Sample.{Sample}.
import output_bound.Path.{Path}.
import output_bound.Experiment.{Experiment, Problem, evaluate_path}.
pub check(): Bool ->
    let experiment = Experiment(Counter(7));
    when {
        Ok(path) <- experiment.evaluate_path()
    } else {
        _ -> false
    };
    path.trace and path.sample.value.number == 7.
"#,
        r#"
module output_bound.Experiment.
import std.core.Option.{Some, None}.
import std.core.Result.{Result, Ok, Err}.
import output_bound.Source.{Source}.
import output_bound.Sample.{Sample}.
import output_bound.Path.{Path}.
pub type BadTrace.
pub type FailedRead.
pub type Problem[F] = BadTrace | {FailedRead, F}.
pub struct Experiment[Population] {source: Population, }.
pub constructor Experiment[Population] {
    (source: Population): Experiment[Population] -> Experiment {source: source}
}.
(experiment: Experiment[Population]) execute[Population: Source[State, Failure], State, Failure](
    trace: Bool,
): Result[{Sample[Population, State], Bool}, Problem[Failure]] ->
    case experiment.source.read() {
        Ok(value) -> Ok({Sample(experiment.source, value), trace});
        Err(reason) -> Err({FailedRead, reason})
    }.
pub (experiment: Experiment[P]) evaluate_path[P: Source[S, F], S, F](): Result[Path[P, S], Problem[F]] ->
    case experiment.execute(true) {
        Err(reason) -> Err(reason);
        Ok({comparison, trace}) -> case Path(comparison, trace) {
            None -> Err(BadTrace);
            Some(path) -> Ok(path)
        }
    }.
"#,
        r#"
module output_bound.Path.
import std.core.Option.{Option, Some}.
import output_bound.Sample.{Sample}.
pub struct Path[P, S] {sample: Sample[P, S], trace: Bool, }.
pub constructor Path[P, S] {
    (sample: Sample[P, S], trace: Bool): Option[Path[P, S]] ->
        Some(Path {sample: sample, trace: trace})
}.
"#,
        r#"
module output_bound.Sample.
pub struct Sample[Population, State] {source: Population, value: State, }.
pub constructor Sample[Population, State] {
    (source: Population, value: State): Sample[Population, State] ->
        Sample {source: source, value: value}
}.
"#,
        r#"
module output_bound.Counter.
import std.core.Result.{Result, Ok}.
import output_bound.Source.{Source}.
pub struct Counter { value: Int, }.
pub constructor Counter {
    (value: Int): Counter -> Counter {value: value}
}.
pub struct Reading { number: Int, }.
pub type Failed.
pub impl Source[Reading, Failed] for Counter {
    (source: Counter) read(): Result[Reading, Failed] -> Ok(Reading {number: source.value}).
}.
"#,
        r#"
module output_bound.Source.
import std.core.Result.{Result}.
pub trait Source[P, S, F] {
    (source: P) read(): Result[S, F].
}.
"#,
    ]);
}

#[test]
fn repeated_union_context_preserves_the_producers_tuple_layout() {
    use crate::terlan_typeck::CoreTupleTypeElem::{Field, Type};
    let tag = Type(CoreType::AtomLiteral("present".into()));
    let source = CoreType::Tuple(vec![tag.clone(), Type(CoreType::Int)]);
    let expected = CoreType::Union(vec![
        CoreType::AtomLiteral("missing".into()),
        CoreType::Tuple(vec![
            tag,
            Field {
                name: "value".into(),
                ty: CoreType::Int,
            },
        ]),
    ]);
    for producer in [
        CoreExpr::Var("sample".into()),
        CoreExpr::Call {
            function: "bare".into(),
            type_args: vec![],
            args: vec![],
        },
    ] {
        let mut argument = CoreExpr::Cast {
            expr: Box::new(CoreExpr::Cast {
                expr: Box::new(producer),
                target_type: source.clone(),
            }),
            target_type: expected.clone(),
        };
        let original = argument.clone();
        for _ in 0..2 {
            specialize_expected_collection_new(
                &mut argument,
                &expected,
                &HashMap::new(),
                "fixture",
            );
            assert_eq!(argument, original);
            specialize_expr(&mut argument, &HashMap::new(), &HashMap::new(), "fixture");
            assert_eq!(argument, original);
        }
    }
}

#[test]
fn projected_constructor_waits_for_the_bound_receiver_result() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module projection.Consumer.
import std.core.Option.{Some, None}.
import std.core.Result.{Result, Ok}.
import projection.Swarm.{Driver, PopulationModel, Replay, Panel, start, step, settle_panel}.
struct Model { id: Int }.
struct Snapshot { id: Int }.
impl PopulationModel[Snapshot, String] for Model {
    (owner: Model) initial(): Result[Snapshot, String] ->
        Ok(Snapshot(id = owner.id)).
}.
pub check(): Bool ->
    let driver = Driver(owner = Model(id = 9));
    when {
        Ok(start) <- driver.start();
        Some(one) <- Replay(start);
        Ok(two) <- one.step(driver);
        Ok(three) <- two.step(driver);
        Some(initial_panel) <- Panel(one.reference);
        Some(after_two) <- initial_panel.settle_panel(three.reference)
    } else { _ -> false };
    after_two.source.state.id == 9.
"#,
        r#"
module projection.Swarm.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.

pub trait PopulationModel[Population, State, Failure] {
    (owner: Population) initial(): Result[State, Failure].
}.
pub struct Swarm[Population, State] { owner: Population, state: State }.
pub struct Driver[Population] { owner: Population }.
pub (driver: Driver[Population]) start[Population: PopulationModel[State, Failure], State, Failure](): Result[Swarm[Population, State], Failure] ->
    when { Ok(state) <- driver.owner.initial() } else { Err(error) -> Err(error) };
    Ok(Swarm(owner = driver.owner, state = state)).
pub struct Replay[Population, State] { reference: Swarm[Population, State] }.
pub constructor Replay[Population, State] {
    (first: Swarm[Population, State]): Option[Replay[Population, State]] ->
        Some(Replay { reference: first })
}.
pub (item: Replay[P, S]) step[P: PopulationModel[S, F], S, F](driver: Driver[P]): Result[Replay[P, S], F] ->
    when { Ok(state) <- driver.owner.initial() } else { Err(error) -> Err(error) };
    Ok(Replay { reference: Swarm(owner = item.reference.owner, state = state) }).
pub struct Panel[P, S] { source: Swarm[P, S] }.
pub constructor Panel[P, S] {
    (start: Swarm[P, S]): Option[Panel[P, S]] ->
        Some(Panel { source: start })
}.
pub (panel: Panel[P, S]) settle_panel[P, S](current: Swarm[P, S]): Option[Panel[P, S]] ->
    if { panel.source == current -> Some(panel); true -> None }.
"#,
        include_str!("../../../../../../std/core/Option.terl"),
        include_str!("../../../../../../std/core/Result.terl"),
    ]);
}

#[test]
fn repeated_projected_arguments_require_the_same_owner_and_order() {
    let named = |name: &str| CoreType::Named(name.into());
    let applied = |name: &str, a: &str, b: &str| CoreType::Apply {
        constructor: name.into(),
        args: vec![named(a), named(b)],
    };
    let signature = FunctionSignature {
        generic_params: vec!["Population".into(), "State".into()],
        params: vec![
            applied("Panel", "Population", "State"),
            applied("Swarm", "Population", "State"),
        ],
        result: applied("Panel", "Population", "State"),
    };
    let instantiate = |receiver, projected| {
        super::super::instantiated_result_type(&signature, &[], &[receiver, projected])
    };
    let panel = applied("Panel", "domain.Model", "domain.Snapshot");
    let swarm = applied("Swarm", "domain.Model", "domain.Snapshot");
    assert_eq!(instantiate(None, None), None);
    assert_eq!(
        instantiate(Some(panel.clone()), Some(swarm.clone())),
        Some(panel.clone())
    );
    for invalid in [
        applied("Swarm", "other.Model", "domain.Snapshot"),
        applied("Swarm", "domain.Snapshot", "domain.Model"),
    ] {
        assert_eq!(instantiate(Some(panel.clone()), Some(invalid)), None);
    }
    let symbolic = applied("Swarm", "Population", "State");
    assert_eq!(
        instantiate(None, Some(symbolic)),
        Some(signature.result.clone())
    );
}
