use super::branches::common_branch_type;
use super::*;
use crate::terlan_typeck::{CoreLetBinding, CorePattern};

#[test]
fn generic_record_inside_result_keeps_its_nominal_arguments() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module record_result.
pub struct Loaded[Key, Value] { key: Key, value: Value, revision: Int }.
pub type Saved[T] = {Atom["saved"], value: T}.
pub type Missing.
pub type Failed.
pub type Outcome[T] = Saved[T] | Missing | Failed.
change[K, V](key: K, value: V): Outcome[Loaded[K, V]] ->
    Saved(Loaded(key = key, value = value, revision = 2)).
wrap[T](result: Outcome[T]): Outcome[Outcome[T]] -> Saved(result).
pub check(): Bool ->
    let saved = change("key", "title");
    wrap(saved) == Saved(saved) and wrap[Loaded[String, String]](saved) == Saved(saved).
"#]);
}

#[test]
fn nested_callback_after_when_captures_success_values_and_preserves_failures() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module nested_callback.
pub type Accepted[T] = {Atom["accepted"], value: T}.
pub type Rejected.
pub type Answer[T] = Accepted[T] | Rejected.
apply[T](value: Int, callback: (Int) -> Answer[T]): Answer[T] -> callback(value).
get(value: Int): Answer[Int] -> if { value < 0 -> Rejected; _ -> Accepted(value) }.
reader(): (Int) -> Answer[Int] ->
    (project: Int) -> case project {
        0 -> Rejected;
        value -> when {
            Accepted(pool) <- get(value)
        } else { Rejected -> Rejected };
        apply[Int](pool, (connection) -> Accepted(connection + project))
    }.
pub check(): Bool ->
    let read = reader();
    read(3) == Accepted(6) and read(-1) == Rejected and read(0) == Rejected.
"#]);
}

#[test]
fn heterogeneous_lists_infer_all_members_recursively() {
    let variables = HashMap::from([(
        "scalar".into(),
        CoreType::Union(vec![CoreType::Int, CoreType::String]),
    )]);
    let infer = |items| {
        infer_type(
            &CoreExpr::List(items),
            &variables,
            &Default::default(),
            "scope",
        )
    };
    assert_eq!(
        infer(vec![
            CoreExpr::Var("scalar".into()),
            CoreExpr::Int(1),
            CoreExpr::Var("true".into()),
        ]),
        Some(CoreType::List(Box::new(CoreType::Union(vec![
            CoreType::Int,
            CoreType::String,
            CoreType::Bool,
        ]))))
    );
    assert_eq!(
        infer(vec![CoreExpr::Int(1), CoreExpr::Var("unknown".into())]),
        None
    );
    assert_eq!(
        infer(vec![CoreExpr::List(vec![
            CoreExpr::Int(1),
            CoreExpr::Binary("two".into()),
        ])]),
        Some(CoreType::List(Box::new(CoreType::List(Box::new(
            CoreType::Union(vec![CoreType::Int, CoreType::String])
        )))))
    );
}

#[test]
fn record_union_field_specializes_generic_consumer_and_executes() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module record_generic_argument.
pub struct InvalidPage { field: String }.
pub type Unavailable.
pub type Failure = InvalidPage | Unavailable.
identity[T](value: T): T -> value.
message(value: Failure): String -> case value {
    InvalidPage { field: field } -> identity(field);
    Unavailable -> "unavailable"
}.
pub check(): Bool -> message(InvalidPage(field = "page")) == "page"
    and message(Unavailable) == "unavailable".
"#]);
}

#[test]
fn branch_join_preserves_optional_payload_and_rejects_mismatches() {
    let some = |payload| {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".into())),
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: payload,
            },
        ])
    };
    let option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".into()),
        some(CoreType::String),
    ]);
    for branches in [
        vec![some(CoreType::String), option.clone()],
        vec![option.clone(), some(CoreType::String)],
    ] {
        assert_eq!(common_branch_type(branches), Some(option.clone()));
    }
    assert_eq!(common_branch_type(vec![some(CoreType::Int), option]), None);
}

#[test]
fn optional_case_payload_reaches_generic_consumer() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module optional_capture.
import std.core.Option.{None, Some}.
import std.core.Option.
identity[T](value: T): T -> value.
select(primary: Option[String], fallback: Option[String]): String ->
    let captured = case primary {
        Some(value) -> Some(value);
        None -> fallback
    };
    case captured { Some(value) -> identity(value); None -> "absent" }.
