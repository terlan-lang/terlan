use std::collections::HashMap;
use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::runtime::native_image::managed::SemanticTypeId;
use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{
    lower_syntax_module_output_to_core, CoreExpr, CoreTupleTypeElem, CoreType,
};

use super::super::expression::lower_expr_with_constructors;
use super::super::native_object_test_support::with_dispatch_lookup_harness;
use super::super::{
    NativeExpr, NativeFunction, NativeModule, NativeTransitionOperation, NativeType,
};
use super::emit_native_application_object;

#[test]
fn managed_core_types_map_to_closed_pointer_width_native_kinds() {
    let cases = [
        (CoreType::String, "String", NativeType::StringRef),
        (CoreType::Binary, "Binary", NativeType::BinaryRef),
        (CoreType::Atom, "Atom", NativeType::Atom),
        (
            CoreType::AtomLiteral("Unit".to_owned()),
            "Atom[Unit]",
            NativeType::Unit,
        ),
        (
            CoreType::AtomLiteral("unit".to_owned()),
            "Atom[unit]",
            NativeType::Unit,
        ),
        (
            CoreType::AtomLiteral("ready".to_owned()),
            "Atom[ready]",
            NativeType::Atom,
        ),
        (
            CoreType::Named("Bytes".to_owned()),
            "Bytes",
            NativeType::BytesRef,
        ),
        (
            CoreType::Named("BitString".to_owned()),
            "BitString",
            NativeType::BinaryRef,
        ),
        (
            CoreType::Apply {
                constructor: "Process".to_owned(),
                args: vec![CoreType::Int],
            },
            "Process[Int]",
            NativeType::Int,
        ),
        (
            CoreType::Apply {
                constructor: "Entry".to_owned(),
                args: vec![CoreType::Int],
            },
            "Entry[Int]",
            NativeType::Int,
        ),
        (
            CoreType::Apply {
                constructor: "Monitor".to_owned(),
                args: vec![CoreType::Int],
            },
            "Monitor[Int]",
            NativeType::Int,
        ),
        (
            CoreType::Apply {
                constructor: "ResourceKind".to_owned(),
                args: vec![CoreType::Int],
            },
            "ResourceKind[Int]",
            NativeType::Int,
        ),
        (
            CoreType::Apply {
                constructor: "Resource".to_owned(),
                args: vec![CoreType::Int],
            },
            "Resource[Int]",
            NativeType::Int,
        ),
        (
            CoreType::Named("Timer".to_owned()),
            "Timer",
            NativeType::Int,
        ),
        (
            CoreType::Named("ExitReason".to_owned()),
            "ExitReason",
            NativeType::Int,
        ),
        (
            CoreType::Named("SchedulingClass".to_owned()),
            "SchedulingClass",
            NativeType::Int,
        ),
        (
            CoreType::Apply {
                constructor: "Message".to_owned(),
                args: vec![CoreType::String],
            },
            "Message[String]",
            NativeType::StringRef,
        ),
    ];

    for (core, text, expected) in cases {
        assert_eq!(super::super::native_type(Some(&core), text), Some(expected));
    }
    assert!(NativeType::StringRef.is_managed_reference());
    assert!(NativeType::BytesRef.is_managed_reference());
    assert!(NativeType::BinaryRef.is_managed_reference());
    assert!(!NativeType::Atom.is_managed_reference());

    let tuple = CoreType::Tuple(vec![
        CoreTupleTypeElem::Type(CoreType::Int),
        CoreTupleTypeElem::Type(CoreType::String),
    ]);
    let expected = SemanticTypeId::from_canonical(&tuple.contract_text()).expect("semantic type");
    assert_eq!(
        super::super::native_type(Some(&tuple), "{Int, String}"),
        Some(NativeType::ManagedRef(expected))
    );
    assert!(NativeType::ManagedRef(expected).is_managed_reference());

    let list = CoreType::List(Box::new(CoreType::Int));
    let expected = SemanticTypeId::from_canonical(&list.contract_text()).expect("list semantic");
    assert_eq!(
        super::super::native_type(Some(&list), "List[Int]"),
        Some(NativeType::ManagedRef(expected))
    );

    let named = CoreType::Named("projection.Pair".to_owned());
    let named_expected =
        SemanticTypeId::from_canonical(&named.contract_text()).expect("named semantic");
    assert_eq!(
        super::super::native_type(Some(&named), "projection.Pair"),
        Some(NativeType::ManagedRef(named_expected))
    );

    let structure = CoreType::Struct {
        name: "projection.Pair".to_owned(),
        fields: Default::default(),
    };
    let struct_expected =
        SemanticTypeId::from_canonical("Named(projection.Pair)").expect("struct semantic");
    assert_eq!(
        super::super::native_type(Some(&structure), "projection.Pair"),
        Some(NativeType::ManagedRef(struct_expected))
    );

    let response = CoreType::Named("std.http.Response.Response".to_string());
    let response_expected = SemanticTypeId::from_canonical("Named(std.http.Response.Response)")
        .expect("HTTP response semantic type");
    assert_eq!(
        super::super::native_type(Some(&response), "std.http.Response.Response"),
        Some(NativeType::ManagedRef(response_expected))
    );

    let request = CoreType::Named("std.http.Request.Request".to_string());
    let request_expected = SemanticTypeId::from_canonical("Named(std.http.Request.Request)")
        .expect("request semantic type");
    assert_eq!(
        super::super::native_type(Some(&request), "std.http.Request.Request"),
        Some(NativeType::ManagedRef(request_expected))
    );

    let concrete_application = CoreType::Apply {
        constructor: "sample.Transition".to_string(),
        args: vec![
            CoreType::Struct {
                name: "sample.State".to_string(),
                fields: std::sync::Arc::from([]),
            },
            CoreType::Struct {
                name: "sample.Observation".to_string(),
                fields: std::sync::Arc::from([]),
            },
        ],
    };
    let application_expected = SemanticTypeId::from_canonical(
        &super::super::expression::managed_semantic_contract(&concrete_application),
    )
    .expect("concrete generic nominal semantic type");
    assert_eq!(
        super::super::native_type(
            Some(&concrete_application),
            &concrete_application.contract_text(),
        ),
        Some(NativeType::ManagedRef(application_expected))
    );
    let open_application = CoreType::Apply {
        constructor: "sample.Transition".to_string(),
        args: vec![CoreType::Named("State".to_string())],
    };
    assert_eq!(
        super::super::native_type(Some(&open_application), &open_application.contract_text()),
        None,
        "an unresolved generic argument must not manufacture a managed identity",
    );
    let unqualified_application = CoreType::Apply {
        constructor: "Transition".to_string(),
        args: vec![CoreType::Int],
    };
    assert_eq!(
        super::super::native_type(
            Some(&unqualified_application),
            &unqualified_application.contract_text(),
        ),
        None,
        "an unqualified nominal application has no authoritative layout owner",
    );

    for (name, physical) in [
        ("std.http.Cookies.Jar", "std.http.Cookies.Jar"),
        ("std.http.Session.Session", "std.http.Session.Session"),
        ("app.Cookies.Jar", "app.Cookies.Jar"),
        ("app.Session.Session", "app.Session.Session"),
    ] {
        let expected = SemanticTypeId::from_canonical(&format!("Named({physical})"))
            .expect("HTTP or package semantic type");
        assert_eq!(
            super::super::native_type(Some(&CoreType::Named(name.into())), name),
            Some(NativeType::ManagedRef(expected))
        );
    }

    let structural_option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
            CoreTupleTypeElem::Field {
                name: "value".to_string(),
                ty: CoreType::String,
            },
        ]),
    ]);
    let option_expected = SemanticTypeId::from_canonical("Apply(Option;String)")
        .expect("Option[String] semantic type");
    assert_eq!(
        super::super::native_type(Some(&structural_option), &structural_option.contract_text()),
        Some(NativeType::ManagedRef(option_expected))
    );

    let structural_nominal_option = CoreType::Union(vec![
        CoreType::AtomLiteral("none".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("some".to_string())),
            CoreTupleTypeElem::Field {
                name: "value".to_string(),
                ty: CoreType::Struct {
                    name: "app.Quantity".to_string(),
                    fields: std::sync::Arc::from([crate::terlan_typeck::CoreStructTypeField {
                        name: "units".to_string(),
                        ty: CoreType::Int,
                        is_private: false,
                    }]),
                },
            },
        ]),
    ]);
    let nominal_option_expected = SemanticTypeId::from_canonical(
        &CoreType::Apply {
            constructor: "Option".to_string(),
            args: vec![CoreType::Named("app.Quantity".to_string())],
        }
        .contract_text(),
    )
    .expect("Option[Quantity] semantic type");
    assert_eq!(
        super::super::native_type(
            Some(&structural_nominal_option),
            &structural_nominal_option.contract_text(),
        ),
        Some(NativeType::ManagedRef(nominal_option_expected))
    );

    let structural_middleware_result = CoreType::Union(vec![
        CoreType::AtomLiteral("continue".to_string()),
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("respond".to_string())),
            CoreTupleTypeElem::Field {
                name: "response".to_string(),
                ty: CoreType::Named("std.http.Response.Response".to_string()),
            },
        ]),
    ]);
    let middleware_expected =
        SemanticTypeId::from_canonical(&structural_middleware_result.contract_text())
            .expect("MiddlewareResult semantic type");
    assert_eq!(
        super::super::native_type(
            Some(&structural_middleware_result),
            &structural_middleware_result.contract_text(),
        ),
        Some(NativeType::ManagedRef(middleware_expected))
    );
}

