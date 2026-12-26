use super::*;
use crate::self_host_ir::{IrModule, IrParameter, IrTerminator, ABI_MAJOR, ABI_MINOR};

fn function(
    module: &str,
    name: &str,
    instructions: Vec<IrInstruction>,
    returned: &str,
) -> IrFunction {
    IrFunction {
        module_name: module.to_owned(),
        name: name.to_owned(),
        arity: 1,
        capture_count: 0,
        receiver_mutable: false,
        receiver_command: false,
        type_parameters: Vec::new(),
        parameters: vec![IrParameter {
            name: "value".to_owned(),
            type_name: "Int".to_owned(),
        }],
        return_type: "Int".to_owned(),
        blocks: vec![IrBlock {
            label: "entry".to_owned(),
            instructions,
            terminator: IrTerminator {
                opcode: "return".to_owned(),
                operands: vec![returned.to_owned()],
                targets: Vec::new(),
            },
        }],
        native_symbol: None,
    }
}

fn envelope(module: &str, function: IrFunction) -> BackendEnvelope {
    BackendEnvelope {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        target: "terlan-vm".to_owned(),
        module: IrModule {
            name: module.to_owned(),
            structs: Vec::new(),
            functions: vec![function],
        },
    }
}

fn imported_call(module: &str) -> IrInstruction {
    IrInstruction {
        opcode: "call-import".to_owned(),
        result: Some("result".to_owned()),
        operands: vec![module.to_owned(), "id".to_owned(), "value".to_owned()],
        operand_types: vec![None, None, Some("Int".to_owned())],
        type_name: "Int".to_owned(),
        continuation_ordinal: None,
        try_region: None,
    }
}

#[test]
fn imported_call_uses_global_application_index() {
    let provider = envelope("provider", function("provider", "id", Vec::new(), "value"));
    let caller = envelope(
        "caller",
        function("caller", "run", vec![imported_call("provider")], "result"),
    );
    let modules = lower_self_hosted_application(&[provider, caller])
        .expect("admitted cross-module application");
    let NativeExpr::Let { bindings, .. } = &modules[1].functions[0].body else {
        panic!("caller body must bind imported result")
    };
    assert!(matches!(
        bindings.as_slice(),
        [NativeExpr::Call { function: 0, .. }]
    ));
}

#[test]
fn bytes_from_list_contextualizes_the_uninhabited_empty_list() {
    let instruction = IrInstruction {
        opcode: "call-import".to_owned(),
        result: Some("bytes".to_owned()),
        operands: vec![
            "std.vm.Bytes".to_owned(),
            "from_list".to_owned(),
            "empty".to_owned(),
        ],
        operand_types: vec![None, None, Some("List[Int]".to_owned())],
        type_name: "Bytes".to_owned(),
        continuation_ordinal: None,
        try_region: None,
    };
    let values = HashMap::from([("empty".to_owned(), (0, native_type("List[Never]").unwrap()))]);

    let expression = bytes_from_list_call(
        &instruction,
        &["empty".to_owned()],
        NativeType::BytesRef,
        &values,
    )
    .expect("contextual empty byte list");

    let NativeExpr::ManagedOperation { args, .. } = expression else {
        panic!("Bytes.from_list must lower to one managed operation")
    };
    assert!(matches!(
        args.as_slice(),
        [NativeExpr::ManagedOperation { args, .. }] if args.is_empty()
    ));
}

#[test]
fn missing_import_target_is_rejected() {
    let caller = envelope(
        "caller",
        function("caller", "run", vec![imported_call("missing")], "result"),
    );
    let error = lower_self_hosted_application(&[caller]).expect_err("missing import");
    assert!(
        error.contains("has no signature-compatible owner"),
        "unexpected missing import diagnostic: {error}"
    );
}

/// Both public consumers must expose the same failure before emitting bytes.
#[cfg(feature = "native-codegen")]
#[test]
fn public_backend_preserves_lowering_cause_without_publishing() {
    use crate::self_host_native_backend::{emit_application, publish_application_image};
    use std::error::Error;

    let caller = envelope(
        "caller",
        function("caller", "run", vec![imported_call("missing")], "result"),
    );
    let json = serde_json::to_string(&caller).expect("encode ABI input");
    let application = [crate::self_host_ir::decode_and_validate(&json).expect("admit ABI input")];
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("caller.tvm");
    std::fs::write(&output, b"previous image").unwrap();
    let object = emit_application(&application).expect_err("missing import");
    let image = publish_application_image(&application, &output).expect_err("missing import");
    assert_eq!(object.to_string(), image.to_string());
    for error in [object, image] {
        let diagnostic = error.diagnostic();
        assert_eq!(diagnostic.domain(), ErrorDomain::NativeIrEmission);
        assert_eq!(
            diagnostic.code(),
            "self-host.native-adapter.function-lowering"
        );
        assert!(diagnostic.context().contains("caller.run/1"));
        let cause = error
            .source()
            .and_then(|source| source.downcast_ref::<BoundaryError>())
            .expect("preserve the failing call's diagnostic");
        assert_eq!(cause.code(), "self-host.native-adapter.call");
        assert!(cause
            .context()
            .contains("has no signature-compatible owner"));
    }
    assert_eq!(std::fs::read(&output).unwrap(), b"previous image");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Image preparation failures must retain the concrete OS error for the caller.
#[cfg(feature = "native-codegen")]
#[test]
fn public_backend_preserves_output_directory_failure() {
    use std::error::Error;

    let input = envelope("provider", function("provider", "id", Vec::new(), "value"));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"existing").unwrap();
    let output = file.join("app.tvm");
    let error = crate::self_host_native_backend::publish_application_image(&[input], &output)
        .expect_err("a file cannot be a directory");
    assert_eq!(error.diagnostic().code(), "self-host.native-image.output");
    assert_eq!(
        error.diagnostic().domain(),
        ErrorDomain::NativeImageAdmission
    );
    assert!(error.source().unwrap().is::<std::io::Error>());
    assert_eq!(std::fs::read(file).unwrap(), b"existing");
}

