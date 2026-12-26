use super::*;

#[test]
fn boundary_adaptation_uses_only_the_exact_bottom_list_witness() {
    let bottom = CoreType::List(Box::new(CoreType::Never));
    let expected = CoreType::List(Box::new(CoreType::Int));
    let source = CoreExpr::Var("values".into());
    for ty in [
        bottom.clone(),
        expected.clone(),
        CoreType::List(Box::new(bottom.clone())),
        CoreType::Apply {
            constructor: "app.List".into(),
            args: vec![CoreType::Never],
        },
    ] {
        let variables = HashMap::from([(
            "values".into(),
            crate::compiler::native_ir::native_type(Some(&ty), &ty.contract_text()).unwrap(),
        )]);
        let adapted = at_boundary(
            &source,
            &expected,
            &variables,
            &HashMap::new(),
            &Default::default(),
        );
        assert_eq!(adapted.is_some(), ty == bottom);
        assert!(at_boundary(
            &source,
            &bottom,
            &variables,
            &HashMap::new(),
            &Default::default()
        )
        .is_none());
    }
    assert!(at_boundary(
        &CoreExpr::List(vec![]),
        &expected,
        &HashMap::new(),
        &HashMap::new(),
        &Default::default()
    )
    .is_none());
}

#[test]
fn boundary_adaptation_retains_a_callable_producer_once() {
    let bottom = CoreType::List(Box::new(CoreType::Never));
    let source = CoreExpr::Call {
        function: "produce".into(),
        type_args: vec![],
        args: vec![],
    };
    let functions = HashMap::from([(
        ("produce".into(), 0),
        crate::compiler::native_ir::native_type(Some(&bottom), &bottom.contract_text()).unwrap(),
    )]);
    let adapted = at_boundary(
        &source,
        &CoreType::List(Box::new(CoreType::Int)),
        &HashMap::new(),
        &functions,
        &Default::default(),
    )
    .unwrap();
    let CoreExpr::Let { bindings, .. } = adapted else {
        panic!("producer sequence")
    };
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].value, source);
}

#[test]
fn bottom_adaptation_retains_one_evaluation_of_the_producer() {
    let source = CoreExpr::Call {
        function: "produce_with_effects".to_string(),
        type_args: vec![],
        args: vec![CoreExpr::Int(42)],
    };
    let expected = CoreType::List(Box::new(CoreType::String));
    let mut expression = source.clone();
    coerce(
        &mut expression,
        &CoreType::List(Box::new(CoreType::Never)),
        &expected,
    );
    let CoreExpr::Let { bindings, body } = &expression else {
        panic!("producer must execute");
    };
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].value, source);
    assert_eq!(
        **body,
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(vec![])),
            target_type: expected.clone()
        }
    );
    let once = expression.clone();
    coerce(&mut expression, &expected, &expected);
    assert_eq!(expression, once);
}

#[test]
fn bottom_adaptation_retypes_a_primitive_empty_list_directly() {
    let expected = CoreType::List(Box::new(CoreType::Int));
    let mut expression = CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
        id: CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListNew),
        args: Vec::new(),
        return_type: CoreType::List(Box::new(CoreType::Never)),
        effects: crate::terlan_typeck::CoreEffectSet {
            effects: vec!["pure".to_string()],
        },
        span: crate::terlan_syntax::span::Span::new(0, 1),
    });

    coerce(
        &mut expression,
        &CoreType::List(Box::new(CoreType::Never)),
        &expected,
    );

    assert_eq!(
        expression,
        CoreExpr::Cast {
            expr: Box::new(CoreExpr::List(Vec::new())),
            target_type: expected,
        }
    );
}

#[test]
fn bottom_adaptation_does_not_retype_concrete_or_user_defined_collections() {
    for actual in [
        CoreType::List(Box::new(CoreType::Int)),
        CoreType::Apply {
            constructor: "app.List".to_string(),
            args: vec![CoreType::Never],
        },
        CoreType::List(Box::new(CoreType::List(Box::new(CoreType::Never)))),
    ] {
        let source = CoreExpr::Var("values".to_string());
        let mut expression = source.clone();
        coerce(
            &mut expression,
            &actual,
            &CoreType::List(Box::new(CoreType::String)),
        );
        assert_eq!(expression, source);
    }
}

#[test]
fn empty_list_only_supplies_missing_parameters_of_its_element() {
    let names = ["Key", "Value", "Other"].map(String::from);
    let entry = CoreType::Apply {
        constructor: "example.Entry".into(),
        args: vec![
            CoreType::Named("Key".into()),
            CoreType::Named("Value".into()),
        ],
    };
    let mut bindings = HashMap::from([("Key".into(), CoreType::Int)]);
    bind_missing_element_parameters(&entry, &names, &mut bindings);
    assert_eq!(bindings.len(), 1);
    bind_missing_element_parameters(&CoreType::List(Box::new(entry)), &names, &mut bindings);
    assert_eq!(
        bindings,
        HashMap::from([
            ("Key".into(), CoreType::Int),
            ("Value".into(), CoreType::Never)
        ])
    );
}

#[test]
fn nested_empty_list_specializes_a_fallible_constructor_with_a_receiver() {
    super::super::source_constructor_test::check_sources(&[r#"
module empty_entries.
import std.core.Result.{Result, Err, Ok}.
pub struct Entry[Item] { number: Int, item: Item }.
pub (value: Entry[Item]) validate(): Bool -> value.number >= 0.
pub struct Batch[Item] { entries: List[Entry[Item]] }.
pub constructor Batch[Item] {
    (entries: List[Entry[Item]]): Result[Batch[Item], Int] ->
        case entries {
            [] -> Err(1);
            [first | _rest] ->
                if {
                    not first.validate() -> Err(2);
                    true -> Ok(Batch {entries: entries})
                }
        }
}.
pub (entry: Entry[Item]) read(): Item -> entry.item.
choose[Item](entries: List[Entry[Item]], fallback: Item): Item ->
    case entries { [] -> fallback; [first | _] -> first.read() }.
pub check(): Bool ->
    let empty = [];
    Batch([]) == Err(1)
        and Batch(empty) == Err(1)
        and Batch[Int]([]) == Err(1)
        and Batch([Entry {number: -1, item: 12}]) == Err(2)
        and choose([], 42) == 42
        and choose(empty, "ok") == "ok".
    "#]);
}

#[test]
fn empty_result_evidence_requires_every_arm_and_retains_effects() {
    use crate::terlan_typeck::CoreIfClause;
    let mut adapted = CoreExpr::Call {
        function: "producer".into(),
        type_args: vec![],
        args: vec![],
    };
    let bottom = CoreType::List(Box::new(CoreType::Never));
    let open = CoreType::List(Box::new(CoreType::Term));
    coerce(&mut adapted, &bottom, &open);
    assert!(returns_empty(&adapted));
    assert!(!is_literal(&adapted));
    let branch = |body| CoreIfClause {
        condition: CoreExpr::Atom("true".into()),
        body,
    };
    let empty = CoreExpr::List(vec![]);
    let both = CoreExpr::If {
        clauses: vec![branch(adapted.clone()), branch(empty)],
    };
    assert!(returns_empty(&both));
    let populated = CoreExpr::List(vec![CoreExpr::Int(1)]);
    for clauses in [
        vec![branch(adapted.clone()), branch(populated.clone())],
        vec![branch(populated), branch(adapted)],
        vec![],
    ] {
        assert!(!returns_empty(&CoreExpr::If { clauses }));
    }
}
