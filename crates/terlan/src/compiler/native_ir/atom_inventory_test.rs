//! Tests for compiler-owned finite atom inventory.

use std::collections::BTreeSet;

use crate::terlan_syntax::span::Span;
use crate::terlan_typeck::{
    CoreCaseClause, CoreEffectSet, CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CoreMapTypeField,
    CorePattern, CoreStructTypeField, CoreTupleTypeElem, CoreType,
};

use super::atom_inventory::{
    application_atom_identities, collect_expr, collect_pattern, collect_type,
    RUNTIME_JSON_ERROR_ATOMS, RUNTIME_REGEX_ERROR_ATOMS,
};

#[test]
fn sql_atoms_do_not_depend_on_application_error_patterns() {
    let mut atoms = BTreeSet::new();
    let parameter = CoreExpr::Atom("bound_value".into());
    collect_expr(&parameter, &mut atoms);
    assert_eq!(atoms.len(), 1);
    let result = CoreType::Apply {
        constructor: "Result".into(),
        args: vec![CoreType::Int, CoreType::Named("Error".into())],
    };
    let query = CoreExpr::SqlQuery {
        row_type: "tasks.Task".into(),
        bound_sql: "DELETE FROM tasks WHERE state = $1".into(),
        parameters: vec![parameter],
        has_target: false,
        query_kind: "delete".into(),
        transaction_requirement: "autocommit_allowed".into(),
        cardinality: "affected_rows".into(),
        result_type: result.contract_text(),
        result_core_type: result,
        projection_fields: vec![],
    };
    atoms.clear();
    collect_expr(&query, &mut atoms);
    assert_eq!(
        atoms.into_iter().collect::<Vec<_>>(),
        [
            "bound_value",
            "database_unavailable",
            "query_failed",
            "transaction_required"
        ]
    );
}

#[test]
fn http_atoms_require_declared_types_or_linked_providers() {
    for (source, expected) in [
        ("module plain. pub value(): Int -> 1.", vec![]),
        ("module consumer. import std.http.Request. pub value(): Int -> 1.", vec![]),
        ("module consumer. import std.http.Router. pub value(): Int -> 1.", vec![]),
        ("module std.http.Router. pub value(): Int -> 1.", vec![]),
        ("module app.Recovery. pub code(): Atom -> Atom[\"router_execution_failed\"].", vec!["router_execution_failed"]),
        ("module tuple_shape. pub value(input: {Atom[\"custom\"], Int}): Int -> 1.", vec!["custom"]),
        ("module request_shape. pub value(input: {Atom[\"request\"], Int}): Int -> 1.", vec!["request"]),
        ("module parser. type ParseFailure = Atom[\"json.parse\"]. pub value(): ParseFailure -> ParseFailure.", vec!["json.parse"]),
    ] {
        let core = super::source_constructor_test::checked_provider(source);
        assert_eq!(application_atom_identities(&[&core]), expected, "{source}");
    }
}

#[test]
fn random_error_atoms_follow_the_provider_or_import() {
    use super::atom_inventory::RUNTIME_RANDOM_ERROR_ATOMS;
    for (source, expected) in [
        ("module unrelated. pub value(): Int -> 1.", false),
        ("module std.random.Random. pub value(): Int -> 1.", true),
        (
            "module consumer. import std.random.Random. pub value(): Int -> 1.",
            true,
        ),
    ] {
        let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
        let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
        let resolved =
            crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
                .module;
        let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
        let atoms = application_atom_identities(&[&core]);
        for code in RUNTIME_RANDOM_ERROR_ATOMS {
            assert_eq!(
                atoms.iter().any(|atom| atom == code),
                expected,
                "{source}: {code}"
            );
        }
    }
    assert_eq!(RUNTIME_RANDOM_ERROR_ATOMS.len(), 5);
}

#[test]
fn base64_error_atoms_are_source_declared() {
    for source in [
        "module std.encoding.Base64. pub value(): Int -> 1.",
        "module consumer. import std.encoding.Base64. pub value(): Int -> 1.",
    ] {
        let core = super::source_constructor_test::checked_provider(source);
        assert!(application_atom_identities(&[&core]).is_empty());
    }
    let core = super::source_constructor_test::checked_provider(
        "module app.Codec. type Failure = Atom[\"base64.decode\"]. pub value(): Failure -> Failure.",
    );
    assert_eq!(application_atom_identities(&[&core]), vec!["base64.decode"]);
}

/// Module names alone cannot inject library-owned error atoms.
#[test]
fn uri_error_atoms_are_not_injected_by_provider_or_import() {
    for (source, expected) in [
        ("module unrelated. pub value(): Int -> 1.", false),
        ("module std.net.Uri. pub value(): Int -> 1.", false),
        (
            "module consumer. import std.net.Uri. pub value(): Int -> 1.",
            false,
        ),
        (
            "module package.Parser. type ParseFailure = Atom[\"uri.parse\"]. pub error(): ParseFailure -> ParseFailure.",
            true,
        ),
    ] {
        let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source)
            .expect("parse URI atom inventory");
        let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
        let resolved =
            crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
                .module;
        let core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
        let atoms = application_atom_identities(&[&core]);
        assert_eq!(atoms.iter().any(|atom| atom == "uri.parse"), expected);
    }
}