#[test]
fn managed_semantics_collapse_repeated_recursive_union_unrolling() {
    let leaf = CoreType::Struct {
        name: "example.Leaf".to_string(),
        fields: Default::default(),
    };
    let once = CoreType::Union(vec![
        leaf.clone(),
        CoreType::List(Box::new(CoreType::Named("Node".to_string()))),
    ]);
    let twice = CoreType::Union(vec![leaf, CoreType::List(Box::new(once.clone()))]);
    let once_list = CoreType::List(Box::new(once));
    let twice_list = CoreType::List(Box::new(twice));

    assert_eq!(
        super::super::expression::managed_semantic_contract(&once_list),
        super::super::expression::managed_semantic_contract(&twice_list)
    );
    assert_eq!(
        super::super::native_type(Some(&once_list), "List[Node]"),
        super::super::native_type(Some(&twice_list), "List[Node]")
    );
}

#[test]
fn typed_public_lifecycle_operations_lower_to_existing_vm_transitions() {
    let syntax = parse_module_as_syntax_output(concat!(
        "module typed_lifecycle.\n\nimport std.vm.Process.\n",
        "import std.vm.Process.{Entry, ExitReason, Monitor, Process, Resource, ResourceKind, SchedulingClass, Timer}.\n\n",
        "pub spawn(entry: Entry[Int]): Process[Int] -> Process.spawn[Int](entry).\n",
        "pub sleep(timer: Timer): Unit -> Process.sleep(timer).\n",
        "pub link(peer: Process[Int]): Unit -> Process.link[Int](peer).\n",
        "pub unlink(peer: Process[Int]): Bool -> Process.unlink[Int](peer).\n",
        "pub monitor(peer: Process[Int]): Monitor[Int] -> Process.monitor[Int](peer).\n",
        "pub demonitor(monitor: Monitor[Int]): Bool -> Process.demonitor[Int](monitor).\n",
        "pub acquire(kind: ResourceKind[Int]): Resource[Int] -> Process.acquire[Int](kind).\n",
        "pub release(resource: Resource[Int]): Bool -> Process.release[Int](resource).\n",
        "pub cancel(target: Process[Int]): Unit -> Process.cancel[Int](target).\n",
        "pub fail(reason: ExitReason): Unit -> Process.fail(reason).\n",
        "pub schedule(class: SchedulingClass): Unit -> Process.schedule(class).\n",
    ))
    .expect("typed lifecycle source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = NativeModule::lower_application(&[&core]).expect("typed native lifecycle module");
    let functions = &modules[0].functions;
    for (name, operation, result) in [
        ("spawn", NativeTransitionOperation::Spawn, NativeType::Int),
        ("sleep", NativeTransitionOperation::Timer, NativeType::Unit),
        ("link", NativeTransitionOperation::Link, NativeType::Unit),
        (
            "unlink",
            NativeTransitionOperation::Unlink,
            NativeType::Bool,
        ),
        (
            "monitor",
            NativeTransitionOperation::Monitor,
            NativeType::Int,
        ),
        (
            "demonitor",
            NativeTransitionOperation::Demonitor,
            NativeType::Bool,
        ),
        (
            "acquire",
            NativeTransitionOperation::Resource,
            NativeType::Int,
        ),
        (
            "release",
            NativeTransitionOperation::ResourceRelease,
            NativeType::Bool,
        ),
        (
            "cancel",
            NativeTransitionOperation::Cancellation,
            NativeType::Unit,
        ),
        ("fail", NativeTransitionOperation::Failure, NativeType::Unit),
        (
            "schedule",
            NativeTransitionOperation::Scheduling,
            NativeType::Unit,
        ),
    ] {
        let function = functions
            .iter()
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("{name} function"));
        assert_eq!(function.params, [NativeType::Int], "{name}");
        assert_eq!(function.return_type, result, "{name}");
        assert!(
            matches!(
                function.body,
                NativeExpr::Suspend {
                    operation: actual,
                    ref arguments,
                    ..
                } if actual == operation && arguments == &[NativeExpr::Param(0)]
            ),
            "{name}: {:?}",
            function.body
        );
    }
}

