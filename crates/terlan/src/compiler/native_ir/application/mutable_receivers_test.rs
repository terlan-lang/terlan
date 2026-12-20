use std::collections::HashMap;

use super::{receiver_types_match, resolve_expr, ReceiverTarget};
use crate::terlan_typeck::{CoreExpr, CoreType};

#[test]
fn receiver_scan_keeps_commands_and_nested_unresolved_calls() {
    let results = super::FunctionResults {
        qualified: &HashMap::new(),
        local: HashMap::from([(("local".into(), 1), Some(CoreType::Int))]),
    };
    let mutable = std::collections::HashSet::from([("change", 1)]);
    let call = |name: &str| CoreExpr::Call {
        function: name.into(),
        args: vec![CoreExpr::Var("data".into())],
        type_args: vec![],
    };
    let scan = |expr| super::needs_resolution(&expr, &results, &mutable);
    assert!(!scan(call("local")));
    assert!(!scan(call("app.Provider.read")));
    assert!(scan(call("app.Provider.change")));
    assert!(scan(CoreExpr::Tuple(vec![call("local"), call("pending")])));
    assert!(scan(CoreExpr::RemoteCall {
        module: "__receiver__".into(),
        function: "read".into(),
        type_args: vec![],
        args: vec![CoreExpr::Var("data".into())],
    }));
}

#[path = "receiver_defaults_test.rs"]
mod receiver_defaults_test;
#[path = "receiver_identity_regression_test.rs"]
mod receiver_identity_regression_test;

#[test]
fn local_record_command_results_are_unit_and_preserve_snapshots() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[r#"
module local_record_command.
import std.core.Unit.
pub struct Counter { count: Int }.
pub (mut counter: Counter) add(value: Int): Unit -> Counter { count: counter.count + value }.
pub check(): Bool ->
    let counter = Counter { count: 3 };
    let snapshot = counter;
    let done = counter.add(4);
    done == Unit and counter.count == 7 and snapshot.count == 3.
"#]);
}

#[test]
fn imported_record_field_receiver_keeps_its_checked_scalar_type() {
    crate::compiler::native_ir::source_constructor_test::check_sources(&[
        r#"
module imported_record_field_receiver.
import imported_record_field_receiver.Fault.{Fault}.
import std.core.Atom.
import imported_record_field_receiver.Fault.Fault.
pub check(): Bool ->
    let fault = Fault(Atom["native_failure"]);
    fault.code.to_string() == "native_failure".
"#,
        r#"
module imported_record_field_receiver.Fault.
pub struct Fault { code: Atom }.
pub constructor Fault {
    (code: Atom): Fault -> Fault {code: code}
}.
"#,
    ]);
}

#[test]
fn trait_receivers_survive_pruning_and_execute_the_typed_implementation() {
    use crate::compiler::native_ir::{self, native_object_test_support::*};
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::{
        lower_syntax_module_output_to_core, type_check_syntax_module_output,
    };

    let syntax = parse_module_as_syntax_output(
        r#"
module app.TraitReceivers.
import std.core.String.
import std.core.String.{length as count}.
pub trait Score[T] { (value: T) score(): Int. }.
pub impl Score for Int { (value: Int) score(): Int -> value + String.length("abc") + count("four"). }.
pub impl Score for Bool { (_value: Bool) score(): Int -> 11. }.
pub integer(value: Int): Int -> value.score().
pub boolean(value: Bool): Int -> value.score().
pub boolean_literal(): Int -> let value = true; value.score().
"#,
    )
    .expect("parse trait receiver program");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
            .module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let serialized = serde_json::to_string(&core).expect("serialize trait receiver identities");
    let mut cores = vec![serde_json::from_str(&serialized).expect("restore trait receivers")];
    let roots = [("integer", 1), ("boolean", 1), ("boolean_literal", 0)]
        .map(|(name, arity)| ("app.TraitReceivers".into(), name.into(), arity));
    native_ir::prune_application_to_function_roots(&mut cores, &roots)
        .expect("retain receiver-only trait implementations");
    assert_eq!(
        cores[0]
            .functions
            .iter()
            .filter(|f| f.trait_method.is_some())
            .count(),
        2
    );
    let modules = native_ir::NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .unwrap_or_else(|error| panic!("{error}\n{}", cores[0].contract_text()));
    let object = native_ir::emit_native_application_object("trait-receivers", &modules)
        .expect("emit receiver-only trait program");
    let calls = [
        ("integer", vec![35], 42),
        ("boolean", vec![1], 11),
        ("boolean_literal", vec![], 11),
    ]
    .map(|(name, arguments, expected)| {
        let function = modules
            .iter()
            .flat_map(|module| &module.functions)
            .find(|function| function.name == name)
            .expect("receiver export");
        NativeObjectInvocation {
            export_id: function.export_id,
            arguments,
            expected_status: native_ir::status::OK,
            expected_result: Some(expected),
        }
    });
    assert_managed_native_object_invocations("trait-receivers", &modules, &object, &calls);
}

