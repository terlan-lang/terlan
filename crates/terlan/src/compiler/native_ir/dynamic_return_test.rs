//! Tests for fail-closed concrete type recovery at dynamic compiler boundaries.

use std::collections::HashMap;

use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern, CoreTupleTypeElem, CoreType};

use super::dynamic_return::infer_expression_type;

/// Structural recovery admits homogeneous managed lists and nested tuples.
#[test]
fn dynamic_return_recovers_concrete_managed_shapes() {
    let expression = CoreExpr::Tuple(vec![
        CoreExpr::List(vec![CoreExpr::Int(1), CoreExpr::Int(2)]),
        CoreExpr::Binary("native".to_string()),
    ]);

    assert_eq!(
        infer_expression_type(&expression, &HashMap::new()),
        Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::List(Box::new(CoreType::Int))),
            CoreTupleTypeElem::Type(CoreType::String),
        ]))
    );
}

/// Ambiguous and heterogeneous collection boundaries remain unsupported.
#[test]
fn dynamic_return_rejects_ambiguous_managed_shapes() {
    assert_eq!(
        infer_expression_type(&CoreExpr::List(Vec::new()), &HashMap::new()),
        None
    );
    assert_eq!(
        infer_expression_type(
            &CoreExpr::List(vec![CoreExpr::Int(1), CoreExpr::Binary("two".to_string())]),
            &HashMap::new(),
        ),
        None
    );
}

/// Effectful sequence temporaries do not obscure an independent final value.
#[test]
fn dynamic_return_ignores_unreferenced_unknown_sequence_results() {
    let expression = CoreExpr::Let {
        bindings: vec![
            CoreLetBinding {
                pattern: CorePattern::Var("answer".to_string()),
                value: CoreExpr::Int(42),
            },
            CoreLetBinding {
                pattern: CorePattern::Var("_script_effect".to_string()),
                value: CoreExpr::RemoteCall {
                    type_args: Vec::new(),
                    module: "std.vm.Process".to_string(),
                    function: "fail".to_string(),
                    args: vec![CoreExpr::Int(1)],
                },
            },
        ],
        body: Box::new(CoreExpr::Var("answer".to_string())),
    };

    assert_eq!(
        infer_expression_type(&expression, &HashMap::new()),
        Some(CoreType::Int)
    );
}

/// Unknown shadowing remains unknown instead of leaking the outer type.
#[test]
fn dynamic_return_rejects_unknown_shadowed_result() {
    let variables = HashMap::from([("answer".to_string(), CoreType::Int)]);
    let expression = CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Var("answer".to_string()),
            value: CoreExpr::RemoteCall {
                type_args: Vec::new(),
                module: "unknown.Module".to_string(),
                function: "value".to_string(),
                args: Vec::new(),
            },
        }],
        body: Box::new(CoreExpr::Var("answer".to_string())),
    };

    assert_eq!(infer_expression_type(&expression, &variables), None);
    assert_eq!(
        super::structured_case::core_expr_type(&expression, &variables, &HashMap::new()),
        None,
        "call-aware recovery must not retain a shadowed outer type"
    );
}

fn checked_core(source: &str) -> crate::terlan_typeck::CoreModule {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved)
}

fn dynamic_main(core: &mut crate::terlan_typeck::CoreModule) {
    let function = core
        .functions
        .iter_mut()
        .find(|f| f.name == "main")
        .unwrap();
    function.return_type = "Dynamic".into();
    function.core_return_type = Some(CoreType::Dynamic);
}

/// An actual script's final call must use its checked helper's Boolean ABI.
#[test]
fn dynamic_return_script_direct_call_reaches_native_object() {
    let syntax = crate::terlan_syntax::parse_script_as_syntax_output(
        "answer(): Bool -> true.\nanswer().\n",
        "script.DirectCall",
    )
    .unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = super::NativeModule::lower_application(&[&core]).unwrap();
    let main = modules[0]
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert_eq!(main.return_type, super::NativeType::Bool);
    assert_eq!(
        core.functions.last().unwrap().core_return_type,
        Some(CoreType::Dynamic)
    );
    super::emit_native_application_object("script_direct_call", &modules).unwrap();
}