#[test]
fn managed_parameters_and_returns_emit_as_native_reference_slots() {
    let module = NativeModule {
        name: "ManagedIdentity".to_owned(),
        functions: vec![NativeFunction {
            export_id: 41,
            name: "identity".to_owned(),
            public: true,
            arity: 1,
            source_module: "ManagedIdentity".to_owned(),
            source_function: "identity".to_owned(),
            source_arity: 1,
            callable_captures: Vec::new(),
            params: vec![NativeType::StringRef],
            return_type: NativeType::StringRef,
            body: NativeExpr::Param(0),
        }],
        continuations: vec![],
        managed_layouts: vec![],
        managed_collections: vec![],
        atoms: vec![],
    };

    let object = emit_native_application_object("managed_identity", &[module])
        .expect("managed-reference native object");
    assert!(!object.is_empty());
}

#[test]
fn empty_string_comparisons_read_the_dynamic_operand_once() {
    use crate::runtime::native_image::managed::encode_string_byte_size_operation;

    let params = HashMap::from([("value".to_string(), 0)]);
    let types = HashMap::from([("value".to_string(), NativeType::StringRef)]);
    let lower = |op: &str, left: CoreExpr, right: CoreExpr| {
        lower_expr_with_constructors(
            &CoreExpr::BinaryOp {
                operator: op.into(),
                left: Box::new(left),
                right: Box::new(right),
            },
            &params,
            &types,
            &HashMap::new(),
            &HashMap::new(),
            &Default::default(),
        )
    };
    let value = || CoreExpr::Var("value".into());
    let typed_empty = || CoreExpr::Cast {
        expr: Box::new(CoreExpr::Binary(String::new())),
        target_type: CoreType::String,
    };
    for (op, left, right) in [
        ("==", value(), CoreExpr::Binary("\"\"".into())),
        ("!=", CoreExpr::Binary(String::new()), value()),
        ("==", typed_empty(), value()),
        ("!=", value(), typed_empty()),
    ] {
        let comparison = match (op, lower(op, left, right).unwrap()) {
            ("!=", NativeExpr::Not(comparison)) => *comparison,
            ("==", comparison) => comparison,
            _ => panic!("expected negated equality"),
        };
        let NativeExpr::Binary {
            operator: super::super::NativeBinaryOperator::Equal,
            operand_type: NativeType::Int,
            left,
            right,
        } = comparison
        else {
            panic!("expected a byte-size comparison");
        };
        assert!(matches!(*right, NativeExpr::Int(0)));
        assert!(
            matches!(*left, NativeExpr::ManagedOperation { encoded, args }
            if encoded.as_ref() == encode_string_byte_size_operation()
                && matches!(args.as_slice(), [NativeExpr::Param(0)]))
        );
    }
    assert!(matches!(
        lower("==", value(), CoreExpr::Binary("\"π\"".into())).unwrap(),
        NativeExpr::ManagedOperation { args, .. } if args.len() == 2
    ));
    assert!(lower("==", value(), CoreExpr::Binary("\"".into())).is_err());
}