pub check(): Bool ->
    select(Some("report"), Some("fallback")) == "report"
        and select(None, Some("fallback")) == "fallback"
        and select(None, None) == "absent".
"#,
        r#"
module std.core.Option.
pub type None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
"#,
    ]);
}

#[test]
fn case_result_local_specializes_generic_calls_and_executes_both_branches() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module case_generic_argument.
identity[T](value: T): T -> value.
select(flag: Bool): String ->
    let value = case flag {
        true -> "present";
        false -> "absent"
    };
    identity(value).
pub check(): Bool -> select(true) == "present" and select(false) == "absent".
"#]);
}

#[test]
fn case_inference_binds_payloads_without_leaking_shadowed_types() {
    use crate::terlan_typeck::CoreCaseClause;
    let outer = HashMap::from([("value".to_string(), CoreType::String)]);
    let mut expression = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Tuple(vec![CoreExpr::Int(42)])),
        clauses: vec![CoreCaseClause {
            binding_success: false,
            pattern: CorePattern::Tuple(vec![CorePattern::Var("value".into())]),
            guard: None,
            body: CoreExpr::Var("value".into()),
        }],
    };
    assert_eq!(
        infer_type(&expression, &outer, &Default::default(), "scope"),
        Some(CoreType::Int)
    );
    let CoreExpr::Case { scrutinee, .. } = &mut expression else {
        unreachable!()
    };
    **scrutinee = CoreExpr::Var("unknown".into());
    assert_eq!(
        infer_type(&expression, &outer, &Default::default(), "scope"),
        None
    );
    assert_eq!(outer["value"], CoreType::String);
}

#[test]
fn case_inference_requires_agreement_between_branch_results() {
    use crate::terlan_typeck::CoreCaseClause;
    for (second, expected) in [
        (CoreExpr::Int(2), Some(CoreType::Int)),
        (CoreExpr::Binary("different".into()), None),
        (CoreExpr::Var("unknown".into()), None),
    ] {
        let expression = CoreExpr::Case {
            scrutinee: Box::new(CoreExpr::Atom("true".into())),
            clauses: vec![
                CoreCaseClause {
                    binding_success: false,
                    pattern: CorePattern::Atom("true".into()),
                    guard: None,
                    body: CoreExpr::Int(1),
                },
                CoreCaseClause {
                    binding_success: false,
                    pattern: CorePattern::Atom("false".into()),
                    guard: None,
                    body: second,
                },
            ],
        };
        assert_eq!(
            infer_type(
                &expression,
                &Default::default(),
                &Default::default(),
                "scope"
            ),
            expected
        );
    }
}

#[test]
fn record_updates_preserve_the_receivers_concrete_generic_type() {
    let ty = CoreType::Apply {
        constructor: "app.Holder".into(),
        args: vec![CoreType::Int],
    };
    let variables = HashMap::from([("base".into(), ty.clone())]);
    let expr = CoreExpr::RecordUpdate {
        base: Box::new(CoreExpr::Var("base".into())),
        name: "app.Holder".into(),
        fields: vec![],
    };
    assert_eq!(
        infer_type(&expr, &variables, &Default::default(), "app"),
        Some(ty)
    );
    assert_eq!(
        infer_type(&expr, &Default::default(), &Default::default(), "app"),
        None
    );
}

#[test]
fn lambda_inference_requires_checked_parameters_and_preserves_shadowing() {
    let outer = HashMap::from([("value".to_string(), CoreType::String)]);
    let mut expression = CoreExpr::Lam {
        params: vec![CorePattern::Var("value".to_string())],
        parameter_types: vec![Some(CoreType::Int)],
        body: Box::new(CoreExpr::Var("value".to_string())),
    };
    assert_eq!(
        infer_type(&expression, &outer, &Default::default(), "scope"),
        Some(CoreType::Arrow {
            params: vec![CoreType::Int],
            return_type: Box::new(CoreType::Int)
        })
    );
    let CoreExpr::Lam {
        parameter_types, ..
    } = &mut expression
    else {
        unreachable!()
    };
    parameter_types[0] = None;
    assert_eq!(
        infer_type(&expression, &outer, &Default::default(), "scope"),
        None
    );
    assert_eq!(outer["value"], CoreType::String);
}