#[test]
fn declared_receiver_precedes_trait_fallback_without_ignoring_ambiguity() {
    let declared = ReceiverTarget {
        module: "app.Methods".into(),
        function: "score".into(),
        receiver: CoreType::Int,
        receiver_storage: None,
        result: None,
        public: true,
        generic_params: vec![],
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
    };
    let mut fallback = declared.clone();
    fallback.function = "trait_score".into();
    fallback.trait_fallback = true;
    let key = ("score".into(), 1);
    let mut targets = HashMap::from([(key.clone(), vec![fallback.clone(), declared.clone()])]);
    assert_eq!(
        super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets)
            .unwrap()
            .function,
        "score"
    );
    targets.get_mut(&key).unwrap().push(declared);
    assert!(super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets).is_none());
    targets.insert(key.clone(), vec![fallback.clone(), fallback.clone()]);
    assert!(super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets).is_none());
    let mut preferred = fallback.clone();
    preferred.function = "preferred_score".into();
    std::sync::Arc::make_mut(&mut preferred.scope_preferred_by).insert("app.Caller".into());
    targets.insert(key.clone(), vec![fallback.clone(), preferred.clone()]);
    assert_eq!(
        super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets)
            .unwrap()
            .function,
        "preferred_score",
    );
    preferred.receiver = CoreType::String;
    targets.insert(key.clone(), vec![fallback.clone(), preferred]);
    assert_eq!(
        super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets)
            .unwrap()
            .function,
        "trait_score",
    );
    fallback.public = false;
    targets.insert(key, vec![fallback]);
    assert!(super::receiver_target("score", 1, &CoreType::Int, "app.Caller", &targets).is_none());
    assert!(super::receiver_target("score", 1, &CoreType::Int, "app.Methods", &targets).is_some());
}

#[test]
fn only_declared_receivers_survive_serialized_dispatch() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::{lower_syntax_module_output_to_core, CoreModule};

    let source = "module app.Methods. pub (values: List[T]) each(cb: (T) -> Unit): Unit -> Unit. \
                  pub ordinary(values: List[T], cb: (T) -> Unit): Unit -> Unit.";
    let syntax = parse_module_as_syntax_output(source).expect("parse receiver declarations");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let serialized = serde_json::to_string(&core).expect("serialize receiver declarations");
    let restored: CoreModule = serde_json::from_str(&serialized).expect("restore receivers");
    let targets = super::receiver_targets(&[restored]);
    assert!(targets.contains_key(&("each".into(), 2)));
    assert!(!targets.contains_key(&("ordinary".into(), 2)));
    let mut missing = serde_json::to_value(&core).expect("receiver JSON");
    missing["functions"][0]
        .as_object_mut()
        .unwrap()
        .remove("receiver_method");
    assert!(serde_json::from_value::<CoreModule>(missing).is_err());
}

#[test]
fn duplicate_core_modules_do_not_create_receiver_ambiguity() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::lower_syntax_module_output_to_core;

    let syntax = parse_module_as_syntax_output(
        "module app.Methods. pub (values: List[T]) map(cb: (T) -> T): List[T] -> values.",
    )
    .expect("parse duplicate receiver fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let targets = super::receiver_targets(&[core.clone(), core]);
    let candidates = targets.get(&("map".into(), 2)).expect("receiver target");

    assert_eq!(candidates.len(), 1);
    assert_eq!(
        super::receiver_callable(
            &targets,
            "map",
            2,
            &CoreType::List(Box::new(CoreType::Int)),
            "app.Caller",
        ),
        Some("app.Methods.map".into()),
    );
}

#[test]
fn receiver_targets_share_precomputed_import_preferences() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::lower_syntax_module_output_to_core;

    let cores = [
        "module app.Provider. pub struct Value { count: Int }. \
         pub (value: Value) score(): Int -> value.count. \
         pub (value: Value) size(): Int -> value.count.",
        "module app.Consumer. import app.Provider.Value. \
         pub read(value: Value): Int -> value.count.",
    ]
    .map(|source| {
        let syntax = parse_module_as_syntax_output(source).expect("parse receiver scope fixture");
        let resolved = resolve_syntax_module_output(&syntax).module;
        lower_syntax_module_output_to_core(&syntax, &resolved)
    });
    let targets = super::receiver_targets(&cores);
    let score = &targets[&("score".into(), 1)][0];
    let size = &targets[&("size".into(), 1)][0];

    assert!(std::sync::Arc::ptr_eq(
        &score.scope_preferred_by,
        &size.scope_preferred_by
    ));
    assert_eq!(
        score.scope_preferred_by.as_ref(),
        &std::collections::HashSet::from(["app.Provider".into(), "app.Consumer".into()])
    );
}

