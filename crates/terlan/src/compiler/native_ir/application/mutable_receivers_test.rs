use std::collections::HashMap;

use super::{receiver_types_match, resolve_expr, ReceiverTarget};
use crate::terlan_typeck::{CoreExpr, CoreType};

#[test]
fn receiver_scan_keeps_commands_and_nested_unresolved_calls() {
    let mut index = super::ResultIndex::default();
    index.declarations.push(super::Signature {
        module: "app.Local",
        name: "local",
        arity: 1,
        checked: Some(&CoreType::Int),
        spelling: "",
        parameters: &[],
        concrete: Default::default(),
        parsed: Default::default(),
    });
    let results = super::FunctionResults {
        index: &index,
        local: HashMap::from([(("local", 1), 0)]),
    };
    let mutable = HashMap::from([("change".to_owned(), vec![1])]);
    let call = |name: &str| CoreExpr::Call {
        function: name.into(),
        args: vec![CoreExpr::Var("data".into())],
        type_args: vec![],
    };
    let scan = |expr| {
        super::resolution::needs_resolution(
            &expr,
            &|name, arity| results.contains(name, arity),
            &mutable,
        )
    };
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
#[path = "receiver_dispatch_test.rs"]
mod receiver_dispatch_test;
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

fn checked_module(source: &str) -> crate::terlan_typeck::CoreModule {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved)
}

#[test]
fn receiver_plan_tracks_guard_body_and_new_local_declarations() {
    let idle = checked_module("module app.Idle. pub ping(value: Bool): Bool -> value.");
    let mut app = checked_module(
        "module app.Client. pub identity(value: Bool): Bool -> value.
         pub check(value: Bool): Bool -> identity(value).",
    );
    let mut cores = vec![idle.clone(), app.clone(), idle];
    let initial = super::resolution::scan(&cores);
    assert!(initial.selected.is_empty());
    assert_eq!(initial.visited, 4);
    let call = |name: &str| CoreExpr::Call {
        function: name.to_owned(),
        args: vec![CoreExpr::Var("value".to_owned())],
        type_args: vec![],
    };
    let clause = &mut cores[1].functions[1].clauses[0];
    clause.guard = Some(clause.body.clone());
    clause.guard.as_mut().unwrap().core_expr = Some(call("pending"));
    clause.body.core_expr = Some(call("__receiver__.pending"));
    let plan = super::resolution::scan(&cores);
    assert_eq!(plan.visited, 5);
    let [guard, body] = plan.selected.as_slice() else {
        panic!("expected guard and body");
    };
    assert_eq!((guard.function, body.function), (2, 2));
    let clauses = &mut cores[1].functions[1].clauses;
    let (expr, usage) = guard.expression(clauses, true);
    assert_eq!(*expr, call("pending"));
    assert!(matches!(usage, super::ResultUse::Value));
    let (expr, usage) = body.expression(clauses, true);
    assert_eq!(*expr, call("__receiver__.pending"));
    assert!(matches!(usage, super::ResultUse::WriteBack));
    let mut added = app.functions.remove(0);
    added.name = "pending".to_owned();
    cores[1].functions.push(added);
    assert_eq!(super::resolution::scan(&cores).selected.len(), 1);
}

#[test]
fn receiver_plan_matches_mutable_target_names_after_overload_renaming() {
    let mut owner = checked_module(
        "module app.Owner. pub struct Counter { count: Int }.
         pub (mut counter: Counter) add(value: Int): Unit -> Counter { count: counter.count + value }.",
    );
    let method = owner
        .functions
        .iter_mut()
        .find(|f| f.receiver_mutable)
        .unwrap();
    method.name = "add__terlan_overload_0".into();
    let cores = [owner];
    let names = super::catalog::mutable_names(&cores);
    assert_eq!(names.get("add"), Some(&vec![2]));
    let expected = super::receiver_targets(&cores)
        .into_iter()
        .filter(|(_, targets)| targets.iter().any(|target| target.mutable))
        .map(|(key, _)| key)
        .collect::<std::collections::HashSet<_>>();
    let actual = names
        .into_iter()
        .flat_map(|(name, arities)| arities.into_iter().map(move |arity| (name.clone(), arity)))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(actual, expected);
}