/// Check source lowering, ABI admission, strict equivalence and VM execution together.
#[cfg(feature = "native-codegen")]
#[test]
fn scalar_moves_match_source_and_execute_in_a_sealed_image() {
    use crate::runtime::vm::{pure_native::PureNativeExecutionShard, ReplValue};
    use crate::self_host_native_backend::{compare_native_ir, publish_application_image};

    let source = include_str!("../../../../../compiler/self_host/corpus/backend/Arithmetic.terl");
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let module = "self_host_fixture.Arithmetic";
    let instruction = |opcode: &str, result: &str, operands: &[&str]| IrInstruction {
        opcode: opcode.into(),
        result: Some(result.into()),
        operands: operands.iter().map(|operand| (*operand).into()).collect(),
        operand_types: vec![Some("Int".into()); operands.len()],
        type_name: "Int".into(),
        continuation_ordinal: None,
        try_region: None,
    };
    let mut add = function(
        module,
        "add",
        vec![
            instruction("move", "%1", &["left"]),
            instruction("move", "%2", &["right"]),
            instruction("add-small", "%0", &["%1", "%2"]),
        ],
        "%0",
    );
    add.arity = 2;
    add.parameters = ["left", "right"]
        .map(|name| IrParameter {
            name: name.into(),
            type_name: "Int".into(),
        })
        .into();
    let json = serde_json::to_string(&envelope(module, add)).unwrap();
    let application = [crate::self_host_ir::decode_and_validate(&json).unwrap()];
    let report = compare_native_ir(&[core], &application).unwrap();
    assert_eq!(
        report.rust_core_fingerprints,
        report.self_hosted_fingerprints
    );
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("arithmetic.tvm");
    publish_application_image(&application, &image).unwrap();
    let mut shard = PureNativeExecutionShard::load_image(&image).unwrap();
    let value = shard
        .call(
            "self_host_fixture.Arithmetic.add",
            &[ReplValue::Int(47), ReplValue::Int(-5)],
        )
        .unwrap();
    assert_eq!(value, ReplValue::Int(42));
    shard.shutdown().unwrap();
}

const CALL_PAYLOADS: [&str; 20] = [
    "Unit",
    "Bool",
    "Int",
    "Float",
    "Atom",
    "String",
    "Binary",
    "BitString",
    "Bytes",
    "List[Never]",
    "sample.Row",
    "sample.Ticket[sample.Row]",
    "sample.Signal",
    "(Bool, String)",
    "Option[String]",
    "Result[Bool, String]",
    "Set[Atom]",
    "Map[String, Int]",
    "Array[2, Bool]",
    "user.String",
];

#[test]
fn callback_type_parsing_matches_call_sites_across_payloads() {
    for payload in CALL_PAYLOADS {
        let value = native_type(payload).unwrap();
        let callback = closure_type(&[value, NativeType::Bool], value).unwrap();
        let signature = format!("({payload}, Bool) -> {payload}");
        assert_eq!(native_type(&signature).unwrap(), callback, "{payload}");
        let nested = format!("({signature}, {payload}) -> {signature}");
        let expected = closure_type(&[callback, value], callback).unwrap();
        assert_eq!(native_type(&nested).unwrap(), expected, "{payload}");

        // Specialization scans the whole application before conversion of a
        // single signature. Exercise that path across an import as well.
        let mut identity = function("provider", "id", vec![], "value");
        identity.parameters[0].type_name = nested.clone();
        identity.return_type = nested.clone();
        let mut call = imported_call("provider");
        call.operand_types[2] = Some(nested.clone());
        call.type_name = nested.clone();
        let mut caller = function("caller", "run", vec![call], "result");
        caller.parameters[0].type_name = nested.clone();
        caller.return_type = nested;
        let application = [envelope("provider", identity), envelope("caller", caller)];
        let modules = lower_self_hosted_application(&application)
            .unwrap_or_else(|error| panic!("{payload}: {error}"));
        for module in modules {
            assert_eq!(module.functions.len(), 1, "{payload}");
            assert_eq!(module.functions[0].return_type, expected, "{payload}");
        }
    }
}