#[test]
fn receiver_arguments_inherit_callback_parameter_types_before_dispatch() {
    use crate::terlan_hir::resolve_syntax_module_output;
    use crate::terlan_syntax::parse_module_as_syntax_output;
    use crate::terlan_typeck::{lower_syntax_module_output_to_core, CorePattern};

    let cores = [
        "module app.Methods. pub (values: List[T]) map(cb: (T) -> T): List[T] -> values.",
        "module app.Integers. pub (value: Int) convert(): Int -> value.",
        "module app.Booleans. pub (value: Bool) convert(): Bool -> value.",
    ]
    .map(|source| {
        let syntax = parse_module_as_syntax_output(source).expect("parse receiver declarations");
        let resolved = resolve_syntax_module_output(&syntax).module;
        lower_syntax_module_output_to_core(&syntax, &resolved)
    });
    let receiver_call = |function: &str, args| CoreExpr::RemoteCall {
        module: "__receiver__".into(),
        function: function.into(),
        args,
        type_args: Vec::new(),
    };
    let mut expression = receiver_call(
        "map",
        vec![
            CoreExpr::Var("values".into()),
            CoreExpr::Lam {
                params: vec![CorePattern::Var("value".into())],
                parameter_types: Vec::new(),
                body: Box::new(receiver_call(
                    "convert",
                    vec![CoreExpr::Var("value".into())],
                )),
            },
        ],
    );
    let variables = HashMap::from([("values".into(), CoreType::List(Box::new(CoreType::Int)))]);
    resolve_expr(
        &mut expression,
        "app.Caller",
        &variables,
        &super::FunctionResults::empty(),
        &super::receiver_targets(&cores),
        &HashMap::new(),
    )
    .expect("resolve callback receiver");
    let CoreExpr::Call { args, .. } = expression else {
        panic!("expected the map receiver call to be resolved");
    };
    let CoreExpr::Lam {
        body,
        parameter_types,
        ..
    } = &args[1]
    else {
        panic!("expected the callback argument");
    };
    assert_eq!(parameter_types, &[Some(CoreType::Int)]);
    assert!(
        matches!(body.as_ref(), CoreExpr::Call { function, .. } if function == "app.Integers.convert")
    );
}

