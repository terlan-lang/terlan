use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::{
    parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
};

/// Verifies remote public signatures preserve fully qualified alias returns.
///
/// Inputs:
/// - A provider interface exposing `compare` with a generic contained type
///   and a fully qualified `ordering.Comparison` callback/return type.
/// - A consumer module that calls `option.compare` with `Option[Int]`
///   shapes and compares the result with `Atom["lt"]`.
///
/// Output:
/// - Test passes when the remote call result remains `Comparison` instead
///   of collapsing to the option contained type.
///
/// Transformation:
/// - Builds provider interfaces through the syntax-output interface path,
///   resolves the consumer against those interfaces, and checks that
///   generic argument inference at the interface boundary does not leak the
///   `T` substitution into the declared callback return.
#[test]
fn syntax_output_remote_comparator_signature_preserves_qualified_alias_return_type() {
    let ordering = parse_interface_module_as_syntax_output(
        "\
module ordering.\n\
pub type Comparison = Atom[\"lt\"] | Atom[\"eq\"] | Atom[\"gt\"].\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse ordering fixture: {:?}", err));
    let option = parse_interface_module_as_syntax_output(
        "\
module fixture.option.\n\
pub type Option[T] = Atom[\"none\"] | {Atom[\"some\"], T}.\n\
pub type None = Atom[\"none\"].\n\
pub constructor Some[T] {\n\
    (value: T): Option[T] -> {Atom[\"some\"], value}\n\
}.\n\
pub compare(\n\
    left: Option[A],\n\
    right: Option[A],\n\
    value_compare: (A, A) -> ordering.Comparison\n\
): ordering.Comparison.\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse option interface fixture: {:?}", err));

    let mut interfaces = HashMap::new();
    interfaces.insert(
        ordering.module_name.clone(),
        syntax_module_output_to_interface(&ordering),
    );
    interfaces.insert(
        option.module_name.clone(),
        syntax_module_output_to_interface(&option),
    );

    let consumer = parse_module_as_syntax_output(
        "\
module option_consumer.\n\
import fixture.option.\n\
import fixture.option.{None, Some}.\n\
import ordering.Comparison.\n\
pub compare_int(left: Int, right: Int): Comparison -> Atom[\"lt\"].\n\
pub demo(): Bool ->\n\
    option.compare(None, Some(1), compare_int) == Atom[\"lt\"].\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse consumer fixture: {:?}", err));

    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies constructor summaries resolve imported dependency aliases before
/// overload selection, independently of unrelated loaded interfaces.
#[test]
fn syntax_output_imported_constructor_overloads_resolve_global_option_alias() {
    let provider = parse_module_as_syntax_output(
        r#"
module plan_provider.

import std.core.Option.{Option}.

pub struct Plan {
    value: Option[String],
    fallback: String,
}.

pub constructor Plan {
    (value: Option[String]): Plan ->
        Plan { value: value, fallback: "" };
    (value: Option[String], fallback: String): Plan ->
        Plan { value: value, fallback: fallback }
}.
"#,
    )
    .expect("parse constructor provider fixture");
    let provider_interface_text =
        syntax_module_output_to_interface(&provider).to_terlan_interface_text();
    assert!(
        provider_interface_text.contains("value: std.core.Option[String]"),
        "constructor dependency was not qualified:\n{provider_interface_text}"
    );
    let provider_summary = parse_interface_module_as_syntax_output(&provider_interface_text)
        .expect("reparse constructor provider interface");
    let noise =
        parse_interface_module_as_syntax_output("module unrelated_noise.\npub value(): Int.\n")
            .expect("parse unrelated interface");

    let mut interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&provider);
    interfaces.insert(
        provider_summary.module_name.clone(),
        syntax_module_output_to_interface(&provider_summary),
    );
    interfaces.insert(
        noise.module_name.clone(),
        syntax_module_output_to_interface(&noise),
    );

    let consumer = parse_module_as_syntax_output(
        r#"
module plan_consumer.

import plan_provider.{Plan}.
import std.core.Option.{None}.

pub make(): Plan -> Plan(None).
"#,
    )
    .expect("parse constructor consumer fixture");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported HKT-generic functions preserve explicit type arguments.