#[test]
fn let_inference_uses_local_patterns_and_does_not_leak_shadowed_types() {
    let outer = HashMap::from([("value".to_string(), CoreType::String)]);
    for (value, expected) in [
        (CoreExpr::Int(42), Some(CoreType::Int)),
        (CoreExpr::Var("unknown".to_string()), None),
    ] {
        let expression = CoreExpr::Let {
            bindings: vec![CoreLetBinding {
                pattern: CorePattern::Var("value".to_string()),
                value,
            }],
            body: Box::new(CoreExpr::Var("value".to_string())),
        };
        assert_eq!(
            infer_type(&expression, &outer, &Default::default(), "scope"),
            expected
        );
    }
    assert_eq!(outer.get("value"), Some(&CoreType::String));
    let expression = CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Tuple(vec![
                CorePattern::Var("value".to_string()),
                CorePattern::Var("other".to_string()),
            ]),
            value: CoreExpr::Tuple(vec![CoreExpr::Int(42), CoreExpr::Atom("true".to_string())]),
        }],
        body: Box::new(CoreExpr::Var("other".to_string())),
    };
    assert_eq!(
        infer_type(&expression, &outer, &Default::default(), "scope"),
        Some(CoreType::Bool)
    );
}

#[test]
fn numeric_binary_inference_promotes_float_in_either_operand() {
    let variables = HashMap::from([
        ("integer".to_string(), CoreType::Int),
        ("floating".to_string(), CoreType::Float),
        ("number".to_string(), CoreType::Number),
        ("text".to_string(), CoreType::String),
        ("boolean".to_string(), CoreType::Bool),
    ]);
    for (operator, left, right, expected) in [
        ("*", "integer", "floating", CoreType::Float),
        ("*", "floating", "integer", CoreType::Float),
        ("+", "integer", "integer", CoreType::Int),
        ("+", "number", "integer", CoreType::Number),
        ("+", "text", "text", CoreType::String),
        ("div", "integer", "integer", CoreType::Int),
        ("&", "integer", "integer", CoreType::Int),
        ("<", "integer", "floating", CoreType::Bool),
        ("and", "boolean", "boolean", CoreType::Bool),
    ] {
        let expression = CoreExpr::BinaryOp {
            operator: operator.to_string(),
            left: Box::new(CoreExpr::Var(left.to_string())),
            right: Box::new(CoreExpr::Var(right.to_string())),
        };
        assert_eq!(
            infer_type(&expression, &variables, &Default::default(), "scope"),
            Some(expected),
        );
    }
    assert_eq!(
        super::super::super::expression::infer_core_binary_type(
            "unsupported",
            Some(CoreType::Int),
            Some(CoreType::Int),
        ),
        None,
    );
    assert_eq!(
        super::super::super::expression::infer_core_binary_type("+", None, Some(CoreType::Int),),
        None,
    );
}

fn provider(source: &str) -> crate::terlan_typeck::CoreModule {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved)
}

#[test]
fn nested_receiver_witness_is_not_a_generic_argument() {
    let modules = [provider("module nested. pub identity[T](x: T): T -> x.")];
    let templates = super::super::application_callable_templates(&modules);
    let infer = |mut type_args: Vec<CoreType>| {
        type_args.insert(
            0,
            CoreType::Apply {
                constructor: "$terlan.receiver.evidence".into(),
                args: vec![CoreType::Int],
            },
        );
        let inner = CoreExpr::Call {
            function: "nested.identity".into(),
            type_args,
            args: vec![CoreExpr::Int(7)],
        };
        infer_call_type(
            "nested.identity",
            &[inner],
            &[],
            &HashMap::new(),
            &templates,
            "consumer",
        )
    };
    assert_eq!(infer(vec![]), Some(CoreType::Int));
    assert_eq!(infer(vec![CoreType::Int]), Some(CoreType::Int));
    assert_eq!(infer(vec![CoreType::String]), None);
}

