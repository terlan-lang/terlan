use super::*;
use crate::terlan_hir::{
    resolve_syntax_module_output_with_interfaces, syntax_module_output_to_interface,
};

fn checked_core(source: &str, providers: &[&str]) -> CoreModule {
    let module = parse_module_as_syntax_output(source).unwrap();
    let mut interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&module);
    for provider in providers {
        let parsed = parse_module_as_syntax_output(provider).unwrap();
        let interface = syntax_module_output_to_interface(&parsed);
        let (name, interface) =
            crate::terlan_hir::parse_interface_text(&interface.to_terlan_interface_text()).unwrap();
        interfaces.insert(name, interface);
    }
    let resolved = resolve_syntax_module_output_with_interfaces(&module, &interfaces).module;
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let (diagnostics, calls) = crate::terlan_typeck::checked_receiver_calls::capture(|| {
        type_check_syntax_module_output(&module, &resolved)
    });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    calls.lower(|| lower_syntax_module_output_to_core(&module, &resolved))
}

fn body(core: &CoreModule, name: &str) -> CoreExpr {
    core.functions
        .iter()
        .find(|f| f.name == name)
        .unwrap()
        .clauses[0]
        .body
        .core_expr
        .clone()
        .unwrap()
}

#[test]
fn aliased_scalar_and_struct_receivers_keep_the_original_callable_identity() {
    let core = checked_core(
        r#"module alias.Consumer.
import alias.Provider.{Mode, Box, name as label, value as contents}.
pub scalar(): String -> Mode.FIRST.label().
pub record(): Int -> Box(value = 7).contents().
"#,
        &[r#"module alias.Provider.
pub type Mode: Int = FIRST = 1 | SECOND = 2.
pub struct Box { value: Int }.
pub (mode: Mode) name(): String -> "mode".
pub (box: Box) value(): Int -> box.value.
"#],
    );
    for (name, expected) in [("scalar", "name"), ("record", "value")] {
        let CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } = body(&core, name)
        else {
            panic!("lost selected provider")
        };
        assert_eq!(module, "alias.Provider");
        assert_eq!(function, expected);
        assert_eq!(args.len(), 1);
    }
}

#[test]
fn equivalent_receiver_aliases_prefer_direct_providers_in_stable_order() {
    let providers = [
        "module alias.Base.\npub opaque type Base.\npub (value: Base) snapshot(): Bool.\n",
        "module alias.Desktop.\nimport alias.Base.\npub type Desktop = Base.\npub (value: Desktop) snapshot(): Bool.\n",
        "module alias.Mobile.\nimport alias.Base.\npub type Mobile = Base.\npub (value: Mobile) snapshot(): Bool.\n",
    ];
    for (imports, expected) in [
        ("Mobile", "alias.Mobile"),
        ("Mobile, Desktop", "alias.Desktop"),
        ("Desktop, Mobile", "alias.Desktop"),
    ] {
        let core = checked_core(
            &format!(
                "module alias.Consumer.\nimport alias.{{{imports}}}.\npub read(value: Mobile): Bool -> value.snapshot().\n"
            ),
            &providers,
        );
        let CoreExpr::RemoteCall {
            module, function, ..
        } = body(&core, "read")
        else {
            panic!("lost snapshot provider")
        };
        assert_eq!(module, expected);
        assert_eq!(function, "snapshot");
    }
}

#[test]
fn same_named_import_aliases_select_by_receiver_type() {
    let core = checked_core(
        r#"module alias.Consumer.
import alias.Left.{Left, name as label}.
import alias.Right.{Right, name as label}.
pub left(value: Left): String -> value.label().
pub right(value: Right): String -> value.label().
"#,
        &[
            r#"module alias.Left.
pub struct Left { value: Int }.
pub (value: Left) name(): String -> "left".
"#,
            r#"module alias.Right.
pub struct Right { value: Int }.
pub (value: Right) name(): String -> "right".
"#,
        ],
    );
    for (name, expected) in [("left", "alias.Left"), ("right", "alias.Right")] {
        let CoreExpr::RemoteCall {
            module, function, ..
        } = body(&core, name)
        else {
            panic!("lost selected provider")
        };
        assert_eq!(module, expected);
        assert_eq!(function, "name");
    }
}

#[test]
fn receiver_alias_keeps_generic_return_relationships() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module alias.Consumer.
import alias.Provider.{Box, value as contents}.
pub get(box: Box[Int]): Int -> box.contents().
"#,
        r#"module alias.Provider.