#[test]
fn managed_content_equality_is_not_lowered_as_pointer_identity() {
    let variables = HashMap::from([
        ("left".to_owned(), NativeType::StringRef),
        ("right".to_owned(), NativeType::StringRef),
    ]);
    let equality = CoreExpr::BinaryOp {
        operator: "==".to_owned(),
        left: Box::new(CoreExpr::Var("left".to_owned())),
        right: Box::new(CoreExpr::Var("right".to_owned())),
    };

    assert_eq!(
        super::super::infer_native_type(&equality, &variables, &HashMap::new()),
        Some(NativeType::Bool)
    );
    let params = HashMap::from([("left".to_owned(), 0), ("right".to_owned(), 1)]);
    let lowered = lower_expr_with_constructors(
        &equality,
        &params,
        &variables,
        &HashMap::new(),
        &HashMap::new(),
        &Default::default(),
    )
    .expect("managed equality lowering");
    assert!(matches!(lowered, NativeExpr::ManagedOperation { .. }));
}

#[test]
fn polymorphic_with_default_infers_the_checked_default_native_type() {
    let call = CoreExpr::Call {
        type_args: Vec::new(),
        function: "std.core.Option.with_default".to_owned(),
        args: vec![
            CoreExpr::Var("value".to_owned()),
            CoreExpr::Binary("\"missing\"".to_owned()),
        ],
    };

    assert_eq!(
        super::super::infer_native_type(&call, &HashMap::new(), &HashMap::new()),
        Some(NativeType::StringRef)
    );
}

