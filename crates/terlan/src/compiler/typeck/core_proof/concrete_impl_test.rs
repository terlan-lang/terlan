//! Trait-family qualification must preserve proof debt and refresh its evidence.

use super::*;

#[test]
fn trait_dispatch_identity_canonicalizes_only_standard_string_representations() {
    let owner = |ty| {
        CoreTraitMethodIdentity {
            receiver_domain: None,
            has_receiver: false,
            trait_name: "rules.Rule".into(),
            type_args: vec![ty],
            method: "check".into(),
        }
        .dispatch_owner()
    };
    let expected = owner(CoreType::Binary);
    for ty in [
        CoreType::String,
        CoreType::Named("std.core.String".into()),
        CoreType::Named("std.core.String.String".into()),
    ] {
        assert_eq!(owner(ty.clone()), expected);
        assert_eq!(
            owner(CoreType::List(Box::new(ty))),
            owner(CoreType::List(Box::new(CoreType::Binary)))
        );
    }
    assert_ne!(owner(CoreType::Named("app.String".into())), expected);
    assert_ne!(owner(CoreType::AtomLiteral("String".into())), expected);
    assert_ne!(owner(CoreType::Int), expected);
}

fn lower(source: &str) -> CoreModule {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).expect("parse");
    let resolved = crate::terlan_hir::resolve_syntax_module_output(&syntax).module;
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

#[test]
fn concrete_trait_receiver_keeps_the_contract_order_for_inferred_parameters() {
    let core = lower(
        r#"
module receiver_fold.
pub struct Key { id: Int }.
pub struct Bag[V] { key: Key, value: V }.
pub trait Fold[C[_]] {
    (values: C[Item]) fold[Item, Acc](initial: Acc, combine: (Acc, Key, Item) -> Acc): Acc.
}.
pub impl Fold for Bag {
    (values: Bag[Item]) fold[Acc](initial: Acc, combine: (Acc, Key, Item) -> Acc): Acc ->
        combine(initial, values.key, values.value).
}.
"#,
    );
    let method = core
        .functions
        .iter()
        .find(|f| f.trait_method.is_some())
        .unwrap();
    assert_eq!(method.generic_params, ["Item", "Acc"]);
}

#[test]
fn inherited_method_parameters_include_implicit_callback_outputs() {
    let core = lower(
        r#"
module receiver_map.
pub trait Transform[C[_]] {
    (values: C[Item]) map[Output](f: (Item) -> Output): C[Output].
}.
pub trait Derived[C[_]] extends Transform[C] { (values: C[Item]) size(): Int. }.
pub impl Derived for List {
    (values: List[Item]) size(): Int -> 0.
    (values: List[Item]) map(f: (Item) -> Output): List[Output] -> [].
}.
"#,
    );
    let method = core
        .functions
        .iter()
        .find(|f| f.name.ends_with("_map"))
        .unwrap();

    assert_eq!(method.generic_params, ["Item", "Output"]);
}

#[test]
fn concrete_receiver_impl_preserves_method_generics_and_bounds() {
    let core = lower(
        r#"
module receiver_generics.
pub type Host.
pub trait Inspect[Filter] { (filter: Filter) inspect(): Bool. }.
pub trait Configure[Receiver] {
    (receiver: Receiver) configure[Filter: Inspect[Filter]](filter: Filter): Bool.
}.
pub impl Configure for Host {
    (receiver: Host) configure[Filter: Inspect[Filter]](filter: Filter): Bool -> filter.inspect().
}.
"#,
    );
    let method = core
        .functions
        .iter()
        .find(|function| function.trait_method.is_some())
        .unwrap();
    assert_eq!(method.generic_params, ["Filter"]);
    assert_eq!(
        method.generic_bounds,
        [core_type_from_text("Inspect[Filter]").unwrap()]
    );
    let restored: CoreModule = serde_json::from_slice(&serde_json::to_vec(&core).unwrap()).unwrap();
    let restored = restored
        .functions
        .iter()
        .find(|function| function.name == method.name)
        .unwrap();
    assert_eq!(restored.generic_params, method.generic_params);
    assert_eq!(restored.generic_bounds, method.generic_bounds);
}

#[test]
fn generic_trait_qualification_preserves_proof_model_requirement() {
    let core = lower(
        "module generic_dispatch. pub trait Eq[A] { equal(left: A, right: A): Bool. }. pub compare[A: Eq[A]](left: A, right: A): Bool -> Eq.equal(left, right).",
    );
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "compare")
        .unwrap();
    let summary = &function.clauses[0].body;
    assert!(
        matches!(&summary.core_expr, Some(CoreExpr::Call { function, .. }) if function == "generic_dispatch.Eq.equal")
    );
    assert_eq!(
        summary.proof_coverage,
        CoreProofCoverage::ProofModelRequired
    );
    assert_eq!(
        summary.checked_preservation_evidence,
        summary
            .core_expr
            .as_ref()
            .and_then(core_expr_checked_preservation_evidence)
    );
}