///
/// Inputs:
/// - Provider interface exposing `identity[F[_], A]`.
/// - Consumer module with a local `Option[T]` alias calling
///   `hkt_provider.identity[Option, Int](value)`.
///
/// Output:
/// - Test passes when the imported function accepts the explicit constructor
///   and element type arguments at the module boundary.
///
/// Transformation:
/// - Builds provider interfaces through HIR, resolves a consumer against them,
///   and checks that imported function typechecking seeds callable generic
///   parameters before parsing `F[A]`.
#[test]
fn syntax_output_imported_hkt_generic_function_uses_explicit_type_args() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module hkt_provider.\n\
\n\
pub identity[F[_], A](value: F[A]): F[A].\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt provider fixture: {:?}", err));

    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let provider_interface = interfaces
        .get(&provider.module_name)
        .expect("provider interface");
    let identity_signature = provider_interface
        .functions
        .get(&("identity".to_string(), 1))
        .expect("identity signature");
    assert_eq!(identity_signature.generic_params, vec!["F[_]", "A"]);

    let consumer = parse_module_as_syntax_output(
        "\
module hkt_consumer.\n\
\n\
import hkt_provider.{identity}.\n\
\n\
pub type None = Atom[\"none\"].\n\
pub type Some[T] = {Atom[\"some\"], value: T}.\n\
pub type Option[T] = None | Some[T].\n\
\n\
pub demo(value: Option[Int]): Option[Int] ->\n\
    identity[Option, Int](value).\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt consumer fixture: {:?}", err));

    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported HKT function variance accepts matching constructors.
///
/// Inputs:
/// - Provider interface exposing `keep[F[+_], A]`.
/// - Consumer module supplying a covariant local `Box[+T]` constructor.
///
/// Output:
/// - Test passes when the imported call accepts `Box` as the explicit HKT
///   constructor argument.
///
/// Transformation:
/// - Confirms callable generic parameter metadata survives HIR/interface
///   rendering and is available during imported function call checking.
#[test]
fn syntax_output_imported_hkt_generic_function_accepts_covariant_type_arg() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module hkt_variance_provider.\n\
\n\
pub keep[F[+_], A](value: F[A]): F[A].\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt provider fixture: {:?}", err));

    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let provider_interface = interfaces
        .get(&provider.module_name)
        .expect("provider interface");
    let keep_signature = provider_interface
        .functions
        .get(&("keep".to_string(), 1))
        .expect("keep signature");
    assert_eq!(keep_signature.generic_params, vec!["F[+_]", "A"]);

    let consumer = parse_module_as_syntax_output(
        "\
module hkt_variance_consumer_ok.\n\
\n\
import hkt_variance_provider.{keep}.\n\
\n\
pub opaque type Box[+T] = {value: T}.\n\
\n\
pub demo(value: Box[Int]): Box[Int] ->\n\
    keep[Box, Int](value).\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt consumer fixture: {:?}", err));

    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported HKT function variance rejects mismatched constructors.
///
/// Inputs:
/// - Provider interface exposing `keep[F[+_], A]`.
/// - Consumer module supplying invariant local `Cell[T]`.
///
/// Output:
/// - Test passes when the imported call reports the explicit type-argument
///   variance mismatch.
///
/// Transformation:
/// - Locks HKT variance enforcement across module boundaries instead of only
///   local function calls.
#[test]
fn syntax_output_imported_hkt_generic_function_rejects_invariant_type_arg() {
    let provider = parse_interface_module_as_syntax_output(
        "\
module hkt_variance_provider_bad.\n\
\n\
pub keep[F[+_], A](value: F[A]): F[A].\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt provider fixture: {:?}", err));

    let mut interfaces = HashMap::new();
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );
    let provider_interface = interfaces
        .get(&provider.module_name)
        .expect("provider interface");
    let keep_signature = provider_interface
        .functions
        .get(&("keep".to_string(), 1))
        .expect("keep signature");
    assert_eq!(keep_signature.generic_params, vec!["F[+_]", "A"]);

    let consumer = parse_module_as_syntax_output(
        "\
module hkt_variance_consumer_bad.\n\
\n\
import hkt_variance_provider_bad.{keep}.\n\
\n\
pub opaque type Cell[T] = {value: T}.\n\
\n\
pub demo(value: Cell[Int]): Cell[Int] ->\n\
    keep[Cell, Int](value).\n\
",
    )
    .unwrap_or_else(|err| panic!("failed to parse hkt consumer fixture: {:?}", err));

    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("explicit type argument `Cell` for `F[+_]` requires slot 1 to be covariant")),
        "diagnostics: {:?}",
        diagnostics
    );
}
