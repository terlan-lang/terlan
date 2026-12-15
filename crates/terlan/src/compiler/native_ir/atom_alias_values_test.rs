use std::collections::HashMap;

use crate::terlan_typeck::CorePattern;

use super::{rewrite, rewrite_pattern, AliasValue};

#[test]
fn forwarding_tuple_constructor_patterns_keep_the_declared_atom_tag() {
    use crate::terlan_typeck::CoreExpr;
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        "module fixture.Messages.\npub type Tag = Atom[\"framed\"].\npub type Frame = {Tag, Int}.\npub constructor Wrap { (value: Int): Frame -> {Tag, value} }.\npub unwrap(frame: Frame): Int -> case frame { Wrap(value) -> value }.\n"
    ).unwrap();
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    let mut core = crate::terlan_typeck::lower_syntax_module_output_to_core(&syntax, &resolved);
    let before = format!(
        "constructors: {:#?}\nfunctions: {:#?}\ntypes: {:#?}",
        core.constructors, core.functions, core.types
    );
    super::lower_atom_alias_values(std::slice::from_mut(&mut core));
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "unwrap")
        .unwrap();
    let Some(CoreExpr::Case { clauses, .. }) = &function.clauses[0].body.core_expr else {
        panic!("case expression");
    };
    assert_eq!(
        clauses[0].pattern,
        CorePattern::Tuple(vec![
            CorePattern::Atom("framed".into()),
            CorePattern::Var("value".into())
        ]),
        "{before}"
    );
}

#[test]
fn bare_type_constructor_pattern_becomes_its_canonical_atom() {
    let mut pattern = CorePattern::Constructor {
        name: "std.binary.Binary.TruncatedPayload".to_string(),
        constructor_identity: Some("std.binary.Binary.TruncatedPayload".to_string()),
        args: Vec::new(),
    };

    rewrite_pattern(
        &mut pattern,
        &HashMap::from([(
            "std.binary.Binary.TruncatedPayload".to_string(),
            AliasValue {
                atom: "truncatedpayload".to_string(),
                tuple_arity: None,
            },
        )]),
        &HashMap::new(),
    );

    assert_eq!(pattern, CorePattern::Atom("truncatedpayload".to_string()));
}

#[test]
fn atom_alias_value_and_pattern_keep_the_same_semantic_identity() {
    let aliases = HashMap::from([
        (
            "None".to_string(),
            AliasValue {
                atom: "none".to_string(),
                tuple_arity: None,
            },
        ),
        (
            "std.core.Option.None".to_string(),
            AliasValue {
                atom: "none".to_string(),
                tuple_arity: None,
            },
        ),
    ]);
    let mut expression = crate::terlan_typeck::CoreExpr::Var("None".to_string());
    let mut pattern = CorePattern::Constructor {
        name: "None".to_string(),
        constructor_identity: Some("std.core.Option.None".to_string()),
        args: Vec::new(),
    };

    rewrite(&mut expression, &aliases, &HashMap::new());
    rewrite_pattern(&mut pattern, &aliases, &HashMap::new());

    assert_eq!(
        expression,
        crate::terlan_typeck::CoreExpr::Atom("none".to_string())
    );
    assert_eq!(pattern, CorePattern::Atom("none".to_string()));
}

#[test]
fn unit_alias_keeps_the_native_unit_sentinel() {
    let aliases = HashMap::from([(
        "Unit".to_string(),
        AliasValue {
            atom: "unit".to_string(),
            tuple_arity: None,
        },
    )]);
    let mut expression = crate::terlan_typeck::CoreExpr::Var("Unit".to_string());

    rewrite(&mut expression, &aliases, &HashMap::new());

    assert_eq!(
        expression,
        crate::terlan_typeck::CoreExpr::Atom("Unit".to_string())
    );
}

#[test]
fn atom_alias_patterns_execute_standalone_and_in_multiple_managed_unions() {
    use crate::compiler::native_ir::{
        emit_native_application_object,
        native_object_test_support::{
            assert_managed_native_object_invocations, NativeObjectInvocation,
        },
        status, NativeModule,
    };
    use crate::{
        terlan_hir::resolve_syntax_module_output,
        terlan_syntax::parse_module_as_syntax_output,
        terlan_typeck::{lower_syntax_module_output_to_core, type_check_syntax_module_output},
    };

    let source = r#"
module atom_union_patterns.
pub type None.
pub type Some[T] = {Atom["some"], value: T}.
pub type Option[T] = None | Some[T].
pub type Missing = Atom["absent"].
pub type Payload = {Atom["payload"], Int}.
pub type Answer = Payload | Missing.
int_option(present: Bool): Option[Int] ->
    if { present -> Some(41); true -> None }.
bool_option(present: Bool): Option[Bool] ->
    if { present -> Some(true); true -> None }.
answer(present: Bool): Answer ->
    if { present -> Payload(7); true -> Missing }.
pub standalone(): Int ->
    let present = case Some(41) { Some(value) -> value + 1; None -> 0 };
    let missing = case None { Some(_value) -> 0; None -> 1 };
    present + missing.
pub managed_int(present: Bool): Int ->
    case int_option(present) { Some(value) -> value; None -> 0 }.
pub managed_bool(present: Bool): Bool ->
    case bool_option(present) { Some(value) -> value; None -> false }.
pub other_union(present: Bool): Int ->
    case answer(present) { Missing -> 0; Payload(value) -> value }.
pub type Conflict.
pub type Invalid.
pub struct Failure { message: String }.
pub type Problem = Missing | Conflict | Invalid | Failure.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Result[T, E] = Ok[T] | Err[E].
classify(value: Result[Int, Problem]): Int -> case value {
    Ok(_) -> 200;
    Err(Missing) -> 404;
    Err(Conflict) -> 409;
    Err(Invalid) -> 422;
    Err(_) -> 503
}.
pub nested_missing(): Int -> classify(Err(Missing)).
pub nested_conflict(): Int -> classify(Err(Conflict)).
pub nested_invalid(): Int -> classify(Err(Invalid)).
pub nested_failure(): Int -> classify(Err(Failure {message: "private"})).
pub nested_success(): Int -> classify(Ok(7)).
"#;
    let syntax = parse_module_as_syntax_output(source).expect("parse atom union patterns");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let modules = NativeModule::lower_application(&[&core]).expect("lower atom union patterns");
    let object = emit_native_application_object("atom-union-patterns", &modules)
        .expect("emit atom union patterns");
    let invocations = [
        ("standalone", vec![], 43),
        ("managed_int", vec![1], 41),
        ("managed_int", vec![0], 0),
        ("managed_bool", vec![1], 1),
        ("managed_bool", vec![0], 0),
        ("other_union", vec![1], 7),
        ("other_union", vec![0], 0),
        ("nested_missing", vec![], 404),
        ("nested_conflict", vec![], 409),
        ("nested_invalid", vec![], 422),
        ("nested_failure", vec![], 503),
        ("nested_success", vec![], 200),
    ]
    .into_iter()
    .map(|(name, arguments, expected)| NativeObjectInvocation {
        export_id: modules
            .iter()
            .flat_map(|module| &module.functions)
            .find(|function| function.name == name)
            .expect("pattern export")
            .export_id,
        arguments,
        expected_status: status::OK,
        expected_result: Some(expected),
    })
    .collect::<Vec<_>>();
    assert_managed_native_object_invocations(
        "atom-union-patterns",
        &modules,
        &object,
        &invocations,
    );
}
