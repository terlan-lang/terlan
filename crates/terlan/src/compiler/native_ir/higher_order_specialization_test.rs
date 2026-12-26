//! Tests for bounded private higher-order helper specialization.

use crate::{
    terlan_hir::resolve_syntax_module_output,
    terlan_syntax::parse_module_as_syntax_output,
    terlan_typeck::{
        lower_syntax_module_output_to_core, CoreModule, CoreTraitMethodIdentity, CoreType,
    },
};

use super::{higher_order_specialization::specialize_higher_order_helpers, NativeModule};

#[test]
fn recursive_forwarding_through_public_function_values_preserves_suspension() {
    super::source_constructor_test::check_sources(&[r#"
module recursive_callback_profiles.
import std.collections.List.
pub send(handlers: List[(Int, (Int) -> Int) -> Int], entry: Int): Int ->
    when { [handle | rest] <- handlers } else { _ -> entry };
    handle(entry, (record: Int) -> send(rest, record)).
pub forward(entry: Int, next: (Int) -> Int): Int -> next(entry + 1).
pub stop(entry: Int, _next: (Int) -> Int): Int -> entry.
pub check(): Bool ->
    send([forward, forward], 1) == 3 and send([forward, stop, forward], 1) == 2.
"#]);
}

#[test]
fn pure_closure_factories_register_zero_capture_and_captured_callback_profiles() {
    super::source_constructor_test::check_sources(&[r#"
module factory_callback_profiles.
positive(): (Int) -> Bool -> (value: Int) -> value > 0.
at_least(minimum: Int): (Int) -> Bool -> (value: Int) -> value >= minimum.
pub apply(value: Int, predicate: (Int) -> Bool): Bool -> predicate(value).
pub check(): Bool ->
    apply(7, positive()) and not apply(-1, positive())
        and apply(7, at_least(5)) and not apply(3, at_least(5)).
"#]);
}

#[test]
fn pure_closure_factories_preserve_suspending_callback_profiles() {
    super::source_constructor_test::check_sources(&[r#"
module factory_suspending_callback_profiles.
import std.vm.Process.
at_least(minimum: Int): ((Int) -> Bool) ->
    (value) ->
        let _parked = Process.yield_now();
        value >= minimum.
pub apply(value: Int, predicate: (Int) -> Bool): Bool -> predicate(value).
pub check(): Bool -> apply(7, at_least(5)) and not apply(3, at_least(5)).
"#]);
}

#[test]
fn private_helper_calls_in_collection_payloads_are_rewritten_before_removal() {
    super::source_constructor_test::check_sources(&[r#"
module higher_order_collections.
import std.collections.List.
import std.collections.List.
apply(value: Int, callback: (Int) -> Int): Int -> callback(value).
pub check(): Bool ->
    let offset = 10;
    let values = [apply(1, (value: Int) -> value + offset), apply(2, (value: Int) -> value * 2)];
    let pairs = [{apply(value, (item: Int) -> item + offset), value} | value <- [1, 2]];
    values == [11, 4] and pairs == [{11, 1}, {12, 2}].
"#]);
}

#[test]
fn private_helper_names_can_be_shadowed_by_local_values_and_callbacks() {
    super::source_constructor_test::check_sources(&[r#"
module higher_order_shadowing.
operand(render: (Int) -> Int): Int -> render(2).
select_update(operand: Int): Int -> operand + 1.
pub invoke(operand: (Int) -> Int): Int -> operand(3).
pub check(): Bool ->
    let first = operand((x: Int) -> x + 7);
    let operand = select_update(4);
    first == 9 and operand == 5 and invoke((x: Int) -> x * 2) == 6.
"#]);
}

#[test]
fn private_helper_value_hidden_in_a_collection_is_not_silently_removed() {
    let mut core = core(
        r#"
module higher_order_escape.
apply(value: Int, callback: (Int) -> Int): Int -> callback(value).
pub answer(): Int -> 1.
"#,
    );
    let answer = core
        .functions
        .iter_mut()
        .find(|f| f.name == "answer")
        .unwrap();
    answer.clauses[0].body.core_expr = Some(crate::terlan_typeck::CoreExpr::List(vec![
        crate::terlan_typeck::CoreExpr::Var("apply".into()),
    ]));
    let error = specialize_higher_order_helpers(&mut core).unwrap_err();
    assert!(error.contains("higher_order_escape"), "{error}");
    assert!(core.functions.iter().any(|f| f.name == "apply"));
}

/// Lowers canonical source into CoreIR for specialization tests.
fn core(source: &str) -> CoreModule {
    let module = parse_module_as_syntax_output(source).expect("parse higher-order source");
    let resolved = resolve_syntax_module_output(&module).module;
    lower_syntax_module_output_to_core(&module, &resolved)
}

/// Verifies a private helper accepting a captured lambda disappears before
/// NativeIR admission.
#[test]
fn private_lambda_helper_is_specialized_and_removed() {
    let core = core(
        "module higher_order_lambda.\n\n\
         apply(value: Int, callback: (Int) -> Int): Int -> callback(value).\n\n\
         pub answer(): Int ->\n\
             let offset = 2;\n\
             apply(40, ((value: Int) -> value + offset)).\n",
    );
    let modules = NativeModule::lower_application(&[&core]).expect("specialized native module");

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "answer"));
    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .all(|function| function.name != "apply"));
}

/// Verifies a named local function value becomes a direct native call after
/// private helper specialization.
#[test]
fn private_helper_accepts_named_local_function() {
    let core = core(
        "module higher_order_named.\n\n\
         double(value: Int): Int -> value * 2.\n\n\
         apply(value: Int, callback: (Int) -> Int): Int -> callback(value).\n\n\
         pub answer(): Int -> apply(21, double).\n",
    );
    let modules = NativeModule::lower_application(&[&core]).expect("named callback module");

    assert!(modules
        .iter()
        .flat_map(|module| &module.functions)
        .any(|function| function.name == "double"));
}

/// Verifies an externally reachable function-value ABI survives specialization
/// and lowers through the runtime-owned closure resolver.
#[test]
fn public_higher_order_export_uses_owned_closure_abi() {
    let core = core(
        "module higher_order_public.\n\n\
         pub apply(value: Int, callback: (Int) -> Int): Int -> callback(value).\n",
    );
    let modules = NativeModule::lower_application(&[&core]).expect("public closure ABI");
    let apply = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "apply")
        .expect("public apply entry");
    assert!(matches!(
        apply.body,
        super::NativeExpr::InvokeClosure { .. }
    ));
}

/// Exercise both passes together with a captured value and a real base case.
#[test]
fn recursive_helper_preserves_the_captured_callback() {
    let core = core(
        r#"module higher_order_forwarding.

walk(left: Int, total: Int, callback: (Int) -> Int): Int ->
    if {
        left == 0 -> total;
        _ -> walk(left - 1, total + callback(left), callback)
    }.

pub sum(offset: Int): Int ->
    walk(3, 0, ((n: Int) -> n + offset)).
"#,
    );
    NativeModule::lower_application(&[&core]).expect("finite recursive callback context");
}

/// Verifies recursive template expansion is rejected instead of exhausting
/// compiler stack or code size.
#[test]
fn recursive_callback_replacement_cannot_expand_without_bound() {
    let mut core = core(
        "module higher_order_recursive.\n\n\
         apply(value: Int, callback: (Int) -> Int): Int -> apply(value, ((next: Int) -> callback(next))).\n\n\
         pub answer(): Int -> apply(1, ((value: Int) -> value)).\n",
    );

    assert_eq!(
        specialize_higher_order_helpers(&mut core).unwrap_err(),
        "error[native_ir.higher_order_recursion]: `apply/2` recursively requires higher-order specialization"
    );
}

#[test]
fn higher_order_specialization_budget_fails_before_native_linking() {
    let mut source = String::from(
        "module higher_order_budget.\n\n\
         apply(value: Int, callback: (Int) -> Int): Int -> callback(value).\n\n",
    );
    for index in 0..=128 {
        source.push_str(&format!(
            "pub run_{index}(value: Int): Int ->\n\
                 apply(value, ((item: Int) -> item + {index})).\n\n"
        ));
    }
    let mut core = core(&source);
    let error =
        specialize_higher_order_helpers(&mut core).expect_err("reject specialization explosion");

    assert_eq!(
        error,
        "error[native_ir.specialization_limit]: higher-order specialization exceeds 128 calls"
    );
}

#[test]
fn nested_recursive_helpers_reuse_each_forwarded_callback_context() {
    let mut core = core(
        r#"
module forwarded_context.
deliver(left: Int, visit: (Int) -> Bool, seen: Int): Int ->
    if {
        left == 0 -> seen;
        visit(seen) -> deliver(left - 1, visit, seen + 1);
        _ -> seen
    }.
fetch(start: Int, end: Int, size: Int, visit: (Int) -> Bool, seen: Int, step: Int): Int ->
    if {
        start == end -> seen;
        _ -> fetch(start + step, end, size, visit, deliver(size, visit, seen), step)
    }.
pub count(limit: Int): Int -> fetch(0, 3, 4, ((n: Int) -> n < limit), 0, 1).
"#,
    );
    let mut budget = super::specialization_budget::SpecializationBudget::default();
    super::higher_order_specialization::specialize_higher_order_helpers_with_budget(
        &mut core,
        &mut budget,
        &Default::default(),
    )
    .expect("preserve recursion for context specialization");
    super::higher_order_context::specialize_higher_order_contexts(
        &mut core,
        &mut budget,
        Some(&Default::default()),
    )
    .expect("specialize the forwarded closure");
    for prefix in ["$aot_hof_context_fetch_6_", "$aot_hof_context_deliver_3_"] {
        let count = core
            .functions
            .iter()
            .filter(|function| function.name.starts_with(prefix))
            .count();
        assert_eq!(count, 1, "expected one context for {prefix}");
    }
}

#[test]
fn recursive_higher_order_helpers_receive_distinct_finite_callsite_contexts() {
    let mut core = core(
        "module higher_order_context.\n\n\
         apply(value: Int, callback: (Int) -> Int): Int -> apply(value, callback).\n\n\
         pub first(): Int -> apply(1, ((value: Int) -> value + 1)).\n\n\
         pub second(): Int -> apply(2, ((value: Int) -> value + 2)).\n",
    );
    let helper = core
        .functions
        .iter_mut()
        .find(|function| function.name == "apply")
        .expect("higher-order helper");
    helper.receiver_method = true;
    helper.receiver_mutable = true;
    helper.receiver_command = true;
    helper.trait_method = Some(CoreTraitMethodIdentity {
        receiver_domain: None,
        has_receiver: false,
        trait_name: "app.Apply".into(),
        type_args: vec![CoreType::Int],
        method: "apply".into(),
    });
    let mut budget = super::specialization_budget::SpecializationBudget::default();

    super::higher_order_specialization::specialize_higher_order_helpers_with_budget(
        &mut core,
        &mut budget,
        &Default::default(),
    )
    .expect("leave forwarding recursion for context specialization");
    super::higher_order_context::specialize_higher_order_contexts(
        &mut core,
        &mut budget,
        Some(&Default::default()),
    )
    .expect("specialize recursive callsite contexts");

    let entry_target = |name: &str| {
        let function = core
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect("entry function");
        let crate::terlan_typeck::CoreExpr::Call { function, .. } = function.clauses[0]
            .body
            .core_expr
            .as_ref()
            .expect("entry body")
        else {
            panic!("entry must remain a direct call");
        };
        function.clone()
    };
    let first = entry_target("first");
    let second = entry_target("second");
    assert_ne!(first, second);
    assert!(first.starts_with("$aot_hof_context_apply_2_"));
    assert!(second.starts_with("$aot_hof_context_apply_2_"));

    for clone_name in [first, second] {
        let clone = core
            .functions
            .iter()
            .find(|function| function.name == clone_name)
            .expect("context clone");
        assert!(!clone.receiver_method);
        assert!(!clone.receiver_mutable);
        assert!(!clone.receiver_command);
        assert!(clone.trait_method.is_none());
        let crate::terlan_typeck::CoreExpr::Call { function, .. } = clone.clauses[0]
            .body
            .core_expr
            .as_ref()
            .expect("clone body")
        else {
            panic!("recursive clone body must remain a direct call");
        };
        assert_eq!(function, &clone_name);
    }
}

#[test]
fn private_helpers_accept_computed_callback_values() {
    super::source_constructor_test::check_sources(&[r#"
module private_factory_callbacks.
import std.core.Option.{None, Some}.
import std.core.Option.
at_least(minimum: Int): (Int) -> Bool -> (value: Int) -> value >= minimum.
apply(value: Int, predicate: (Int) -> Bool): Bool -> predicate(value).
select(minimum: Option[Int]): (Int) -> Bool ->
    case minimum { Some(value) -> at_least(value); None -> at_least(0) }.
pub check(): Bool ->
    apply(7, at_least(5)) and not apply(3, at_least(5))
        and apply(7, if { true -> at_least(5); _ -> at_least(8) })
        and apply(7, select(Some(5))) and not apply(-1, select(None)).
"#]);
}

#[test]
fn private_helper_binds_a_factory_once_before_repeated_invocation() {
    let mut core = core(
        r#"
module factory_evaluation.
factory(offset: Int): (Int) -> Int -> (value: Int) -> value + offset.
twice(callback: (Int) -> Int): Int -> callback(1) + callback(2).
pub answer(): Int -> twice(factory(10)).
"#,
    );
    specialize_higher_order_helpers(&mut core).expect("computed callback argument");
    let answer = core
        .functions
        .iter()
        .find(|function| function.name == "answer")
        .unwrap();
    let body = answer.clauses[0].body.core_expr.as_ref().unwrap();
    let mut factory_calls = 0;
    super::application::dynamic_targets::walk_expressions(body, &mut |expression| {
        if matches!(expression, crate::terlan_typeck::CoreExpr::Call { function, .. } if function == "factory")
        {
            factory_calls += 1;
        }
    });
    assert_eq!(
        factory_calls, 1,
        "factory evaluation must not be copied into callback invocations"
    );
}

#[test]
fn returned_handlers_own_zero_argument_callback_parameters() {
    for construction in [
        "Endpoint {handle: (() -> access())}",
        "Endpoint(handle = () -> access())",
    ] {
        let source = r#"
module captured_provider.
pub struct Endpoint { handle: () -> String }.
provider(): String -> "first".
endpoint(access: () -> String): Endpoint -> CONSTRUCTION.
pub check(): Bool ->
    let first = endpoint(provider);
    let second = endpoint(() -> "second");
    let first_handler = first.handle;
    let second_handler = second.handle;
    first_handler() == "first" and second_handler() == "second" and first_handler() == "first".
"#
        .replace("CONSTRUCTION", construction);
        super::source_constructor_test::check_sources(&[&source]);
    }
}

#[test]
fn callback_capture_analysis_respects_lambda_shadowing_and_direct_calls() {
    use crate::terlan_typeck::{CoreExpr, CorePattern};
    let invocation = || CoreExpr::Call {
        type_args: Vec::new(),
        function: "access".into(),
        args: Vec::new(),
    };
    for (params, captured) in [
        (Vec::new(), true),
        (vec![CorePattern::Var("access".into())], false),
    ] {
        let mut expression = CoreExpr::Lam {
            parameter_types: Vec::new(),
            params,
            body: Box::new(invocation()),
        };
        super::higher_order_specialization::preserve_captured_callable_uses(&mut expression, false);
        assert_eq!(
            super::free_variables(&expression).contains("access"),
            captured
        );
    }
    let mut immediate = CoreExpr::FunctionCall {
        callee: Box::new(CoreExpr::Var("access".into())),
        args: Vec::new(),
    };
    super::higher_order_specialization::preserve_captured_callable_uses(&mut immediate, false);
    assert!(!super::free_variables(&immediate).contains("access"));
}

#[test]
fn qualified_callback_helper_retains_its_owned_closure_signature() {
    super::source_constructor_test::check_source_roots(
        &[
            r#"
module callback_owner.
pub struct Wrapper[Item] { item: Item }.
apply(callback: (Int) -> Int): Int -> callback(3).
pub (box: Wrapper[Item]) adjust(amount: Int): Int ->
    apply((value: Int) -> value + amount).
"#,
            r#"
module callback_client.
import callback_owner.Wrapper.
pub check(): Bool -> Wrapper(item = 1).adjust(2) == 5.
"#,
        ],
        &[1],
    );
}

#[test]
fn monomorphized_callback_chain_reuses_only_an_isolated_context() {
    let source = r#"
module isolated_callbacks.
apply[T](value: T, callback: (T) -> T): T -> callback(value).
relay[T](value: T, callback: (T) -> T): T -> apply(value, callback).
pub first(): Int -> relay(1, ((n: Int) -> n + 1)).
"#;
    let second = "pub second(): Int -> relay(2, ((n: Int) -> n + 2)).";
    for (extra, coverage, clones) in [("", false, 0), ("", true, 2), (second, false, 4)] {
        let mut core = core(&format!("{source}{extra}"));
        let mut budget = super::specialization_budget::SpecializationBudget::default();
        super::generic_specialization::specialize_application_generics_with_budget(
            std::slice::from_mut(&mut core),
            &mut budget,
        )
        .expect("specialize callback chain");
        let before = budget.consumed();
        assert_eq!(before, 2);
        let qualified = Default::default();
        super::higher_order_context::specialize_higher_order_contexts(
            &mut core,
            &mut budget,
            (!coverage).then_some(&qualified),
        )
        .expect("specialize call sites");
        assert_eq!(
            budget.consumed() - before,
            clones,
            "{extra} coverage={coverage}"
        );
    }
}