#[test]
fn generic_receiver_dispatch_preserves_types_visibility_and_ambiguity() {
    let target = ReceiverTarget {
        module: "app.ListMethods".into(),
        function: "each".into(),
        receiver: CoreType::List(Box::new(CoreType::Named("T".into()))),
        receiver_storage: None,
        result: None,
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: vec!["T".into()],
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let actual = CoreType::List(Box::new(CoreType::Int));
    assert!(super::receiver_matches(&target, &actual));
    assert!(!super::receiver_matches(&target, &CoreType::Int));
    let mut concrete = target.clone();
    concrete.receiver = CoreType::List(Box::new(CoreType::String));
    assert!(!super::receiver_matches(&concrete, &actual));
    let identity = ("each".into(), 2);
    let mut targets = HashMap::from([(identity.clone(), vec![target.clone()])]);
    assert!(super::receiver_target("each", 2, &actual, "app.Caller", &targets).is_some());
    assert_eq!(
        super::receiver_callable(&targets, "each", 2, &actual, "app.Caller"),
        Some("app.ListMethods.each".into()),
    );
    targets.get_mut(&identity).unwrap()[0].public = false;
    assert!(super::receiver_target("each", 2, &actual, "app.Caller", &targets).is_none());
    assert!(super::receiver_callable(&targets, "each", 2, &actual, "app.Caller").is_none());
    assert!(super::receiver_target("each", 2, &actual, "app.ListMethods", &targets).is_some());
    targets.insert(identity, vec![target.clone(), target]);
    assert!(super::receiver_target("each", 2, &actual, "app.Caller", &targets).is_none());
    assert!(super::receiver_callable(&targets, "each", 2, &actual, "app.Caller").is_none());
}

#[test]
fn generic_receivers_do_not_merge_distinct_qualified_constructors() {
    let target = ReceiverTarget {
        module: "app.Methods".into(),
        function: "each".into(),
        receiver: CoreType::Apply {
            constructor: "alpha.Box".into(),
            args: vec![CoreType::Named("T".into())],
        },
        receiver_storage: None,
        result: None,
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: vec!["T".into()],
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    assert!(!super::receiver_matches(
        &target,
        &CoreType::Apply {
            constructor: "beta.Box".into(),
            args: vec![CoreType::Int],
        }
    ));
}

#[test]
fn generic_receiver_matches_preserved_struct_storage() {
    use crate::terlan_typeck::CoreStructTypeField;

    let storage = CoreType::Struct {
        name: "pkg.Transition.Transition".into(),
        fields: std::sync::Arc::from([
            CoreStructTypeField {
                name: "current".into(),
                ty: CoreType::Named("HandlerState".into()),
                is_private: false,
            },
            CoreStructTypeField {
                name: "output".into(),
                ty: CoreType::Named("Emitted".into()),
                is_private: false,
            },
        ]),
    };
    let target = ReceiverTarget {
        module: "pkg.Transition".into(),
        function: "current_handler".into(),
        receiver: CoreType::Apply {
            constructor: "pkg.Transition.Transition".into(),
            args: vec![
                CoreType::Named("HandlerState".into()),
                CoreType::Named("Emitted".into()),
            ],
        },
        receiver_storage: Some(storage.clone()),
        result: Some(CoreType::Named("HandlerState".into())),
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: vec!["HandlerState".into(), "Emitted".into()],
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let actual = CoreType::Struct {
        name: "pkg.Transition.Transition".into(),
        fields: std::sync::Arc::from([
            CoreStructTypeField {
                name: "current".into(),
                ty: CoreType::Named("pkg.Handlers.First".into()),
                is_private: false,
            },
            CoreStructTypeField {
                name: "output".into(),
                ty: CoreType::Int,
                is_private: false,
            },
        ]),
    };

    assert!(!super::receiver_signature_matches(
        &target.receiver,
        &actual,
        &target.generic_params,
    ));
    assert!(super::receiver_signature_matches(
        &storage,
        &actual,
        &target.generic_params,
    ));
    assert!(super::receiver_matches(&target, &actual));
}

#[test]
fn builtin_map_receiver_does_not_merge_with_js_map() {
    let target = ReceiverTarget {
        module: "std.collections.Map".into(),
        function: "get".into(),
        receiver: CoreType::Apply {
            constructor: "Map".into(),
            args: vec![CoreType::Named("K".into()), CoreType::Named("V".into())],
        },
        receiver_storage: None,
        result: None,
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: vec!["K".into(), "V".into()],
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let js_map = CoreType::Apply {
        constructor: "std.js.Map.Map".into(),
        args: vec![CoreType::Named("K".into()), CoreType::Named("V".into())],
    };

    assert!(!super::receiver_matches(&target, &js_map));
}

#[test]
fn applied_receiver_matches_public_and_internal_nominal_paths() {
    let expected = CoreType::Apply {
        constructor: "pkg.Transition.Transition".into(),
        args: vec![CoreType::Named("pkg.Handler".into()), CoreType::Int],
    };
    let actual = CoreType::Apply {
        constructor: "pkg.Transition".into(),
        args: vec![CoreType::Named("pkg.Handler".into()), CoreType::Int],
    };

    assert!(receiver_types_match(&expected, &actual));
}

#[test]
fn opaque_receiver_matches_its_expanded_struct_name() {
    let expected = CoreType::Named("Json".to_string());
    let actual = CoreType::Struct {
        name: "std.data.Json.Json".to_string(),
        fields: Default::default(),
    };

    assert!(receiver_types_match(&expected, &actual));
}

#[test]
fn distinct_qualified_receiver_names_do_not_match_by_leaf() {
    let expected = CoreType::Named("std.alpha.Value".to_string());
    let actual = CoreType::Struct {
        name: "std.beta.Value".to_string(),
        fields: Default::default(),
    };

    assert!(!receiver_types_match(&expected, &actual));
}

#[test]
fn unresolved_receiver_call_uses_checked_receiver_type() {
    let mut expression = CoreExpr::RemoteCall {
        type_args: Vec::new(),
        module: "__receiver__".to_string(),
        function: "join".to_string(),
        args: vec![
            CoreExpr::Var("parent".to_string()),
            CoreExpr::Var("target".to_string()),
        ],
    };
    let variables = HashMap::from([
        (
            "parent".to_string(),
            CoreType::Named("std.io.Path.Path".to_string()),
        ),
        ("target".to_string(), CoreType::String),
    ]);
    let targets = HashMap::from([(
        ("join".to_string(), 2),
        vec![
            ReceiverTarget {
                module: "std.core.String".to_string(),
                function: "join".to_string(),
                receiver: CoreType::List(Box::new(CoreType::String)),
                receiver_storage: None,
                result: None,
                public: true,
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
            },
            ReceiverTarget {
                module: "std.io.Path".to_string(),
                function: "join".to_string(),
                receiver: CoreType::Named("std.io.Path.Path".to_string()),
                receiver_storage: None,
                result: None,
                public: true,
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
            },
        ],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve typed receiver call");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "std.io.Path.join"
    ));
}

#[test]
fn constructor_let_binding_retains_its_receiver_type() {
    let optional_int = CoreType::Apply {
        constructor: "std.core.Option.Option".to_string(),
        args: vec![CoreType::Int],
    };
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Constructor {
                name: "Some".to_string(),
                constructor_identity: Some("std.core.Option.Some".to_string()),
                args: vec![crate::terlan_typeck::CorePattern::Var(
                    "projected".to_string(),
                )],
            },
            value: CoreExpr::Var("optional_projected".to_string()),
        }],
        body: Box::new(CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "checked_sub".to_string(),
            args: vec![
                CoreExpr::Var("projected".to_string()),
                CoreExpr::Var("current".to_string()),
            ],
        }),
    };
    let variables = HashMap::from([
        ("optional_projected".to_string(), optional_int.clone()),
        ("current".to_string(), CoreType::Int),
    ]);
    let targets = HashMap::from([(
        ("checked_sub".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.core.Int".to_string(),
            function: "checked_sub".to_string(),
            receiver: CoreType::Int,
            receiver_storage: None,
            result: Some(optional_int),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve receiver from constructor let binding");

    assert!(matches!(
        expression,
        CoreExpr::Let { body, .. }
            if matches!(body.as_ref(), CoreExpr::Call { function, .. }
                if function == "std.core.Int.checked_sub")
    ));
}

#[test]
fn option_variant_branch_retains_constructor_binding_receiver_type() {
    use crate::terlan_typeck::{CoreIfClause, CoreLetBinding, CorePattern, CoreTupleTypeElem};

    let optional_int = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
            CoreTupleTypeElem::Field {
                name: "value".to_string(),
                ty: CoreType::Int,
            },
        ]),
    ]);
    let mut expression = CoreExpr::Let {
        bindings: vec![CoreLetBinding {
            pattern: CorePattern::Constructor {
                name: "Some".to_string(),
                constructor_identity: Some("std.core.Option.Some".to_string()),
                args: vec![CorePattern::Var("projected".to_string())],
            },
            value: CoreExpr::If {
                clauses: vec![
                    CoreIfClause {
                        condition: CoreExpr::Var("needs_abs".to_string()),
                        body: CoreExpr::Call {
                            function: "std.core.Int.checked_abs".to_string(),
                            type_args: Vec::new(),
                            args: vec![CoreExpr::Var("units".to_string())],
                        },
                    },
                    CoreIfClause {
                        condition: CoreExpr::Var("true".to_string()),
                        body: CoreExpr::Tuple(vec![
                            CoreExpr::Atom("some".to_string()),
                            CoreExpr::Int(0),
                        ]),
                    },
                ],
            },
        }],
        body: Box::new(CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "checked_sub".to_string(),
            args: vec![
                CoreExpr::Var("projected".to_string()),
                CoreExpr::Var("current".to_string()),
            ],
        }),
    };
    let variables = HashMap::from([
        ("needs_abs".to_string(), CoreType::Bool),
        ("units".to_string(), CoreType::Int),
        ("current".to_string(), CoreType::Int),
    ]);
    let targets = HashMap::from([(
        ("checked_sub".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.core.Int".to_string(),
            function: "checked_sub".to_string(),
            receiver: CoreType::Int,
            receiver_storage: None,
            result: Some(optional_int.clone()),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);
    let function_results = HashMap::from([(
        ("std.core.Int.checked_abs".to_string(), 1),
        Some(optional_int),
    )]);

    let function_results = super::FunctionResults {
        qualified: &function_results,
        local: HashMap::new(),
    };
    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &function_results,
        &targets,
        &HashMap::new(),
    )
    .expect("resolve receiver through option variant branch");

    assert!(matches!(
        expression,
        CoreExpr::Let { body, .. }
            if matches!(body.as_ref(), CoreExpr::Call { function, .. }
                if function == "std.core.Int.checked_sub")
    ));
}

#[test]
fn qualified_receiver_provider_is_not_reconstructed() {
    let mut expression = CoreExpr::Call {
        function: "app.Price.validate".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("portfolio".to_string())],
    };
    let variables = HashMap::from([(
        "portfolio".to_string(),
        CoreType::Named("app.Portfolio.Portfolio".to_string()),
    )]);
    let target = |module: &str, receiver: &str| ReceiverTarget {
        module: module.to_string(),
        function: "validate".to_string(),
        receiver: CoreType::Named(receiver.to_string()),
        receiver_storage: None,
        result: Some(CoreType::Bool),
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let targets = HashMap::from([(
        ("validate".to_string(), 1),
        vec![
            target("app.Price", "app.Price.Price"),
            target("app.Portfolio", "app.Portfolio.Portfolio"),
        ],
    )]);

    resolve_expr(
        &mut expression,
        "app.Portfolio",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("preserve checked receiver provider");

    assert!(matches!(expression, CoreExpr::Call { function, .. }
        if function == "app.Price.validate"));
}

#[test]
fn qualified_receiver_family_accepts_matching_specialization() {
    let mut expression = CoreExpr::Call {
        function: "app.Values.display".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("second".to_string())],
    };
    let variables = HashMap::from([(
        "second".to_string(),
        CoreType::Named("app.Values.Second".to_string()),
    )]);
    let target = |receiver: &str| ReceiverTarget {
        module: "app.Values".to_string(),
        function: "display".to_string(),
        receiver: CoreType::Named(receiver.to_string()),
        receiver_storage: None,
        result: Some(CoreType::String),
        public: true,
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: false,
        command: false,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
    };
    let targets = HashMap::from([(
        ("display".to_string(), 1),
        vec![target("app.Values.First"), target("app.Values.Second")],
    )]);

    resolve_expr(
        &mut expression,
        "app.Caller",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("retain checked receiver overload family");

    assert!(matches!(expression, CoreExpr::Call { function, .. }
        if function == "app.Values.display"));
}

#[test]
fn generic_union_receiver_accepts_its_concrete_tuple_variant() {
    let some = |value| {
        CoreExpr::Tuple(vec![
            CoreExpr::Atom("some".to_string()),
            CoreExpr::Int(value),
        ])
    };
    let mut expression = CoreExpr::RemoteCall {
        type_args: Vec::new(),
        module: "__receiver__".to_string(),
        function: "compare".to_string(),
        args: vec![some(1), some(2), CoreExpr::Var("compare_int".to_string())],
    };
    let targets = HashMap::from([(
        ("compare".to_string(), 3),
        vec![ReceiverTarget {
            module: "std.core.Option".to_string(),
            function: "compare".to_string(),
            receiver: CoreType::Union(vec![
                CoreType::AtomLiteral("none".to_string()),
                CoreType::Tuple(vec![
                    crate::terlan_typeck::CoreTupleTypeElem::Type(CoreType::AtomLiteral(
                        "some".to_string(),
                    )),
                    crate::terlan_typeck::CoreTupleTypeElem::Field {
                        name: "value".to_string(),
                        ty: CoreType::Named("A".to_string()),
                    },
                ]),
            ]),
            receiver_storage: None,
            result: Some(CoreType::Int),
            public: true,
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
            generic_params: vec!["A".to_string()],
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
        }],
    )]);

    resolve_expr(
        &mut expression,
        "app.Support",
        &HashMap::new(),
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve structural union receiver call");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "std.core.Option.compare"
    ));
}

#[test]
fn intrinsic_receiver_does_not_require_provider_in_application_closure() {
    let iterator = CoreType::Apply {
        constructor: "Iterator".to_string(),
        args: vec![CoreType::Int],
    };
    let variables = HashMap::from([("iterator".to_string(), iterator)]);
    for mut expression in [
        CoreExpr::MutableReceiverCall {
            receiver: Box::new(CoreExpr::Var("iterator".to_string())),
            method: "next".to_string(),
            target: None,
            type_args: Vec::new(),
            args: Vec::new(),
            effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
        },
        CoreExpr::RemoteCall {
            type_args: Vec::new(),
            module: "__receiver__".to_string(),
            function: "next".to_string(),
            args: vec![CoreExpr::Var("iterator".to_string())],
        },
    ] {
        resolve_expr(
            &mut expression,
            "app.Support",
            &variables,
            &super::FunctionResults::empty(),
            &HashMap::new(),
            &HashMap::new(),
        )
        .expect("resolve intrinsic receiver without provider module");

        assert!(matches!(
            expression,
            CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                id: crate::terlan_typeck::CoreIntrinsicId::Primitive(
                    crate::terlan_typeck::CorePrimitiveIntrinsic::IteratorNext
                ),
                ..
            })
        ));
    }
}