#[test]
fn direct_callbacks_share_abi_size_depth_and_syntax_checks() {
    let chain = |depth| format!("{}Bool", "() -> ".repeat(depth));
    assert!(native_type(&chain(63)).is_ok());
    let overlong = format!("() -> sample.{}", "A".repeat(4096));
    for (source, reason) in [
        (chain(64), "64-level"),
        (overlong, "4096-byte"),
        ("(String, ) -> Bool".to_owned(), "empty"),
        ("() ->".to_owned(), "function result type is empty"),
        ("(Dynamic) -> Int".to_owned(), "not closed"),
        ("(Int) -> Term".to_owned(), "not closed"),
    ] {
        let error = native_type(&source)
            .expect_err("invalid signature")
            .to_string();
        assert!(error.contains(reason), "{error}");
        assert!(super::super::self_host_managed_layouts::native_type(&source).is_err());
    }
}

#[test]
fn mutable_calls_retain_the_receiver_only_for_unit_commands() {
    for payload in CALL_PAYLOADS {
        let ty = native_type(payload).unwrap();
        let values = ValueCatalog::from([("value".into(), (7, ty))]);
        for result in [ty, NativeType::Unit] {
            let mut functions = FunctionCatalog::new();
            functions.insert(
                ("app.Store".into(), "id".into(), 1),
                LocalFunction {
                    index: 12,
                    capture_count: 0,
                    parameters: vec![ty],
                    result,
                },
            );
            let mut call = imported_call("Store");
            call.opcode = "call-import-mut-receiver".into();
            call.type_name = payload.into();
            call.operands.insert(2, "place".into());
            call.operand_types[2] = Some(payload.into());
            call.operand_types.insert(2, None);
            let imported = imported_mutable_call(&call, "test", ty, &values, &functions).unwrap();
            call.opcode = "call-local-mut-receiver".into();
            call.operands.remove(0);
            call.operand_types.remove(0);
            let local = local_mutable_call(&call, "app.Store", ty, &values, &functions).unwrap();
            for expr in [imported, local] {
                let call = if result == ty {
                    &expr
                } else {
                    let NativeExpr::Let { bindings, body } = &expr else {
                        panic!("lost {payload} receiver")
                    };
                    assert!(matches!(**body, NativeExpr::Param(7)));
                    assert_eq!(bindings.len(), 1);
                    &bindings[0]
                };
                assert!(
                    matches!(call,NativeExpr::Call {function:12,args} if matches!(args.as_slice(),[NativeExpr::Param(7)])),
                    "{payload}"
                );
            }
        }
    }
}

#[test]
fn imported_calls_respect_scope_ambiguity_and_receiver_ownership() {
    let ty = NativeType::Bool;
    let values = ValueCatalog::from([("value".into(), (1, ty))]);
    let mut functions = FunctionCatalog::new();
    let target = |index| LocalFunction {
        index,
        capture_count: 0,
        parameters: vec![ty],
        result: ty,
    };
    let key = |name: &str| (name.to_owned(), "id".to_owned(), 1);
    let resolve = |name: &str, functions: &FunctionCatalog| {
        let mut call = imported_call(name);
        call.type_name = "Bool".into();
        call.operand_types[2] = Some("Bool".into());
        expressions::imported_call(&call, "app.Store", NativeType::Bool, &values, functions)
    };
    functions.insert(key("other.Library"), target(1));
    assert!(matches!(
        resolve("Store", &functions).unwrap(),
        NativeExpr::Call { function: 1, .. }
    ));
    functions.insert(key("app.Store"), target(2));
    assert!(matches!(
        resolve("Store", &functions).unwrap(),
        NativeExpr::Call { function: 2, .. }
    ));
    functions.insert(key("other.Store"), target(3));
    assert!(resolve("Store", &functions)
        .unwrap_err()
        .to_string()
        .contains("ambiguous signature-compatible owners"));
    for name in ["", "app.Store"] {
        assert!(matches!(
            resolve(name, &functions).unwrap(),
            NativeExpr::Call { function: 2, .. }
        ));
    }
    functions.insert(
        key("app.Store"),
        LocalFunction {
            result: NativeType::Unit,
            ..target(2)
        },
    );
    let mut command = imported_call("app.Store");
    command.opcode = "call-import-mut-receiver".into();
    command.operands.insert(2, "place".into());
    command.operand_types[2] = Some("Bool".into());
    command.operand_types.insert(2, None);
    let error =
        imported_mutable_call(&command, "test", NativeType::Int, &values, &functions).unwrap_err();
    assert!(error
        .to_string()
        .contains("continuation does not preserve its receiver type"));
}