/// A script sequence must contextualize its final scalar with the recovered type.
#[test]
fn dynamic_return_script_sequence_uses_recovered_scalar_context() {
    let syntax = crate::terlan_syntax::parse_script_as_syntax_output(
        "effect(value: Int): Unit -> Unit.\nanswer = 40 + 2;\neffect(answer);\nanswer.\n",
        "script.ScalarSequence",
    )
    .unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = super::NativeModule::lower_application(&[&core]).unwrap();
    let main = modules[0]
        .functions
        .iter()
        .find(|function| function.name == "main")
        .unwrap();
    assert_eq!(main.return_type, super::NativeType::Int);
    super::emit_native_application_object("script_scalar_sequence", &modules).unwrap();
}

/// Qualified identity and arity select the callee, not another module's short name.
#[test]
fn dynamic_return_resolves_qualified_managed_calls_without_rewriting_body() {
    let mut caller = checked_core("module app.Entry. pub main(): String -> \"placeholder\".");
    dynamic_main(&mut caller);
    caller.imports.push(crate::terlan_typeck::CoreImport {
        module: "app.Library".into(),
        kind: crate::terlan_typeck::CoreImportKind::Module,
    });
    let body = caller.functions[0].clauses[0]
        .body
        .core_expr
        .as_mut()
        .unwrap();
    *body = CoreExpr::Call {
        type_args: Vec::new(),
        function: "app.Library.answer".into(),
        args: vec![],
    };
    let library = checked_core("module app.Library. pub answer(): String -> \"native\".");
    let unrelated = checked_core("module app.Other. pub answer(): Int -> 7.");
    let mut cores = vec![caller, library, unrelated];
    let original_body = cores[0].functions[0].clauses[0].body.clone();
    super::dynamic_return::close_application_returns(&mut cores);
    assert_eq!(
        cores[0].functions[0].core_return_type,
        Some(CoreType::String)
    );
    assert_eq!(cores[0].functions[0].return_type, "String");
    assert_eq!(cores[0].functions[0].clauses[0].body, original_body);
    let once = cores[0].functions[0].clauses[0].body.clone();
    super::dynamic_return::close_application_returns(&mut cores);
    assert_eq!(
        cores[0].functions[0].clauses[0].body, once,
        "boundary annotation must be idempotent"
    );
    // Also exercise the source-IR entry, including its explicit import policy.
    dynamic_main(&mut cores[0]);
    cores[0].functions[0].clauses[0].body.core_expr = Some(CoreExpr::RemoteCall {
        type_args: Vec::new(),
        module: "app.Library".into(),
        function: "answer".into(),
        args: vec![],
    });
    let modules =
        super::NativeModule::lower_application(&cores.iter().collect::<Vec<_>>()).unwrap();
    super::emit_native_application_object("script_managed_call", &modules).unwrap();
}

/// Incorrect arity, unknown calls, and ungrounded cycles remain unresolved.
#[test]
fn dynamic_return_does_not_guess_unknown_or_cyclic_call_results() {
    for (name, args) in [
        ("answer", vec![CoreExpr::Int(1)]),
        ("missing", vec![]),
        ("main", vec![]),
    ] {
        let mut core = checked_core(
            "module app.Unknown. pub answer(): Bool -> true. pub main(): Bool -> answer().",
        );
        dynamic_main(&mut core);
        let main = core
            .functions
            .iter_mut()
            .find(|f| f.name == "main")
            .unwrap();
        main.clauses[0].body.core_expr = Some(CoreExpr::Call {
            type_args: Vec::new(),
            function: name.into(),
            args,
        });
        let mut cores = vec![core];
        super::dynamic_return::close_application_returns(&mut cores);
        let main = cores[0]
            .functions
            .iter()
            .find(|f| f.name == "main")
            .unwrap();
        assert_eq!(main.core_return_type, Some(CoreType::Dynamic));
        assert!(super::NativeModule::lower_application(&[&cores[0]]).is_err());
    }
}

/// A finite chain of internal boundaries can close only from a known typed leaf.
#[test]
fn dynamic_return_closes_forward_chains_from_declared_leaf_results() {
    let mut core = checked_core("module app.Chain. pub leaf(): Bool -> true. pub middle(): Bool -> leaf(). pub main(): Bool -> middle().");
    for function in &mut core.functions {
        if function.name != "leaf" {
            function.core_return_type = Some(CoreType::Dynamic);
            function.return_type = "Dynamic".into();
        }
    }
    let mut cores = vec![core];
    super::dynamic_return::close_application_returns(&mut cores);
    for function in &cores[0].functions {
        if function.name != "leaf" {
            assert_eq!(function.core_return_type, Some(CoreType::Bool));
        }
    }
}