#[test]
fn declared_mutable_receiver_precedes_intrinsic_fallback() {
    let receiver = CoreType::Apply {
        constructor: "Set".to_string(),
        args: vec![CoreType::String],
    };
    let variables = HashMap::from([
        ("values".to_string(), receiver.clone()),
        ("value".to_string(), CoreType::String),
    ]);
    let targets = HashMap::from([(
        ("add".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.collections.Set".to_string(),
            function: "add".to_string(),
            receiver,
            receiver_storage: None,
            result: None,
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: true,
            command: true,
        }],
    )]);
    let mut expression = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("values".to_string())),
        method: "add".to_string(),
        target: None,
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("value".to_string())],
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("prefer declared mutable receiver");

    let CoreExpr::Let { bindings, body } = expression else {
        panic!("a command in value position must return Unit");
    };
    assert_eq!(bindings.len(), 1);
    assert!(matches!(
        &bindings[0].value,
        CoreExpr::Call { function, .. } if function == "std.collections.Set.add"
    ));
    assert!(matches!(body.as_ref(), CoreExpr::Atom(name) if name == "Unit"));
}

#[test]
fn checked_mutable_receiver_target_bypasses_provider_ambiguity() {
    let receiver = CoreType::Named("app.Container".to_string());
    let variables = HashMap::from([("value".to_string(), receiver.clone())]);
    let candidate = |module: &str| ReceiverTarget {
        module: module.to_string(),
        function: "update".to_string(),
        receiver: receiver.clone(),
        receiver_storage: None,
        result: Some(receiver.clone()),
        public: true,
        generic_params: Vec::new(),
        callback_parameters: Vec::new(),
        field_type_bounds: Vec::new(),
        field_key_parameters: Vec::new(),
        trait_fallback: false,
        scope_preferred_by: Default::default(),
        mutable: true,
        command: false,
    };
    let targets = HashMap::from([(
        ("update".to_string(), 1),
        vec![candidate("provider.First"), candidate("provider.Second")],
    )]);
    let mut expression = CoreExpr::MutableReceiverCall {
        receiver: Box::new(CoreExpr::Var("value".to_string())),
        method: "update".to_string(),
        target: Some(crate::terlan_typeck::CoreCallableIdentity {
            module: "provider.Second".to_string(),
            function: "update".to_string(),
        }),
        type_args: Vec::new(),
        args: Vec::new(),
        effects: crate::terlan_typeck::core_intrinsic_lowering::core_receiver_mutation_effect_set(),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("checked provider resolves without application-wide ambiguity");

    assert!(matches!(
        expression,
        CoreExpr::Call { function, .. } if function == "provider.Second.update"
    ));
}

#[test]
fn resolved_receiver_call_retains_checked_receiver_type() {
    let receiver = CoreType::Named("app.Container".to_string());
    let variables = HashMap::from([("container".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("validate".to_string(), 1),
        vec![
            ReceiverTarget {
                module: "app.Container".to_string(),
                function: "validate".to_string(),
                receiver: receiver.clone(),
                receiver_storage: None,
                result: Some(CoreType::Bool),
                public: true,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
            },
            ReceiverTarget {
                module: "app.Container".to_string(),
                function: "validate".to_string(),
                receiver: CoreType::Named("app.Other".to_string()),
                receiver_storage: None,
                result: Some(CoreType::Bool),
                public: true,
                generic_params: Vec::new(),
                callback_parameters: Vec::new(),
                field_type_bounds: Vec::new(),
                field_key_parameters: Vec::new(),
                trait_fallback: false,
                scope_preferred_by: Default::default(),
                mutable: false,
                command: false,
            },
        ],
    )]);
    let mut expression = CoreExpr::RemoteCall {
        module: "__receiver__".to_string(),
        function: "validate".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("container".to_string())],
    };

    resolve_expr(
        &mut expression,
        "app.Consumer",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve typed receiver");

    assert!(matches!(
        expression,
        CoreExpr::Call {
            function,
            type_args,
            ..
        }
            if function == "app.Container.validate"
                && matches!(
                    type_args.first(),
                    Some(CoreType::Apply { constructor, args })
                        if constructor == super::super::overloads::RECEIVER_TYPE_EVIDENCE
                            && args == &[receiver]
                )
    ));
}

#[test]
fn singleton_trait_receiver_retains_checked_receiver_type() {
    let receiver = CoreType::List(Box::new(CoreType::Named("app.Html".to_string())));
    let variables = HashMap::from([("fragments".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("join".to_string(), 1),
        vec![ReceiverTarget {
            module: "app.Template".to_string(),
            function: "join".to_string(),
            receiver: receiver.clone(),
            receiver_storage: None,
            result: Some(CoreType::Named("app.Html".to_string())),
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: true,
            scope_preferred_by: Default::default(),
            mutable: false,
            command: false,
        }],
    )]);
    let mut expression = CoreExpr::RemoteCall {
        module: "__receiver__".to_string(),
        function: "join".to_string(),
        type_args: Vec::new(),
        args: vec![CoreExpr::Var("fragments".to_string())],
    };

    resolve_expr(
        &mut expression,
        "app.Consumer",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("resolve singleton trait receiver");

    assert!(matches!(
        expression,
        CoreExpr::Call { type_args, .. }
            if matches!(
                type_args.first(),
                Some(CoreType::Apply { constructor, args })
                    if constructor == super::super::overloads::RECEIVER_TYPE_EVIDENCE
                        && args == &[receiver]
            )
    ));
}

#[test]
fn intrinsic_mutable_receiver_writes_back_without_provider_module() {
    let receiver = CoreType::Apply {
        constructor: "Set".to_string(),
        args: vec![CoreType::String],
    };
    let variables = HashMap::from([
        ("values".to_string(), receiver.clone()),
        ("value".to_string(), CoreType::String),
    ]);
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var("_added".to_string()),
            value: CoreExpr::MutableReceiverCall {
                receiver: Box::new(CoreExpr::Var("values".to_string())),
                method: "add".to_string(),
                target: None,
                type_args: Vec::new(),
                args: vec![CoreExpr::Var("value".to_string())],
                effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
            },
        }],
        body: Box::new(CoreExpr::Var("values".to_string())),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &HashMap::new(),
        &HashMap::new(),
    )
    .expect("write back intrinsic mutable receiver");

    let CoreExpr::Let { bindings, .. } = expression else {
        panic!("expected rewritten receiver binding");
    };
    assert_eq!(bindings.len(), 2);
    assert!(matches!(
        &bindings[0],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Cast { expr, target_type },
        } if name == "values"
            && target_type == &receiver
            && matches!(
                expr.as_ref(),
                CoreExpr::Intrinsic(crate::terlan_typeck::CoreIntrinsicCall {
                    id: crate::terlan_typeck::CoreIntrinsicId::Primitive(
                        crate::terlan_typeck::CorePrimitiveIntrinsic::SetAdd
                    ),
                    ..
                })
            )
    ));
    assert!(matches!(
        &bindings[1],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Atom(value),
        } if name == "_added" && value == "Unit"
    ));
}