pub struct Box[T] { value: T }.
pub (box: Box[T]) value(): T -> box.value.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn primitive_receiver_alias_lowers_as_an_intrinsic() {
    let core = checked_core(
        r#"module alias.Consumer.
import std.core.String.{length as size}.
pub count(value: String): Int -> value.size().
"#,
        &[],
    );
    assert!(
        matches!(body(&core, "count"), CoreExpr::Intrinsic(_)),
        "{:?}",
        body(&core, "count")
    );
}

#[test]
fn mutable_receiver_alias_keeps_rebinding_and_provider_identity() {
    let core = checked_core(
        r#"module alias.Consumer.
import alias.Provider.{Box, change as update}.
pub change(box: Box): Unit -> box.update().
"#,
        &[r#"module alias.Provider.
pub struct Box { value: Int }.
pub (mut box: Box) change(): Unit -> box.
"#],
    );
    let CoreExpr::MutableReceiverCall {
        target: Some(target),
        ..
    } = body(&core, "change")
    else {
        panic!("lost mutable receiver")
    };
    assert_eq!(target.module, "alias.Provider");
    assert_eq!(target.function, "change");
}

#[test]
fn receiver_alias_does_not_make_an_unrelated_receiver_valid() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module alias.Consumer.
import alias.Provider.{name as label}.
pub invalid(): String -> 7.label().
"#,
        r#"module alias.Provider.
pub struct Box { value: Int }.
pub (box: Box) name(): String -> "box".
"#,
    );
    assert!(!diagnostics.is_empty());
}

#[test]
fn named_receiver_arguments_keep_provider_defaults_in_skipped_slots() {
    let core = checked_core(
        r#"module alias.Consumer.
import alias.Provider.{Box, configure as set}.
pub skipped(value: Box): Int -> value.set(1, last = 9).
pub trailing(value: Box): Int -> value.set(1, third = 7).
pub reordered(value: Box): Int -> value.set(last = 9, first = 1).
"#,
        &[r#"module alias.Provider.
pub struct Box { value: Int }.
pub (value: Box) configure(first: Int, second: Int = 2, third: Int = 3, last: Int = 4): Int ->
    first + second + third + last.
"#],
    );
    for (name, expected) in [("skipped", vec![1, 2, 3, 9]), ("trailing", vec![1, 2, 7])] {
        let CoreExpr::RemoteCall {
            module,
            function,
            args,
            ..
        } = body(&core, name)
        else {
            panic!("missing selected receiver call");
        };
        assert_eq!(module, "alias.Provider");
        assert_eq!(function, "configure");
        assert_eq!(args[0], CoreExpr::Var("value".into()));
        assert_eq!(
            &args[1..],
            expected.into_iter().map(CoreExpr::Int).collect::<Vec<_>>()
        );
    }
    let CoreExpr::Let { bindings, body } = body(&core, "reordered") else {
        panic!("reordered arguments must evaluate in source order");
    };
    assert_eq!(bindings.len(), 3);
    assert_eq!(bindings[1].value, CoreExpr::Int(9));
    assert_eq!(bindings[2].value, CoreExpr::Int(1));
    let CoreExpr::RemoteCall { args, .. } = *body else {
        panic!("missing receiver call")
    };
    assert_eq!(&args[2..4], &[CoreExpr::Int(2), CoreExpr::Int(3)]);
    for (slot, source) in [(0, 0), (1, 2), (4, 1)] {
        let CorePattern::Var(name) = &bindings[source].pattern else {
            panic!("missing binding")
        };
        assert_eq!(args[slot], CoreExpr::Var(name.clone()));
    }
}

#[test]
fn purity_probe_cannot_replace_the_provider_of_a_case_bound_receiver() {
    // The local method is tried first when the list head is still unknown.
    // Only the case arm has the actual binding for item.
    let core = checked_core(
        r#"module probe.Consumer.
import std.collections.List.{List}.
import std.core.Int.
import probe.Right.{Right}.
struct Left { value: Int }.
(entry: Left) amount_of(): Int -> entry.value.
pub first(items: List[Right]): Int ->
    case items {
        [] -> 0;
        [item | _] -> item.amount_of().abs()
    }.
"#,
        &[r#"module probe.Right.
pub struct Right { amount: Int }.
pub (entry: Right) amount_of(): Int -> entry.amount.
"#],
    );
    let lowered = body(&core, "first").contract_text();
    assert!(
        lowered.contains("RemoteCall(probe.Right:amount_of;Var(item))"),
        "{lowered}"
    );
    assert!(!lowered.contains("__receiver__"), "{lowered}");
}