#[test]
fn typed_public_mailbox_operations_lower_to_fixed_native_transition_frames() {
    let syntax = parse_module_as_syntax_output(
        concat!(
            "module typed_mailbox.\n\nimport std.core.String.\nimport std.vm.Process.\nimport std.vm.Message.\nimport std.vm.Process.{Process}.\nimport std.vm.Message.{Message}.\n\n",
            "pub struct Pair {left: Int, right: Int}.\n",
            "pub send_string(recipient: Int, payload: String): Unit -> Process.send_string(recipient, payload).\n",
            "pub receive_string(): String -> Process.receive_string().\n",
            "pub send_bytes(recipient: Int, payload: Bytes): Unit -> Process.send_bytes(recipient, payload).\n",
            "pub receive_bytes(): Bytes -> Process.receive_bytes().\n",
            "pub send_binary(recipient: Int, payload: Binary): Unit -> Process.send_binary(recipient, payload).\n",
            "pub receive_binary(): Binary -> Process.receive_binary().\n",
            "pub send_atom(recipient: Int, payload: Atom): Unit -> Process.send_atom(recipient, payload).\n",
            "pub receive_atom(): Atom -> Process.receive_atom().\n",
            "pub send_pair(recipient: Process[Pair], payload: Message[Pair]): Unit -> Process.send[Pair](recipient, payload).\n",
            "pub receive_pair(): Message[Pair] -> Process.receive[Pair]().\n",
            "pub wrap_pair(payload: Pair): Message[Pair] -> Message.wrap[Pair](payload).\n",
            "pub unwrap_pair(message: Message[Pair]): Pair -> Message.unwrap[Pair](message).\n",
            "pub identity(value: String): String -> value.\n",
            "pub composed_receive(): String -> identity(receive_string()).\n",
            "pub string_size(value: String): Int -> String.length(value).\n",
            "pub composed_receive_size(): Int -> string_size(receive_string()).\n",
        ),
    )
    .expect("typed mailbox source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = NativeModule::lower_application(&[&core]).expect("typed native mailbox module");
    let functions = &modules[0].functions;
    for (suffix, tag) in [("string", 5), ("bytes", 9), ("binary", 4), ("atom", 8)] {
        let send_name = format!("send_{suffix}");
        let send = functions
            .iter()
            .find(|function| function.name == send_name)
            .unwrap_or_else(|| panic!("{send_name} function"));
        assert!(matches!(
            send.body,
            NativeExpr::Suspend {
                operation: NativeTransitionOperation::SendTyped,
                ref arguments,
                ..
            } if arguments.len() == 7
                && arguments[1..6]
                    == [tag, 0, 0, 0, 0].map(NativeExpr::Int)
        ));
        let receive_name = format!("receive_{suffix}");
        let receive = functions
            .iter()
            .find(|function| function.name == receive_name)
            .unwrap_or_else(|| panic!("{receive_name} function"));
        assert!(matches!(
            receive.body,
            NativeExpr::Suspend {
                operation: NativeTransitionOperation::ReceiveTyped,
                ref arguments,
                ..
            } if arguments == &[tag, 0, 0, 0, 0].map(NativeExpr::Int)
        ));
    }
    let pair_type = functions
        .iter()
        .find(|function| function.name == "send_pair")
        .and_then(|function| function.params.get(1))
        .copied()
        .expect("qualified Pair parameter type");
    assert!(matches!(pair_type, NativeType::ManagedRef(_)));
    let [tag, lo, hi] = pair_type.boundary_type().transition_words();
    let pair_transition_words = [tag, lo, hi, 0, 0];
    let pair_words = pair_transition_words.map(NativeExpr::Int);
    for (name, operation, expected_arguments) in [
        ("send_pair", NativeTransitionOperation::SendTyped, 7),
        ("receive_pair", NativeTransitionOperation::ReceiveTyped, 5),
    ] {
        let function = functions
            .iter()
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("{name} function"));
        let NativeExpr::Suspend {
            operation: actual,
            arguments,
            ..
        } = &function.body
        else {
            panic!("{name} must suspend");
        };
        assert_eq!(*actual, operation, "{name}");
        assert_eq!(arguments.len(), expected_arguments, "{name}");
        let metadata_start = usize::from(name == "send_pair");
        assert_eq!(
            arguments[metadata_start..metadata_start + 5],
            pair_words,
            "{name}"
        );
    }
    let composed = functions
        .iter()
        .find(|function| function.name == "composed_receive")
        .expect("composed typed receive function");
    assert!(matches!(
        composed.body,
        NativeExpr::CallThen { .. } | NativeExpr::Let { .. } | NativeExpr::TailCall { .. }
    ));
    let composed_export = composed.export_id;
    let composed_size = functions
        .iter()
        .find(|function| function.name == "composed_receive_size")
        .expect("non-identity composed typed receive function");
    assert!(matches!(
        composed_size.body,
        NativeExpr::CallThen { .. } | NativeExpr::Let { .. }
    ));
    let composed_size_export = composed_size.export_id;
    for name in ["wrap_pair", "unwrap_pair"] {
        let function = functions
            .iter()
            .find(|function| function.name == name)
            .unwrap_or_else(|| panic!("{name} function"));
        assert_eq!(function.body, NativeExpr::Param(0), "{name}");
    }
    let pair_receive_export = functions
        .iter()
        .find(|function| function.name == "receive_pair")
        .expect("typed public receive export")
        .export_id;
    let object = emit_native_application_object("typed_mailbox", &modules)
        .expect("composed typed receive must emit native code");
    // The exact identity wrapper is erased, leaving a tail receive with no
    // completion callable. A semantically observable wrapper still composes a
    // seven-word continuation frame.
    assert_typed_receive_frame(&object, composed_export, [5, 0, 0, 0, 0], false);
    assert_typed_receive_frame(&object, composed_size_export, [5, 0, 0, 0, 0], true);
    assert_typed_receive_frame(&object, pair_receive_export, pair_transition_words, false);
}