#[test]
fn fallback_inference_keeps_overloads_and_direct_resolution_local() {
    let modules = [
        provider("module first. pub pick(x: Int): Int -> x."),
        provider("module second. pub pick(x: Bool): Bool -> x."),
        provider("module third. pub unrelated(x: Int): Bool -> false."),
        provider("module fourth. pub pick(x: Int): Bool -> true."),
    ];
    let candidates = super::super::application_callable_templates(&modules[..3]);
    let ambiguous = super::super::application_callable_templates(&modules);
    let infer = |templates: &CallableTemplates, function: &str| {
        infer_call_type(
            function,
            &[CoreExpr::Int(1)],
            &[],
            &HashMap::new(),
            templates,
            "consumer",
        )
    };
    assert_eq!(infer(&candidates, "contract.pick"), Some(CoreType::Int));
    assert_eq!(infer(&ambiguous, "contract.pick"), None);
    assert_eq!(infer(&ambiguous, "first.pick"), Some(CoreType::Int));
    assert_eq!(infer(&ambiguous, "contract.missing"), None);
}

#[test]
fn checked_trait_result_precedes_unrelated_same_named_functions() {
    let owner = provider(
        "module dispatch.Owner.
         pub trait Mapper[T] { (value: T) mapper(): (Int) -> Int. }.
         pub impl Mapper for Int {
             (value: Int) mapper(): (Int) -> Int -> ((x: Int) -> x + value).
         }.",
    );
    let identity = owner
        .functions
        .iter()
        .find_map(|function| function.trait_method.as_ref())
        .unwrap();
    let specific = identity.dispatch_owner();
    let bound = crate::terlan_typeck::bound_trait_dispatch_owner(&identity.trait_name);
    let unrelated = provider("module unrelated. pub mapper(value: Int): Bool -> true.");
    let templates = super::super::application_callable_templates(&[owner, unrelated]);
    for owner in [specific, bound] {
        let result = infer_call_type(
            &format!("{owner}.mapper"),
            &[CoreExpr::Int(3)],
            &[],
            &HashMap::new(),
            &templates,
            "dispatch.Consumer",
        );
        assert_eq!(
            result,
            Some(CoreType::Arrow {
                params: vec![CoreType::Int],
                return_type: Box::new(CoreType::Int),
            })
        );
    }
}

#[test]
fn guarded_generic_record_keeps_its_layout_across_cleanup() {
    let source = r#"
module cleanup.
import std.core.Option.{Some, None, Option}.
pub struct A { n: Int }.
pub struct B { s: String }.
pub struct Box[T] { token: T, count: Int }.
wrap[T](value: T, source: Option[Int]): Option[Box[T]] ->
    when { Some(k) <- source } else { _ -> None };
    let result = case Some(k) {
        Some(n) -> if {
            n > 0 -> Some(Box {token: value, count: n});
            true -> None
        };
        _ -> None
    };
    retire(k);
    result.
retire(n: Int): Unit -> let _drop = n; Unit.
pub check(): Bool ->
    when {
        Some(x) <- wrap(A {n: 2}, Some(3));
        Some(y) <- wrap(B {s: "b"}, Some(4));
        None <- wrap(A {n: 1}, Some(0));
        None <- wrap(B {s: "fallback"}, None)
    } else { _ -> false };
    x.token.n == 2 and y.token.s == "b" and x.count + y.count == 7.
"#;
    for program in [
        source.to_owned(),
        source
            .replace("retire(k);", "let alias = result; retire(k);")
            .replace("    result.", "    alias."),
    ] {
        crate::compiler::native_ir::source_constructor_test::check_sources(&[
            &program,
            include_str!("../../../../../../std/core/Option.terl"),
        ]);
    }
}

#[test]
fn contextual_parameters_require_concrete_agreement_for_every_owner() {
    let core = crate::compiler::native_ir::source_constructor_test::checked_provider(
        "module app.Payloads.
         pub struct Payload { id: String }.
         pub echo(items: List[Payload]): List[Payload] -> items.",
    );
    let echo = core.functions.iter().find(|f| f.name == "echo").unwrap();
    let mut candidates = [echo.clone(), echo.clone()];
    let payload = CoreType::Named("Payload".into());
    for candidate in &mut candidates {
        candidate.params[0].core_ty = Some(CoreType::List(Box::new(payload.clone())));
    }
    let parameters = common_concrete_parameters(&candidates).unwrap();
    assert!(std::ptr::eq(parameters, candidates[0].params.as_slice()));
    candidates[1].generic_params.push("Payload".into());
    assert!(common_concrete_parameters(&candidates).is_none());
    candidates[1].generic_params.clear();
    candidates[1].params[0].core_ty = Some(CoreType::List(Box::new(CoreType::String)));
    assert!(common_concrete_parameters(&candidates).is_none());
    candidates[1].params[0].core_ty = None;
    assert!(common_concrete_parameters(&candidates).is_none());
    candidates[1].params.clear();
    assert!(common_concrete_parameters(&candidates).is_none());
}