#[test]
fn command_receiver_continuation_keeps_its_nominal_type() {
    let receiver = CoreType::Apply {
        constructor: "std.native.collections.Vector.Vector".to_string(),
        args: vec![CoreType::Int],
    };
    let variables = HashMap::from([("values".to_string(), receiver.clone())]);
    let targets = HashMap::from([(
        ("push".to_string(), 2),
        vec![ReceiverTarget {
            module: "std.native.collections.Vector".to_string(),
            function: "push".to_string(),
            receiver: receiver.clone(),
            receiver_storage: None,
            result: Some(CoreType::Named("Unit".to_string())),
            public: true,
            generic_params: Vec::new(),
            callback_parameters: Vec::new(),
            field_type_bounds: Vec::new(),
            field_key_parameters: Vec::new(),
            trait_fallback: false,
            scope_preferred_by: Default::default(),
            mutable: true,
            command: true,
        }],
    )]);
    let mut expression = CoreExpr::Let {
        bindings: vec![crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var("values".to_string()),
            value: CoreExpr::MutableReceiverCall {
                receiver: Box::new(CoreExpr::Var("values".to_string())),
                method: "push".to_string(),
                target: None,
                type_args: Vec::new(),
                args: vec![CoreExpr::Int(7)],
                effects: crate::terlan_typeck::core_intrinsic_lowering::core_pure_effect_set(),
            },
        }],
        body: Box::new(CoreExpr::Var("values".to_string())),
    };

    resolve_expr(
        &mut expression,
        "app.Support",
        &variables,
        &super::FunctionResults::empty(),
        &targets,
        &HashMap::new(),
    )
    .expect("preserve command receiver continuation");

    let CoreExpr::Let { bindings, body } = expression else {
        panic!("expected rewritten receiver binding");
    };
    assert_eq!(bindings.len(), 1);
    assert!(matches!(
        &bindings[0],
        crate::terlan_typeck::CoreLetBinding {
            pattern: crate::terlan_typeck::CorePattern::Var(name),
            value: CoreExpr::Cast { target_type, .. },
        } if name == "values" && target_type == &receiver
    ));
    assert!(matches!(body.as_ref(), CoreExpr::Var(name) if name == "values"));
}