/// A branch join cannot turn incompatible scalar results into a guessed ABI.
#[test]
fn dynamic_return_rejects_incompatible_call_branches() {
    let mut core = checked_core(
        "module app.Branches. pub answer(): Bool -> true. pub main(): Bool -> answer().",
    );
    dynamic_main(&mut core);
    let main = core
        .functions
        .iter_mut()
        .find(|f| f.name == "main")
        .unwrap();
    main.clauses[0].body.core_expr = Some(CoreExpr::If {
        clauses: vec![
            crate::terlan_typeck::CoreIfClause {
                condition: CoreExpr::Var("true".into()),
                body: CoreExpr::Call {
                    type_args: Vec::new(),
                    function: "answer".into(),
                    args: vec![],
                },
            },
            crate::terlan_typeck::CoreIfClause {
                condition: CoreExpr::Var("true".into()),
                body: CoreExpr::Int(9),
            },
        ],
    });
    let mut cores = vec![core];
    super::dynamic_return::close_application_returns(&mut cores);
    let main = cores[0]
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert_eq!(main.core_return_type, Some(CoreType::Dynamic));
}

/// Duplicate identity with conflicting results must not select the last entry.
#[test]
fn dynamic_return_rejects_conflicting_callee_declarations() {
    let mut core = checked_core(
        "module app.Ambiguous. pub answer(): Bool -> true. pub main(): Bool -> answer().",
    );
    dynamic_main(&mut core);
    let mut conflicting = core
        .functions
        .iter()
        .find(|f| f.name == "answer")
        .unwrap()
        .clone();
    conflicting.core_return_type = Some(CoreType::Int);
    conflicting.return_type = "Int".into();
    core.functions.push(conflicting);
    let mut cores = vec![core];
    super::dynamic_return::close_application_returns(&mut cores);
    let main = cores[0]
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert_eq!(main.core_return_type, Some(CoreType::Dynamic));
}

/// Result recovery must leave a suspending grouped guard visible to case lowering.
#[test]
fn dynamic_return_script_grouped_guard_and_final_call_keep_native_control() {
    let syntax = crate::terlan_syntax::parse_script_as_syntax_output(
        r#"
pub type None = Atom["none"].
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
@compiler.native {probe.read}
read(): Option[String].
accepted(value: String): Bool -> value == "ok".
when { Some(value) <- read() } else { _ -> false };
accepted(value).
"#,
        "script.GroupedCall",
    )
    .unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = super::NativeModule::lower_application(&[&core]).unwrap();
    let main = modules[0]
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    assert_eq!(main.return_type, super::NativeType::Bool);
    assert!(
        !modules[0].continuations.is_empty(),
        "native read must suspend"
    );
    assert_eq!(
        core.functions
            .iter()
            .find(|f| f.name == "main")
            .unwrap()
            .core_return_type,
        Some(CoreType::Dynamic)
    );
    super::emit_native_application_object("script_grouped_call", &modules).unwrap();
}

/// Erasure gives both inputs the same declared type, but callers can
/// supply different layouts. Neither branch may dictate the other's ABI.
#[test]
fn dynamic_return_requires_one_storage_origin_across_arms() {
    let mut cores = [checked_core(
        "module app.Selection.
         choose(flag: Bool, left: List[Term], right: List[Term]): List[Term] ->
             case flag {true -> left; false -> right}.
         pub main(): List[Term] -> choose(true, [1], [2]).",
    )];
    let templates = super::generic_specialization::CallableTemplates::declarations(&cores);
    super::dynamic_return::specialize_open_inputs(&mut cores, &templates);
    let choose = cores[0]
        .functions
        .iter()
        .find(|f| f.name == "choose")
        .unwrap();
    assert_ne!(choose.params[1].core_ty, choose.params[2].core_ty);
    assert_eq!(
        choose.core_return_type,
        Some(CoreType::List(Box::new(CoreType::Term)))
    );
}

/// An ordinary wrapper cannot assume its argument is empty merely because a
/// generic identity function returns its own input unchanged.
#[test]
fn forwarded_empty_lists_require_evidence_for_each_argument() {
    let mut core = checked_core(
        "module app.Forward. pub keep(xs: List[Int]): List[Int] -> xs. pub wrapper(xs: List[Int]): List[Int] -> keep(xs). pub full(): List[Int] -> keep([1]).",
    );
    let open = CoreType::List(Box::new(CoreType::Dynamic));
    for function in &mut core.functions {
        function.core_return_type = Some(open.clone());
        function.return_type = open.contract_text();
    }
    let templates =
        super::generic_specialization::application_callable_templates(std::slice::from_ref(&core));
    super::dynamic_return::propagate_scalar_returns(std::slice::from_mut(&mut core), &templates);
    assert!(core
        .functions
        .iter()
        .all(|function| function.core_return_type.as_ref() == Some(&open)));
}