#[test]
fn receiver_parameters_stay_local_and_preserve_signature_order() {
    use super::super::{
        generic_parameters, has_generic_parameters, materialize_nominal_parameters,
    };
    let mut modules = ["Left", "Right"].map(|owner| {
        let mut core = provider(&format!(
            "module app.{owner}. pub struct Envelope[{owner}Item] {{ item: {owner}Item }}.
             pub project(value: String): String -> value."
        ));
        let function = core
            .functions
            .iter_mut()
            .find(|f| f.name == "project")
            .unwrap();
        let applied = |name: &str, arg: &str| CoreType::Apply {
            constructor: name.into(),
            args: vec![CoreType::Named(arg.into())],
        };
        function.params[0].core_ty = Some(CoreType::Arrow {
            params: vec![
                CoreType::Named("Z".into()),
                applied("Envelope", &format!("{owner}Item")),
            ],
            return_type: Box::new(CoreType::List(Box::new(applied(
                "app.Left.Envelope",
                "LeftItem",
            )))),
        });
        function.core_return_type = Some(CoreType::Named("A".into()));
        assert!(has_generic_parameters(function));
        assert_eq!(generic_parameters(function), ["A", "Z"]);
        core
    });
    let original = modules.clone();
    for order in [false, true] {
        modules.clone_from(&original);
        if order {
            modules.reverse();
        }
        materialize_nominal_parameters(&mut modules);
        materialize_nominal_parameters(&mut modules);
        for core in &modules {
            let f = core.functions.iter().find(|f| f.name == "project").unwrap();
            let expected = if core.module == "app.Left" {
                vec!["A", "Z", "LeftItem"]
            } else {
                vec!["A", "Z", "RightItem", "LeftItem"]
            };
            assert_eq!(f.generic_params, expected);
        }
    }
}

#[test]
fn implicit_parameter_search_separates_source_names_from_storage() {
    use super::super::{generic_parameters, has_generic_parameters};
    let mut core = provider("module app.Unit. pub echo(item: String): String -> item.");
    let f = core
        .functions
        .iter_mut()
        .find(|f| f.name == "echo")
        .unwrap();
    for (nested, implicit, deferred, dynamic) in [
        (CoreType::Named("T".into()), true, false, false),
        (CoreType::Named("Item".into()), false, false, false),
        (CoreType::Named("Dynamic".into()), false, false, true),
        (CoreType::Dynamic, false, false, true),
        (CoreType::Term, false, false, false),
        (CoreType::Deferred, false, true, false),
        (
            CoreType::ValuedUnion {
                owner: "app.Flags".into(),
                representation: Box::new(CoreType::Named("T".into())),
            },
            false,
            false,
            false,
        ),
        (
            CoreType::ValuedUnion {
                owner: "app.Flags".into(),
                representation: Box::new(CoreType::Deferred),
            },
            false,
            true,
            false,
        ),
    ] {
        let ty = CoreType::Tuple(vec![CoreTupleTypeElem::Field {
            name: "wrap".into(),
            ty: CoreType::Arrow {
                params: vec![CoreType::Bool],
                return_type: Box::new(CoreType::List(Box::new(nested))),
            },
        }]);
        assert_eq!(contains_implicit_generic_type(&ty), implicit || deferred);
        assert_eq!(ty.contains_dynamic_or_deferred(), dynamic || deferred);
        assert_eq!(ty.contains_deferred(), deferred);
        assert_eq!(ty.contains_dynamic(), dynamic);
        f.core_return_type = Some(ty);
        assert_eq!(has_generic_parameters(f), implicit);
        assert_eq!(!generic_parameters(f).is_empty(), implicit);
    }
}

