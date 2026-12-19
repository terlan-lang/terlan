use std::collections::HashMap;

use super::hir::{resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface};
use super::syntax::{parse_interface_module_as_syntax_output, parse_module_as_syntax_output};
use super::typeck::type_check_syntax_module_output;

#[test]
fn native_declarations_do_not_infer_purity_from_missing_or_placeholder_bodies() {
    let module = parse_module_as_syntax_output("module effects.Native. @compiler.native pub read(): Int. @compiler.native pub legacy(): Int -> 0. pub wrapper(): Int -> read().").unwrap();
    let interface = syntax_module_output_to_interface(&module);
    for name in ["read", "legacy", "wrapper"] {
        assert!(!interface.functions[&(name.into(), 0)].pure, "{name}");
    }
}

/// Verifies body-available purity survives the public interface boundary.
///
/// Inputs:
/// - Unannotated arithmetic, helper-chain, recursive, and receiver functions.
///
/// Output:
/// - Direct and rendered/reparsed interfaces mark every callable pure.
///
/// Transformation:
/// - Exercises conservative syntax inference before implementation bodies are
///   removed from an importable module summary.
#[test]
fn interfaces_export_inferred_purity_for_body_available_callables() {
    let provider = parse_module_as_syntax_output(
        "\
module provider.Math.\n\
\n\
pub struct Box {\n\
    value: Int\n\
}.\n\
\n\
double(value: Int): Int ->\n\
    value * 2.\n\
\n\
pub normalize(value: Int): Int ->\n\
    double(value) + 1.\n\
\n\
left(value: Int): Int ->\n\
    right(value).\n\
\n\
right(value: Int): Int ->\n\
    left(value).\n\
\n\
pub cycle(value: Int): Int ->\n\
    left(value).\n\
\n\
pub (box: Box) read(): Int ->\n\
    box.value.\n\
",
    )
    .expect("parse inferred-purity provider");
    let interface = syntax_module_output_to_interface(&provider);

    for identity in [
        ("normalize".to_string(), 1),
        ("cycle".to_string(), 1),
        ("read".to_string(), 1),
    ] {
        assert!(
            interface
                .functions
                .get(&identity)
                .is_some_and(|signature| signature.pure),
            "missing inferred purity for {identity:?}"
        );
    }

    let rendered = interface.to_terlan_interface_type_text();
    assert!(rendered.contains("@pure\npub normalize(value: Int): Int."));
    assert!(rendered.contains("@pure\npub cycle(value: Int): Int."));
    assert!(rendered.contains("@pure\npub (box: Box) read(): Int."));
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("reparse inferred-purity interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    assert!(reparsed_interface
        .functions
        .get(&("normalize".to_string(), 1))
        .is_some_and(|signature| signature.pure));
}

/// Verifies unrelated callable metadata does not disable body inference.
///
/// Inputs:
/// - A body-available public test function carrying `@test`, but not `@pure`.
///
/// Output:
/// - Its generated interface records compiler-inferred purity.
///
/// Transformation:
/// - Locks the requirement that purity inference covers all body-available
///   functions rather than only declarations with an empty annotation list.
#[test]
fn interfaces_infer_purity_for_body_available_annotated_callables() {
    let provider = parse_module_as_syntax_output(
        "\
module provider.Annotated.\n\
\n\
@test\n\
pub succeeds(): Bool ->\n\
    true.\n\
",
    )
    .expect("parse annotated inferred-purity provider");
    let interface = syntax_module_output_to_interface(&provider);

    assert!(
        interface
            .functions
            .get(&("succeeds".to_string(), 0))
            .is_some_and(|signature| signature.pure),
        "body-available @test function should receive inferred purity"
    );
}

/// Verifies interface inference refuses unproven effect boundaries.
///
/// Inputs:
/// - Indexed mutation, a qualified unknown call, a dynamic function call, and
///   a compiler-native declaration body.
///
/// Output:
/// - No corresponding public signature receives inferred purity.
///
/// Transformation:
/// - Locks the inference pass to positive proof rather than optimistic absence
///   of a known standard-library operation name.
#[test]
fn interfaces_do_not_infer_purity_across_unproven_effect_boundaries() {
    let provider = parse_module_as_syntax_output(
        "\
module provider.Effects.\n\
\n\
import provider.External.\n\
\n\
pub mutate(items: List[Int]): Unit ->\n\
    items[0] = 1.\n\
\n\
pub load(value: Int): Int ->\n\
    External.load(value).\n\
\n\
pub apply(callback: (Int) -> Int, value: Int): Int ->\n\
    callback(value).\n\
\n\
@compiler.native\n\
pub connect(): Dynamic.\n\
",
    )
    .expect("parse effectful provider");
    let interface = syntax_module_output_to_interface(&provider);

    for identity in [
        ("mutate".to_string(), 1),
        ("load".to_string(), 1),
        ("apply".to_string(), 2),
        ("connect".to_string(), 0),
    ] {
        assert!(
            interface
                .functions
                .get(&identity)
                .is_some_and(|signature| !signature.pure),
            "unexpected inferred purity for {identity:?}"
        );
    }
}

