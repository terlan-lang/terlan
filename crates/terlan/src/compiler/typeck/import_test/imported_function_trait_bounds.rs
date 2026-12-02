use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};
use crate::terlan_syntax::{
    parse_interface_module_as_syntax_output, parse_module_as_syntax_output,
};

/// An imported generic function carries its trait evidence transitively.
#[test]
fn selected_imported_function_finds_separate_provider_conformance() {
    let contract = parse_module_as_syntax_output(
        r#"
module fixture.Contract.

pub trait Score[T] {
    score(value: T): Int.
}.

pub score_with[T](value: T)[Score[T]]: Int ->
    Score.score(value).
"#,
    )
    .expect("contract fixture");
    let provider = parse_module_as_syntax_output(
        r#"
module fixture.Provider.

import type fixture.Contract.{Score}.

pub struct Value implements Score[Value] {
    amount: Int,
}.

pub constructor Value {
    (amount: Int): Value -> Value {amount: amount}
}.

pub (value: Value) score(): Int -> value.amount.
"#,
    )
    .expect("provider fixture");

    let mut interfaces = HashMap::new();
    interfaces.insert(
        contract.module_name.clone(),
        syntax_module_output_to_interface(&contract),
    );
    interfaces.insert(
        provider.module_name.clone(),
        syntax_module_output_to_interface(&provider),
    );

    let consumer = parse_module_as_syntax_output(
        r#"
module fixture.Consumer.

import fixture.Contract.{score_with}.
import fixture.Provider.{Value}.

pub sample(): Int -> score_with(Value(7)) + score_with(Value(8)).
"#,
    )
    .expect("consumer fixture");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

/// A same-leaf trait from another provider cannot satisfy the bound.
#[test]
fn selected_imported_function_rejects_unrelated_provider_conformance() {
    let contract = parse_module_as_syntax_output(
        r#"
module fixture.Contract.

pub trait Score[T] {
    score(value: T): Int.
}.

pub score_with[T](value: T)[Score[T]]: Int ->
    Score.score(value).
"#,
    )
    .expect("contract fixture");
    let unrelated = parse_module_as_syntax_output(
        r#"
module fixture.Unrelated.

pub trait Score[T] {
    score(value: T): Int.
}.

pub struct Value implements Score[Value] {
    amount: Int,
}.

pub constructor Value {
    (amount: Int): Value -> Value {amount: amount}
}.

pub (value: Value) score(): Int -> value.amount.
"#,
    )
    .expect("unrelated fixture");

    let mut interfaces = HashMap::new();
    interfaces.insert(
        contract.module_name.clone(),
        syntax_module_output_to_interface(&contract),
    );
    interfaces.insert(
        unrelated.module_name.clone(),
        syntax_module_output_to_interface(&unrelated),
    );

    let consumer = parse_module_as_syntax_output(
        r#"
module fixture.Consumer.

import fixture.Contract.{score_with}.
import fixture.Unrelated.{Value}.

pub sample(): Int -> score_with(Value(7)).
"#,
    )
    .expect("consumer fixture");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("expected trait bound")),
        "expected a canonical trait-bound diagnostic, found: {diagnostics:?}"
    );
}

/// A selected imported function retains declaration-order generic arguments
/// and can refine output-only parameters from a provider implementation.
#[test]
fn imported_generic_provider_refines_result_in_declaration_order() {
    let contract = parse_module_as_syntax_output(
        r#"
module fixture.Lookup.

import type std.core.Result.{Result}.

pub trait Lookup[Provider, Value, Failure] {
    lookup(provider: Provider): Result[Value, Failure].
}.
"#,
    )
    .expect("lookup contract fixture");
    let provider = parse_module_as_syntax_output(
        r#"
module fixture.Provider.

import std.core.Result.{Ok}.
import fixture.Lookup.

import type std.core.Result.{Result}.
import type fixture.Lookup.{Lookup}.

pub type LookupFailure: Int = REJECTED = 0.

pub struct Provider[Value] implements Lookup[Provider[Value], Value, LookupFailure] {
    stored: Value,
}.

pub constructor Provider[Value] {
    (value: Value): Provider[Value] -> Provider {stored: value}
}.

pub (provider: Provider[Value]) lookup(): Result[Value, LookupFailure] ->
    Ok(provider.stored).
"#,
    )
    .expect("generic provider fixture");
    let consumer_contract = parse_module_as_syntax_output(
        r#"
module fixture.ConsumerContract.

import fixture.Lookup.

import type std.core.Result.{Result}.
import type fixture.Lookup.{Lookup}.

pub resolve[Provider, Value, Failure](
    provider: Provider,
)[Lookup[Provider, Value, Failure]]: Result[Value, Failure] ->
    Lookup.lookup(provider).
"#,
    )
    .expect("consumer contract fixture");

    let mut interfaces = HashMap::new();
    let result = parse_interface_module_as_syntax_output(include_str!(
        "../../../../../../std/summaries/std.core.Result.typi"
    ))
    .expect("standard Result interface");
    interfaces.insert(
        result.module_name.clone(),
        syntax_module_output_to_interface(&result),
    );
    for module in [&contract, &provider, &consumer_contract] {
        interfaces.insert(
            module.module_name.clone(),
            syntax_module_output_to_interface(module),
        );
    }

    let consumer = parse_module_as_syntax_output(
        r#"
module fixture.Consumer.

import fixture.ConsumerContract.{resolve}.
import fixture.Provider.

import type std.core.Result.{Result}.
import type fixture.Provider.{LookupFailure, Provider}.

pub inferred(): Result[Int, LookupFailure] ->
    resolve(Provider(42)).

pub explicit(): Result[Int, LookupFailure] ->
    resolve[Provider[Int], Int, LookupFailure](Provider(42)).
"#,
    )
    .expect("generic consumer fixture");
    let resolved = resolve_syntax_module_output_with_interfaces(&consumer, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&consumer, &resolved);

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}
