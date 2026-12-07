//! Source constructor bodies must execute, not merely select a field layout.

use super::native_object_test_support::{
    assert_managed_native_object_invocations, NativeObjectInvocation,
};
use super::{emit_native_application_object, status, NativeModule};
use crate::terlan_hir::{
    checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
    syntax_module_output_to_interface,
};
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{lower_syntax_module_output_to_core, type_check_syntax_module_output};

/// Mutates one numeric token regardless of formatter grouping, failing on drift.
pub(super) fn replace_integer_literal(source: &str, original: i64, replacement: i64) -> String {
    use crate::terlan_syntax::integer_literals::{format_integer, parse_integer};
    let tokens = crate::terlan_syntax::lexer::lex(source).expect("lex provider fixture");
    let matches = tokens
        .iter()
        .filter(|token| {
            token.kind == crate::terlan_syntax::TokenKind::Int
                && parse_integer(&token.text) == Some(original)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "fixture must contain one integer {original}"
    );
    let token = matches[0];
    format!(
        "{}{}{}",
        &source[..token.start],
        format_integer(replacement),
        &source[token.end..]
    )
}

#[path = "source_constructor_test/early.rs"]
mod early;
#[path = "source_constructor_test/late.rs"]
mod late;
pub(super) use late::checked_provider;

pub(super) fn check_sources(sources: &[&str]) -> Vec<NativeModule> {
    check_sources_with_core_mutator(sources, |_| {})
}

/// Compiles multiple independent `check/0` roots through one native application.
pub(super) fn check_source_roots(sources: &[&str], root_indices: &[usize]) -> Vec<NativeModule> {
    check_sources_with_core_mutator_and_roots(sources, root_indices, |_| {})
}

fn check_sources_with_core_mutator(
    sources: &[&str],
    mutate: impl FnOnce(&mut Vec<crate::terlan_typeck::CoreModule>),
) -> Vec<NativeModule> {
    check_sources_with_core_mutator_and_roots(sources, &[0], mutate)
}

fn check_sources_with_core_mutator_and_roots(
    sources: &[&str],
    root_indices: &[usize],
    mutate: impl FnOnce(&mut Vec<crate::terlan_typeck::CoreModule>),
) -> Vec<NativeModule> {
    let mut cores = checked_source_cores(sources);
    mutate(&mut cores);
    assert!(
        !root_indices.is_empty(),
        "native source roots cannot be empty"
    );
    let roots = root_indices
        .iter()
        .map(|index| {
            cores
                .get(*index)
                .unwrap_or_else(|| panic!("native source root index {index} is absent"))
                .module
                .clone()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        roots.len(),
        root_indices.len(),
        "native source roots must be unique"
    );
    let retained = roots
        .iter()
        .map(|root| (root.clone(), "check".to_string(), 0))
        .collect::<Vec<_>>();
    super::prune_application_to_function_roots(&mut cores, &retained)
        .expect("retain source constructor dependencies");
    let modules = NativeModule::lower_application(&cores.iter().collect::<Vec<_>>())
        .unwrap_or_else(|error| {
            panic!(
                "lower constructor body: {error}; source CoreIR: {}",
                cores[0].contract_text()
            )
        });
    let application = roots.first().expect("native source application root");
    let object =
        emit_native_application_object(application, &modules).expect("emit constructor body");
    let check_exports = roots
        .iter()
        .map(|root| {
            let module = modules
                .iter()
                .find(|module| &module.name == root)
                .unwrap_or_else(|| panic!("native source root `{root}` was not lowered"));
            let exports = module
                .functions
                .iter()
                .filter(|function| {
                    function.public
                        && function.source_function == "check"
                        && function.source_arity == 0
                })
                .map(|function| function.export_id)
                .collect::<Vec<_>>();
            assert_eq!(
                exports.len(),
                1,
                "native source root `{root}` must retain one public check export"
            );
            exports[0]
        })
        .collect::<Vec<_>>();
    let invocations = check_exports
        .into_iter()
        .map(|export_id| NativeObjectInvocation {
            export_id,
            arguments: vec![],
            expected_status: status::OK,
            expected_result: Some(1),
        })
        .collect::<Vec<_>>();
    assert_managed_native_object_invocations(application, &modules, &object, &invocations);
    modules
}

/// Checks and lowers source providers before native application linking.
pub(super) fn checked_source_cores(sources: &[&str]) -> Vec<crate::terlan_typeck::CoreModule> {
    let syntaxes = sources
        .iter()
        .map(|source| parse_module_as_syntax_output(source).expect("parse source constructor"))
        .collect::<Vec<_>>();
    let mut interfaces = syntaxes
        .iter()
        .flat_map(checked_in_std_interfaces_for_module)
        .collect::<std::collections::HashMap<_, _>>();
    for syntax in &syntaxes {
        let interface = syntax_module_output_to_interface(syntax);
        interfaces.insert(interface.module.clone(), interface);
    }
    crate::formal_pipeline::interface_contract::expand_interface_graph(&syntaxes, &mut interfaces);
    syntaxes
        .iter()
        .map(|syntax| {
            let resolved = resolve_syntax_module_output_with_interfaces(syntax, &interfaces).module;
            let (syntax, diagnostics) =
                crate::terlan_typeck::expand_syntax_includes(syntax.clone(), &resolved);
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
            let resolved =
                resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
            let (diagnostics, receiver_calls) =
                crate::terlan_typeck::checked_receiver_calls::capture(|| {
                    type_check_syntax_module_output(&syntax, &resolved)
                });
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
            receiver_calls.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved))
        })
        .collect::<Vec<_>>()
}