#[test]
fn indexed_fallback_keeps_qualified_suffixes_arity_and_provider_order() {
    let modules = [
        provider("module z.pkg. pub pick(x: Bool): Bool -> x."),
        provider("module a.pkg. pub pick(x: Int): Int -> x."),
        provider("module otherpkg. pub pick(x: String): String -> x."),
        provider("module b.pkg. pub pick(x: Int, y: Int): Int -> x."),
    ];
    let mut templates = super::super::application_callable_templates(&modules);
    for name in ["pick", "pkg.pick", "otherpkg.pick", "kg.pick", "missing"] {
        for arity in 0..=2 {
            let suffix = format!(".{name}");
            let expected = templates
                .functions
                .iter()
                .filter(|((key, n), _)| *n == arity && key.ends_with(&suffix))
                .map(|(_, group)| group.as_slice())
                .collect::<Vec<_>>();
            let actual = templates.functions.suffix(name, arity).collect::<Vec<_>>();
            assert_eq!(actual, expected, "{name}/{arity}");
        }
    }
    assert!(callable_templates(&templates, "app", "pkg.pick", 1).is_none());
    let key = ("z.pkg.pick".to_owned(), 1);
    let removed = templates.functions.remove(&key).unwrap();
    let [local] = callable_templates(&templates, "app", "pkg.pick", 1).unwrap() else {
        panic!("expected the remaining provider");
    };
    assert_eq!(local.name, "a.pkg.pick");
    templates.functions.insert(key, removed);
    assert!(callable_templates(&templates, "app", "pkg.pick", 1).is_none());
}

#[test]
fn indexed_trait_lookup_keeps_each_checked_declaration_exactly_once() {
    let modules = [provider(
        "module traits.Owner.
         pub trait Mapper[T] { (value: T) mapper(): Bool. }.
         pub impl Mapper for Bool { (value: Bool) mapper(): Bool -> value. }.",
    )];
    let mut templates = super::super::application_callable_templates(&modules);
    let methods =
        |catalog: &CallableTemplates| catalog.functions.implementations("mapper", 1).count();
    assert_eq!(methods(&templates), 1);
    let method = templates
        .functions
        .implementations("mapper", 1)
        .next()
        .unwrap()
        .clone();
    let key = (method.name.clone(), method.arity);
    let mut ordinary = method.clone();
    ordinary.trait_method = None;
    templates
        .functions
        .insert(key.clone(), vec![method.clone(), ordinary, method]);
    assert_eq!(methods(&templates), 2);
    assert_eq!(templates.functions.implementations("mapper", 2).count(), 0);
    templates.functions.remove(&key);
    assert_eq!(methods(&templates), 0);
}

/// A forwarding proof is conditional on the exact provider, arity and
/// revision. Both successful and unsuccessful lookups must be invalidated.
#[test]
fn empty_producer_proofs_follow_the_active_declarations() {
    let modules = [
        provider("module a.Open. pub leaf(): List[Int] -> []. pub middle(): List[Int] -> leaf(). pub run(): List[Int] -> middle()."),
        provider("module b.Open. pub leaf(): List[Int] -> [1]. pub middle(): List[Int] -> leaf(). pub run(): List[Int] -> middle()."),
    ];
    let mut templates = super::super::application_callable_templates(&modules);
    let proves = |templates: &CallableTemplates, name: &str| {
        let entry = &templates.functions[&(name.to_owned(), 0)][0];
        templates.returns_empty_list(entry, "host")
    };
    for _ in 0..2 {
        assert!(proves(&templates, "a.Open.run"));
        assert!(!proves(&templates, "b.Open.run"));
    }
    let key = ("a.Open.leaf".to_owned(), 0);
    let leaf = templates.functions.get_mut(&key).unwrap();
    leaf[0].clauses[0].body.core_expr = Some(CoreExpr::List(vec![CoreExpr::Int(1)]));
    assert!(!proves(&templates, "a.Open.run"));
    let leaf = templates.functions.get_mut(&key).unwrap();
    leaf[0].clauses[0].body.core_expr = Some(CoreExpr::List(Vec::new()));
    assert!(proves(&templates, "a.Open.run"));
    let leaf = templates.functions.get_mut(&key).unwrap();
    leaf.push(leaf[0].clone());
    assert!(!proves(&templates, "a.Open.run"));
    let leaf = templates.functions.get_mut(&key).unwrap();
    leaf.pop();
    leaf[0].clauses[0].body.core_expr = Some(CoreExpr::Call {
        function: "a.Open.middle".into(),
        args: vec![],
        type_args: vec![],
    });
    assert!(!proves(&templates, "a.Open.run"));
}