#[test]
fn concrete_trait_rewrite_refreshes_preservation_target() {
    let core = lower(
        "module concrete_dispatch. pub trait Eq[A] { equal(left: A, right: A): Bool. }. impl Eq[Int] for Int { equal(left: Int, right: Int): Bool -> left == right. }. pub compare(left: Int, right: Int): Bool -> Eq[Int].equal(left, right).",
    );
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "compare")
        .unwrap();
    let summary = &function.clauses[0].body;
    assert!(matches!(&summary.core_expr, Some(CoreExpr::Call { .. })));
    assert_eq!(
        summary.checked_preservation_evidence,
        summary
            .core_expr
            .as_ref()
            .and_then(core_expr_checked_preservation_evidence)
    );
}

/// A function generic remains the selected trait argument beside a namesake type.
#[test]
fn concrete_trait_rewrite_preserves_function_generic_binder() {
    let core = lower(
        "module binder_collision. pub opaque type State. pub trait Identity[T] { identity(value: T): T. }. pub apply[State: Identity[State]](value: State): State -> Identity[State].identity(value).",
    );
    let function = core
        .functions
        .iter()
        .find(|function| function.name == "apply")
        .expect("generic apply function");
    let call = function.clauses[0]
        .body
        .core_expr
        .as_ref()
        .expect("checked trait call");
    assert!(
        matches!(call, CoreExpr::Call { function, .. } if function == "binder_collision.Identity[Named(State)].identity"),
        "{call:?}"
    );
}

/// Same-name implementation methods retain distinct identities and exact spans.
#[test]
fn concrete_trait_sources_survive_core_serialization() {
    let source = "module provenance. pub trait Value[T] { value(input: T): Int. }. impl Value[Int] for Int { value(input: Int): Int -> input. }. impl Value[Bool] for Bool { value(input: Bool): Int -> if { input -> 1; true -> 0 }. }.";
    let core = lower(source);
    let restored: CoreModule =
        serde_json::from_slice(&serde_json::to_vec(&core).expect("serialize CoreIR provenance"))
            .expect("restore CoreIR provenance");
    let mut identities = Vec::new();
    for function in restored
        .functions
        .iter()
        .filter(|function| function.trait_method.is_some())
    {
        let origin = function.source.as_ref().expect("implementation source");
        let span = origin.declaration_span.expect("parser-owned method span");
        let declaration = &source[span.start..span.end];
        assert!(declaration.starts_with("value(input:"), "{declaration}");
        assert!(
            declaration.contains(&function.params[0].ty),
            "{declaration}"
        );
        assert_eq!(origin.module, "provenance");
        assert_eq!(origin.arity, 1);
        identities.push(origin.function.clone());
    }
    identities.sort();
    assert_eq!(
        identities,
        [
            "provenance.Value[Bool].value",
            "provenance.Value[Int].value"
        ]
    );
}

/// A same-named module and trait share the public nominal identity.
#[test]
fn same_named_trait_implementation_uses_public_type_path() {
    let core = lower(
        "module collections.Enumerable. pub trait Enumerable[C[_]] { (values: C[T]) filter[T](predicate: (T) -> Bool): C[T]. }. pub impl Enumerable for List { (values: List[T]) filter(predicate: (T) -> Bool): List[T] -> values. }.",
    );
    let identity = core
        .functions
        .iter()
        .find_map(|function| function.trait_method.as_ref())
        .expect("concrete trait identity");
    assert_eq!(identity.trait_name, "collections.Enumerable");
    assert_eq!(
        identity.dispatch_owner(),
        "collections.Enumerable[Named(List)]"
    );
}

/// A same-named module and nominal type retain one trait-argument identity.
#[test]
fn same_named_trait_argument_uses_public_type_path() {
    let core = lower(
        "module app.Model. pub struct Model {}. pub trait Validate[T] { (value: T) validate(): Bool. }. pub impl Validate for Model { (_value: Model) validate(): Bool -> true. }.",
    );
    let identity = core
        .functions
        .iter()
        .find_map(|function| function.trait_method.as_ref())
        .expect("concrete trait identity");
    assert_eq!(identity.trait_name, "app.Model.Validate");
    assert_eq!(identity.type_args, [CoreType::Named("app.Model".into())]);
}