/// Links and invokes one generated composed Receive entry.
fn assert_typed_receive_frame(
    object: &[u8],
    export_id: u64,
    type_words: [i64; 5],
    completion_frame: bool,
) {
    let root = std::env::temp_dir().join(format!(
        "terlan-typed-mailbox-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("typed mailbox fixture directory");
    let object_path = root.join("typed_mailbox.o");
    let harness_path = root.join("harness.rs");
    let executable_path = root.join("harness");
    fs::write(&object_path, object).expect("typed mailbox object");
    let type_words = type_words.map(|word| word.to_string()).join(", ");
    fs::write(
        &harness_path,
        with_dispatch_lookup_harness(TYPED_RECEIVE_HARNESS)
            .replace("$EXPORT_ID", &export_id.to_string())
            .replace("$TYPE_WORDS", &type_words)
            .replace("$EXPECTED_LEN", if completion_frame { "7" } else { "5" })
            .replace(
                "$COMPLETION_ASSERTIONS",
                if completion_frame {
                    "assert_ne!(transitions[5], 0);\n    assert_eq!(transitions[6], 0);"
                } else {
                    ""
                },
            ),
    )
    .expect("typed mailbox harness");
    let compile = Command::new("rustc")
        .arg("--edition=2021")
        .arg(&harness_path)
        .arg("-C")
        .arg(format!("link-arg={}", object_path.display()))
        .arg("-o")
        .arg(&executable_path)
        .output()
        .expect("compile typed mailbox harness");
    assert!(
        compile.status.success(),
        "typed mailbox harness failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new(&executable_path)
        .output()
        .expect("run typed mailbox harness");
    assert!(
        run.status.success(),
        "typed mailbox frame was malformed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    fs::remove_dir_all(root).expect("remove typed mailbox fixture");
}

/// Linked probe for the exact typed Receive operation-argument count.
const TYPED_RECEIVE_HARNESS: &str = r#"
use std::ffi::c_void;

unsafe extern "C" {
    fn terlan_native_dispatch_v4(
        context: *mut c_void,
        allocator: *const c_void,
        closure_resolver: *const c_void,
        dispatch_lookup: *const c_void,
        callable_recorder: *const c_void,
        export_id: u64,
        arguments: *const i64,
        arity: u64,
        result: *mut i64,
        transitions: *mut i64,
        transition_capacity: u64,
        transition_len: *mut u64,
    ) -> i32;
}

fn main() {
    let mut result = 0_i64;
    let mut transitions = [0_i64; 8];
    let mut transition_len = 0_u64;
    let status = unsafe {
        terlan_native_dispatch_v4(
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            dispatch_lookup as *const c_void,
            std::ptr::null(),
            $EXPORT_ID,
            std::ptr::null(),
            0,
            &mut result,
            transitions.as_mut_ptr(),
            transitions.len() as u64,
            &mut transition_len,
        )
    };
    assert_eq!(status, 38);
    assert_ne!(result, 0);
    assert_eq!(transition_len, $EXPECTED_LEN);
    assert_eq!(&transitions[..5], &[$TYPE_WORDS]);
    $COMPLETION_ASSERTIONS
}
"#;

#[test]
fn exit_reason_receivers_lower_to_failure_transitions() {
    use crate::terlan_typeck::CorePrimitiveIntrinsic;
    let syntax = parse_module_as_syntax_output(
        r#"
module receiver_failure.
import std.vm.Process.
import std.vm.Process.ExitReason.
pub direct(code: Int): Unit -> (Process.exit_reason(code)).fail().
pub bound(code: Int): Unit -> let reason = Process.exit_reason(code); reason.fail().
pub typed(reason: ExitReason): Unit -> reason.fail().
pub guard(kind: Int): String -> if {
    kind == 0 -> "cpu";
    true -> let _failed = (Process.exit_reason(7260)).fail(); "cpu"
}.
"#,
    )
    .expect("parse receiver failure fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    // The short imported parameter type needs its declaring module, as it has
    // in a closed source application. No method declaration is needed for the
    // compiler-owned failure intrinsic.
    let process_syntax =
        parse_module_as_syntax_output("module std.vm.Process. pub opaque type ExitReason.")
            .unwrap();
    let process_resolved = resolve_syntax_module_output(&process_syntax).module;
    let process_core = lower_syntax_module_output_to_core(&process_syntax, &process_resolved);
    let modules =
        NativeModule::lower_application(&[&core, &process_core]).expect("lower failure receivers");
    for name in ["direct", "bound", "typed"] {
        let function = modules[0]
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        assert_eq!(function.params, [NativeType::Int]);
        let (body, parameter) = if name == "bound" {
            let NativeExpr::Let { bindings, body } = &function.body else {
                panic!("expected local binding")
            };
            assert_eq!(bindings, &[NativeExpr::Param(0)]);
            (body.as_ref(), 1)
        } else {
            (&function.body, 0)
        };
        assert!(
            matches!(body, NativeExpr::Suspend {
            operation: NativeTransitionOperation::Failure, arguments, ..
        } if arguments == &[NativeExpr::Param(parameter)]),
            "{name}: {body:?}"
        );
    }
    let receiver = CoreType::Named("std.vm.Process.ExitReason".into());
    let operation = crate::terlan_typeck::core_intrinsic_lowering::core_typed_receiver_intrinsic(
        &receiver, "fail", 1,
    )
    .expect("typed failure intrinsic");
    assert_eq!(operation, CorePrimitiveIntrinsic::VmProcessFail);
    assert_eq!(
        crate::terlan_typeck::core_intrinsic_lowering::core_primitive_intrinsic_effects(&operation)
            .effects,
        ["vm_effect_execution"]
    );
    for ty in [CoreType::Int, CoreType::Named("app.ExitReason".into())] {
        assert!(
            crate::terlan_typeck::core_intrinsic_lowering::core_typed_receiver_intrinsic(
                &ty, "fail", 1
            )
            .is_none()
        );
    }
}

#[test]
fn checked_timer_receiver_lowers_to_vm_timer_transition() {
    let cores = super::super::source_constructor_test::checked_source_cores(&[
        "module typed_timer_receiver.\nimport std.vm.Process.{Timer}.\npub sleep_receiver(timer: Timer): Unit -> timer.sleep().\n"
    ]);
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .expect("checked timer receiver");
    let function = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.source_function == "sleep_receiver")
        .expect("receiver function");
    assert_eq!(function.params, [NativeType::Int]);
    assert_eq!(function.return_type, NativeType::Unit);
    assert!(
        matches!(&function.body, NativeExpr::Suspend {
        operation: NativeTransitionOperation::Timer, arguments, ..
    } if arguments == &[NativeExpr::Param(0)]),
        "{:?}",
        function.body
    );
}