/// Proves NativeBoundary JSON error identities remain a finite canonical set.
#[test]
fn runtime_json_error_atoms_are_sorted_and_unique() {
    assert!(RUNTIME_JSON_ERROR_ATOMS
        .windows(2)
        .all(|pair| pair[0] < pair[1]));
    assert!(RUNTIME_JSON_ERROR_ATOMS.contains(&"json.parse"));
    assert!(RUNTIME_JSON_ERROR_ATOMS.contains(&"json.key_not_found"));
    assert!(RUNTIME_JSON_ERROR_ATOMS.contains(&"json.duplicate_field"));
    assert!(RUNTIME_JSON_ERROR_ATOMS.contains(&"json.invalid_page"));
    assert!(RUNTIME_JSON_ERROR_ATOMS.contains(&"json.row_width_mismatch"));
}

/// Proves the regex adapter exposes one finite compilation error identity.
#[test]
fn runtime_regex_error_atoms_are_closed() {
    assert_eq!(RUNTIME_REGEX_ERROR_ATOMS, &["regex.compile"]);
}

/// Proves recursive type inventory is canonical and omits compact scalar singletons.
#[test]
fn type_inventory_collects_nested_atom_literals_canonically() {
    let ty = CoreType::Arrow {
        params: vec![
            CoreType::AtomLiteral("ready".to_owned()),
            CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("error".to_owned())),
                CoreTupleTypeElem::Field {
                    name: "state".to_owned(),
                    ty: CoreType::AtomLiteral("ready".to_owned()),
                },
            ]),
            CoreType::Struct {
                name: "State".to_owned(),
                fields: std::sync::Arc::from([CoreStructTypeField {
                    name: "value".to_owned(),
                    ty: CoreType::AtomLiteral("true".to_owned()),
                    is_private: false,
                }]),
            },
        ],
        return_type: Box::new(CoreType::Map(vec![CoreMapTypeField {
            key: "status".to_owned(),
            operator: ":".to_owned(),
            readonly: false,
            value: CoreType::Union(vec![
                CoreType::AtomLiteral("done".to_owned()),
                CoreType::AtomLiteral("Unit".to_owned()),
            ]),
        }])),
    };
    let mut atoms = BTreeSet::new();
    collect_type(&ty, &mut atoms);
    assert_eq!(
        atoms.into_iter().collect::<Vec<_>>(),
        ["done", "error", "ready"]
    );
}

/// Proves expression and pattern inventory reaches branch-local atom identities.
#[test]
fn expression_inventory_collects_branch_patterns_guards_and_bodies() {
    let expr = CoreExpr::Case {
        scrutinee: Box::new(CoreExpr::Atom("pending".to_owned())),
        clauses: vec![CoreCaseClause {
            binding_success: false,
            pattern: CorePattern::Constructor {
                name: "Result".to_owned(),
                constructor_identity: None,
                args: vec![CorePattern::Atom("ready".to_owned())],
            },
            guard: Some(CoreExpr::Atom("true".to_owned())),
            body: CoreExpr::Cast {
                expr: Box::new(CoreExpr::Atom("complete".to_owned())),
                target_type: CoreType::AtomLiteral("complete".to_owned()),
            },
        }],
    };
    let mut atoms = BTreeSet::new();
    collect_expr(&expr, &mut atoms);
    collect_pattern(&CorePattern::Atom("error".to_owned()), &mut atoms);
    assert_eq!(
        atoms.into_iter().collect::<Vec<_>>(),
        ["complete", "error", "pending", "ready"]
    );
}

/// Proves structured Option matching inventories its compact singleton value.
#[test]
fn option_none_pattern_inventories_compiler_synthesized_atom() {
    let mut atoms = BTreeSet::new();
    collect_pattern(
        &CorePattern::Constructor {
            name: "None".to_owned(),
            constructor_identity: Some("std.core.Option.None".to_owned()),
            args: Vec::new(),
        },
        &mut atoms,
    );
    assert_eq!(atoms.into_iter().collect::<Vec<_>>(), ["none"]);
}

/// Proves compiler-synthesized memory storage atoms enter the image inventory.
#[test]
fn memory_layout_intrinsic_inventories_storage_atoms() {
    let expr = CoreExpr::Intrinsic(CoreIntrinsicCall {
        id: CoreIntrinsicId::MemoryLayoutOf(CoreType::Int),
        args: Vec::new(),
        return_type: CoreType::Named("std.core.Memory.Layout".to_string()),
        effects: CoreEffectSet {
            effects: vec!["pure".to_string()],
        },
        span: Span::new(0, 1),
    });
    let mut atoms = BTreeSet::new();
    collect_expr(&expr, &mut atoms);
    assert_eq!(
        atoms.into_iter().collect::<Vec<_>>(),
        ["Inline", "Managed", "Opaque"]
    );
}