/// Qualified declarations must survive short-name collisions, generated
/// helpers and multiple shadowings without copying other modules' entries.
#[test]
fn visible_return_bindings_restore_shadowed_names_and_share_other_modules() {
    use super::dynamic_return::VisibleResults;
    use std::sync::Arc;
    let mut core = checked_core("module app.Scope. pub answer(): Bool -> true.");
    let mut dotted = core.functions[0].clone();
    dotted.name = "app.Scope.answer".into();
    core.functions.insert(0, dotted);
    let local = ("answer".to_owned(), 0);
    let qualified = ("app.Scope.answer".to_owned(), 0);
    let other = Arc::new(CoreType::Float);
    let mut results = HashMap::from([
        (qualified.clone(), Arc::new(CoreType::Bool)),
        (
            ("app.Scope.app.Scope.answer".to_owned(), 0),
            Arc::new(CoreType::Int),
        ),
        (("other.answer".to_owned(), 0), other.clone()),
    ]);
    let before = results.clone();
    let count = Arc::strong_count(&other);
    {
        let mut visible = VisibleResults::new(&core, &mut results);
        assert_eq!(*visible[&local], CoreType::Bool);
        assert_eq!(*visible[&qualified], CoreType::Int);
        assert_eq!(Arc::strong_count(&other), count);
        visible.insert(qualified.clone(), other.clone());
        visible.insert(qualified, Arc::new(CoreType::Dynamic));
        visible.insert(("temporary".into(), 0), other.clone());
    }
    assert_eq!(results, before);
}

/// An unresolved overload blocks publication until the full group agrees,
/// including when the last witness arrives several passes later.
#[test]
fn return_propagation_waits_for_unanimous_late_declarations() {
    for (second, expected) in [
        (CoreType::Bool, CoreType::Bool),
        (CoreType::Int, CoreType::Dynamic),
    ] {
        let mut core = checked_core("module app.Late. pub leaf(): Bool -> true. pub step(): Bool -> leaf(). pub relay(): Bool -> step(). pub main(): Bool -> relay().");
        for function in &mut core.functions {
            if function.name != "leaf" {
                function.core_return_type = Some(CoreType::Dynamic);
                function.return_type = "Dynamic".into();
            }
        }
        let mut duplicate = core
            .functions
            .iter()
            .find(|f| f.name == "relay")
            .unwrap()
            .clone();
        duplicate.return_type = second.contract_text();
        duplicate.core_return_type = Some(second);
        core.functions.push(duplicate);
        core.functions.reverse();
        super::dynamic_return::close_application_returns(std::slice::from_mut(&mut core));
        let main = core.functions.iter().find(|f| f.name == "main").unwrap();
        assert_eq!(main.core_return_type, Some(expected));
    }
}

/// A leaf result must wake only its dependents. The unrelated cycle has
/// no new evidence, so neither of its bodies should run a second time.
#[test]
fn return_resolution_revisits_only_pending_callees_dependents() {
    let mut source = String::from("module app.Forwarding. pub leaf(): Bool -> true. ");
    let mut previous = String::from("leaf");
    let depth = 64;
    for i in 0..depth {
        source.push_str(&format!("pub pass{i}(): Bool -> {previous}(). "));
        previous = format!("pass{i}");
    }
    source.push_str("pub left(): Bool -> leaf(). pub right(): Bool -> leaf().");
    let mut core = checked_core(&source);
    for function in &mut core.functions {
        if function.name == "leaf" {
            continue;
        }
        function.core_return_type = Some(CoreType::Dynamic);
        function.return_type = "Dynamic".into();
        if matches!(function.name.as_str(), "left" | "right") {
            function.clauses[0].body.core_expr = Some(CoreExpr::Call {
                function: if function.name == "left" {
                    "right"
                } else {
                    "left"
                }
                .into(),
                args: Vec::new(),
                type_args: Vec::new(),
            });
        }
    }
    core.functions.reverse();
    let visits = super::dynamic_return::close_application_returns(std::slice::from_mut(&mut core));
    assert_eq!(visits, 2 * depth - 1 + 2);
    for function in &core.functions {
        let expected = match function.name.as_str() {
            "left" | "right" => CoreType::Dynamic,
            _ => CoreType::Bool,
        };
        assert_eq!(
            function.core_return_type.as_ref(),
            Some(&expected),
            "{}",
            function.name
        );
    }
}