/// Verifies consumers use inferred provider purity without source annotations.
///
/// Inputs:
/// - An unannotated pure provider implementation and an `@pure` consumer.
///
/// Output:
/// - Consumer typechecking succeeds with no purity diagnostics.
///
/// Transformation:
/// - Converts the provider body to an interface, resolves the consumer against
///   that interface, and validates the cross-module call contract.
#[test]
fn pure_consumer_accepts_cross_module_inferred_purity() {
    let provider = parse_module_as_syntax_output(
        "\
module provider.Math.\n\
\n\
pub normalize(value: Int): Int ->\n\
    value * 100.\n\
",
    )
    .expect("parse pure provider");
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let consumer = parse_module_as_syntax_output(
        "\
module consumer.App.\n\
\n\
import provider.Math.\n\
\n\
@pure\n\
pub run(value: Int): Int ->\n\
    Math.normalize(value).\n\
",
    )
    .expect("parse pure consumer");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

/// Verifies an effectful provider remains unavailable to a pure consumer.
///
/// Inputs:
/// - An unannotated provider with indexed mutation and an `@pure` consumer.
///
/// Output:
/// - Consumer typechecking reports the imported effectful call.
///
/// Transformation:
/// - Converts the provider to an interface before resolving the consumer, so
///   this exercises the same summary boundary used by separately built code.
#[test]
fn pure_consumer_rejects_cross_module_unproven_effect() {
    let provider = parse_module_as_syntax_output(
        "\
module provider.State.\n\
\n\
pub replace_first(items: List[Int], value: Int): Unit ->\n\
    items[0] = value.\n\
",
    )
    .expect("parse effectful provider");
    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let consumer = parse_module_as_syntax_output(
        "\
module consumer.App.\n\
\n\
import provider.State.\n\
\n\
@pure\n\
pub run(items: List[Int]): Unit ->\n\
    State.replace_first(items, 1).\n\
",
    )
    .expect("parse pure consumer");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(
                "function run annotated @pure must be pure; found effectful imported function call"
            )),
        "missing imported effect diagnostic: {diagnostics:?}"
    );
}

/// Both declaration forms must export the same types and effects. Consumers
/// exercise the exported fact through a receiver call inside a guard.
#[test]
fn intrinsic_receiver_keeps_its_proof_without_a_body() {
    let mut rendered = Vec::new();
    for body in [" -> 0", ""] {
        let provider = parse_module_as_syntax_output(&format!(
            "module std.core.String. @compiler.intrinsic pub (value: String) length(): Int{body}."
        ))
        .unwrap();
        let interface = syntax_module_output_to_interface(&provider);
        assert!(interface.functions[&("length".into(), 1)].pure);
        rendered.push(interface.to_terlan_interface_type_text());
        let interfaces = HashMap::from([(provider.module_name.clone(), interface)]);
        let consumer = parse_module_as_syntax_output(
            "module client.Example. import std.core.String.{length}.
             @pure pub size(value: String): Int ->
                case value { s where s.length() > 0 -> s.length(); _ -> 0 }.",
        )
        .unwrap();
        let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces);
        assert!(
            resolved.module.diagnostics.is_empty(),
            "{:?}",
            resolved.module.diagnostics
        );
        let diagnostics = type_check_syntax_module_output(&consumer, &resolved.module);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
    assert_eq!(rendered[0], rendered[1]);
}

#[test]
fn intrinsic_proofs_require_pure_defaults_and_no_write_back() {
    for (module, signature, name, arity) in [
        (
            "std.core.String",
            "length(value: String = read()): Int",
            "length",
            1,
        ),
        (
            "std.collections.List",
            "(mut items: List[Int]) clear(): Unit",
            "clear",
            1,
        ),
        (
            "std.core.Task",
            "(task: Task[Int]) result(): Result[Int, Error]",
            "result",
            1,
        ),
        ("std.core.String", "length(): Int", "length", 0),
    ] {
        let provider = parse_module_as_syntax_output(&format!(
            "module {module}. @compiler.native pub read(): String. @compiler.intrinsic pub {signature}."
        )).unwrap();
        assert!(
            !syntax_module_output_to_interface(&provider).functions[&(name.into(), arity)].pure,
            "{signature}"
        );
    }
}

#[test]
fn guards_reject_unproven_intrinsics_with_or_without_placeholder_bodies() {
    for (module, name, args, params) in [
        ("std.vm.Debugger", "debug", "", ""),
        ("std.vm.Process", "receive_int", "", ""),
        ("std.vm.Tcp", "listen", "80", "port: Int"),
        ("std.io.Console", "println", "\"x\"", "value: String"),
        ("std.core.String", "unknown", "", ""),
        ("external.Library", "unknown", "", ""),
    ] {
        for body in [" -> 0", ""] {
            let provider = parse_module_as_syntax_output(&format!(
                "module {module}. @compiler.intrinsic pub {name}({params}): Int{body}."
            ))
            .unwrap();
            let interface = syntax_module_output_to_interface(&provider);
            assert!(
                !interface.functions[&(name.into(), usize::from(!args.is_empty()))].pure,
                "{module}.{name}"
            );
            let interfaces = HashMap::from([(provider.module_name.clone(), interface)]);
            let alias = module.rsplit('.').next().unwrap();
            let consumer = parse_module_as_syntax_output(&format!(
                "module consumer.Example. import {module}.
                 pub classify(n: Int): Int ->
                    case n {{ x where {alias}.{name}({args}) > 0 -> x; _ -> 0 }}."
            ))
            .unwrap();
            let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces);
            assert!(
                resolved.module.diagnostics.is_empty(),
                "{:?}",
                resolved.module.diagnostics
            );
            let diagnostics = type_check_syntax_module_output(&consumer, &resolved.module);
            assert!(
                diagnostics.iter().any(|d| d
                    .message
                    .contains("case guard must be pure; found effectful imported function call")),
                "{module}.{name}: {diagnostics:?}"
            );
        }
    }
}
