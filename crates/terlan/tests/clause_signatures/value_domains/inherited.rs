//! Inherited owner substitution across exported contracts and applied receivers.
use super::{caller_type, run_with_modules};

const CONTRACT: &str = r#"import std.core.Option.{Option, Some}.
import std.core.Result.{Result, Ok}.
module provider.Contract.
pub trait Pick[Owner] {
    (value: Owner) select(other: Owner): Owner.
    (value: Owner) nested(other: Owner): Result[Option[Owner], Bool] ->
        Ok(Some(value.select(other))).
    (value: Owner) retain[T](item: T): T -> item.
}.
"#;

const DERIVED: &str = r#"import provider.Contract.{Pick}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
module provider.Derived.
pub trait Last[Receiver] extends Pick[Receiver] {}.
pub forward[P: Last](left: P, right: P): P -> left.select(right).
pub enclosed[P: Last](left: P, right: P): Result[Option[P], Bool] -> left.nested(right).
pub remember[P: Last, U](owner: P, item: U): U -> owner.retain(item).
"#;

const CARRIER: &str = r#"import provider.Derived.{Last}.
module provider.Carrier.
pub struct Parcel[T] { item: T }.
pub constructor Parcel[T] { (item: T): Parcel[T] -> Parcel { item: item } }.
pub impl Last for Parcel[T] {
    (_value: Parcel[T]) select(other: Parcel[T]): Parcel[T] -> other.
}.
"#;

fn inherited(call: &str) {
    check(CARRIER, call);
}

fn check(carrier: &str, call: &str) {
    run_with_modules(
        &[
            ("Contract", CONTRACT),
            ("Derived", DERIVED),
            ("Carrier", carrier),
        ],
        r#"import provider.Contract.{Pick}.
import provider.Derived.{Last as Choose, forward, enclosed, remember}.
import provider.Carrier.{Parcel}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
import std.vm.{Bytes, BitString}.
bound[P: Choose](left: P, right: P): P -> left.select(right).
original[P: Pick](left: P, right: P): Result[Option[P], Bool] -> left.nested(right).
"#,
        |i| {
            let call = call.replace('$', caller_type(i));
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Parcel(if {{flag -> b; _ -> a}});
    let right = Parcel(chosen);
    let observed = {call};
    Domains.scalar{i}(observed) and observed == chosen"#
            )
        },
    );
}

#[test]
fn direct_calls_return_the_applied_owner() {
    inherited("left.select(right).item");
}

#[test]
fn aliased_bounds_return_the_applied_owner() {
    inherited("bound(left, right).item");
}

#[test]
fn exported_bounds_return_the_applied_owner() {
    inherited("forward(left, right).item");
}

#[test]
fn defaults_return_nested_owners() {
    inherited("case enclosed(left, right) { Ok(Some(parcel)) -> parcel.item; _ -> left.item }");
}

#[test]
fn default_method_binders_remain_independent() {
    inherited("remember(left, chosen)");
}

#[test]
fn method_binders_can_also_match_the_owner() {
    inherited("remember(left, right).item");
}

#[test]
fn explicit_exported_owner_arguments_preserve_payloads() {
    inherited("forward[Parcel[$]](left, right).item");
}

#[test]
fn forwarding_retains_an_unrelated_method_argument() {
    inherited("remember(Parcel(42), chosen)");
}

#[test]
fn parent_implementation_cannot_replace_the_inherited_witness() {
    let carrier = competing_implementations();
    // No explicit call to select may keep the child implementation alive.
    check(
        &carrier,
        "case enclosed(left, right) { Ok(Some(parcel)) -> parcel.item; _ -> left.item }",
    );
}

#[test]
fn local_defaults_separate_owner_and_method_binders() {
    super::run_domains(
        r#"pub trait Carry[Owner] {
    (value: Owner) retain[T](item: T): T -> item.
}.
pub struct Carrier[T] { item: T }.
pub impl Carry for Carrier[T] {}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Carrier {{item: chosen}};
    let wrapped = left.retain(left);
    Domains.scalar{i}(wrapped.item) and wrapped.item == chosen"#
            )
        },
    );
}

#[test]
fn independent_binders_avoid_existing_owner_names() {
    super::run_domains(
        r#"pub trait Carry[Owner] {
    (value: Owner) retain[T](item: T): T -> item.
}.
pub struct Carrier[T, MethodT] { flag: T, item: MethodT }.
pub impl Carry for Carrier[T, MethodT] {}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Carrier {{flag: flag, item: chosen}};
    let wrapped = left.retain(left);
    Domains.scalar{i}(wrapped.item) and wrapped.item == chosen and wrapped.flag == flag"#
            )
        },
    );
}

#[test]
fn unrelated_receivers_with_matching_fields_cannot_borrow_a_conformance() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    for (name, body) in [
        ("Contract", CONTRACT),
        ("Derived", DERIVED),
        ("Carrier", CARRIER),
    ] {
        super::fs::write(root.join(format!("src/provider/{name}.terl")), body).unwrap();
    }
    let mut source = String::from(
        r#"import provider.Domains.
import provider.Derived.{Last, forward}.
import provider.Carrier.{Parcel}.
import std.core.Unit.
pub struct Foreign[T] { item: T }.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "wrong{i}(): Bool -> let value = Foreign {{ item: Domains.left{i}() }}; let _bad = forward(value, value); true.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    for i in 0..super::DOMAINS.len() {
        assert!(errors.contains(&format!("wrong{i}()")), "{errors}");
    }
    assert_eq!(
        errors.matches("expected trait bound").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn direct_inherited_defaults_return_nested_owners() {
    inherited("case left.nested(right) { Ok(Some(parcel)) -> parcel.item; _ -> left.item }");
}

#[test]
fn direct_inherited_defaults_accept_an_explicit_method_binder() {
    inherited("left.retain[Parcel[$]](right).item");
}

#[test]
fn explicit_overrides_replace_inherited_default_bodies() {
    let carrier = format!(
        "import std.core.Option.{{Option, Some}}.\nimport std.core.Result.{{Result, Ok}}.\n{}",
        CARRIER.replace(
            "-> other.",
            "-> other.\n    (value: Parcel[T]) nested(_other: Parcel[T]): Result[Option[Parcel[T]], Bool] -> Ok(Some(value)).",
        )
    );
    check(
        &carrier,
        "case enclosed(right, left) { Ok(Some(parcel)) -> parcel.item; _ -> left.item }",
    );
}

fn competing_implementations() -> String {
    format!(
        r#"import provider.Contract.{{Pick}}.
{CARRIER}
pub impl Pick for Parcel[T] {{
    (value: Parcel[T]) select(_other: Parcel[T]): Parcel[T] -> value.
}}.
"#
    )
}

#[test]
fn parent_and_child_default_specializations_are_distinct() {
    check(
        &competing_implementations(),
        "case {original(left, right), enclosed(left, right)} {
            {Ok(Some(first)), Ok(Some(second))} ->
                if { first.item == left.item -> second.item; _ -> left.item };
            _ -> left.item
        }",
    );
}

#[test]
fn child_and_parent_default_specializations_are_distinct() {
    check(
        &competing_implementations(),
        "case {enclosed(left, right), original(left, right)} {
            {Ok(Some(first)), Ok(Some(second))} ->
                if { second.item == left.item -> first.item; _ -> left.item };
            _ -> left.item
        }",
    );
}

#[test]
fn edits_to_defaults_layouts_and_conformances_invalidate_saved_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let provider = root.join("src/provider");
    let contract = provider.join("Contract.terl");
    let carrier = provider.join("Carrier.terl");
    super::fs::write(&contract, CONTRACT).unwrap();
    super::fs::write(provider.join("Derived.terl"), DERIVED).unwrap();
    let model = r#"import provider.Derived.{Last}.
module provider.Carrier.
pub struct Parcel[T] { side: Bool, item: T }.
pub pack[T](side: Bool, item: T): Parcel[T] -> Parcel {side: side, item: item}.
"#;
    let implementation = r#"pub impl Last for Parcel[T] {
    (_value: Parcel[T]) select(other: Parcel[T]): Parcel[T] -> other.
}.
"#;
    super::fs::write(&carrier, format!("{model}{implementation}")).unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import provider.Carrier.{pack}.
import provider.Derived.{enclosed}.
import std.core.Unit.
import std.core.Option.{Some}.
import std.core.Result.{Ok}.
import std.io.Console.{println}.
"#,
    );
    let mut checks = String::new();
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            r#"check{i}(flag: Bool): Unit ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let left = pack(false, if {{flag -> a; _ -> b}});
    let right = pack(true, if {{flag -> b; _ -> a}});
    case enclosed(left, right) {{
        Ok(Some(p)) ->
            let _typed = assert(Domains.scalar{i}(p.item));
            let _checked = assert(p.item == (if {{p.side -> right.item; _ -> left.item}}));
            println(if {{p.side -> "right"; _ -> "left"}});
        _ -> println("missing")
    }}.
"#
        ));
        checks.push_str(&format!("check{i}(true); check{i}(false);\n"));
    }
    super::fs::write(root.join("Edit.terls"), source + &checks + "Unit.\n").unwrap();
    let verify = |expected: &str| {
        let output = super::run(root, &["run", "Edit.terls"], true);
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            vec![expected; 2 * super::DOMAINS.len()]
        );
    };
    verify("right");
    // The exported signatures stay identical when the default changes.
    super::fs::write(
        &contract,
        CONTRACT.replace("value.select(other)", "other.select(value)"),
    )
    .unwrap();
    verify("left");
    let reordered = model.replace("side: Bool, item: T }", "item: T, side: Bool }");
    super::fs::write(&carrier, format!("{reordered}{implementation}")).unwrap();
    verify("left");
    super::fs::write(&carrier, &reordered).unwrap();
    let errors = super::run(root, &["check", "Edit.terls"], false);
    assert_eq!(
        errors.matches("expected trait bound").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
    super::fs::write(&carrier, format!("{reordered}{implementation}")).unwrap();
    super::fs::write(&contract, CONTRACT).unwrap();
    verify("right");
}

#[test]
fn direct_calls_use_the_declaring_trait_when_both_are_implemented() {
    check(&competing_implementations(), "right.select(left).item");
}

#[test]
fn imported_functor_and_monad_share_the_direct_map_contract() {
    super::run_domains(
        r#"import std.core.Functional.{Functor, Apply, Monad}.
import std.core.Option.{Option, Some, None}.
label[T](item: T): {Bool, T} -> {true, item}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let mapped = List(chosen).map(label);
    case mapped.first() {{
        Some({{ok, item}}) -> ok and Domains.scalar{i}(item) and item == chosen;
        None -> false
    }}"#
            )
        },
    );
}

#[test]
fn imported_applicative_and_monad_share_the_direct_apply_contract() {
    super::run_domains(
        r#"import std.core.Functional.{Apply, Monad}.
import std.core.Option.{Option, Some, None}.
lift[T](_item: T): Option[(T) -> T] -> Some((v: T) -> v).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let mapped = lift(chosen).apply(Some(chosen));
    case mapped {{
        Some(item) -> Domains.scalar{i}(item) and item == chosen;
        None -> false
    }}"#
            )
        },
    );
}

#[test]
fn unrelated_method_declarations_cannot_hide_inherited_ambiguity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    for (name, body) in [
        ("Contract", CONTRACT),
        ("Derived", DERIVED),
        ("Carrier", CARRIER),
    ] {
        super::fs::write(root.join(format!("src/provider/{name}.terl")), body).unwrap();
    }
    let mut source = String::from(
        r#"import provider.Domains.
import provider.Derived.{Last}.
import provider.Carrier.{Parcel}.
import std.core.Unit.
pub trait Another[Owner] {
    (value: Owner) select(other: Owner): Owner.
}.
pub impl Another for Parcel[T] {
    (value: Parcel[T]) select(_other: Parcel[T]): Parcel[T] -> value.
}.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "ambiguous{i}(): Bool -> let value = Parcel(Domains.left{i}()); let _bad = value.select(value); true.\n"
        ));
    }
    super::fs::write(root.join("Ambiguous.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Ambiguous.terls"], false);
    assert_eq!(
        errors
            .matches("ambiguous trait receiver method `select`")
            .count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

// The two providers deliberately disagree. Renaming an import or swapping
// bound order must never choose a body for an ambiguous method call.
fn pick_provider(module: &str, returned: &str) -> String {
    format!(
        r#"module provider.{module}.
pub trait Pick[Owner] {{
    (value: Owner) select[T](other: Owner, _item: T): Owner -> {returned}.
}}.
pub forward[P: Pick, T](left: P, right: P, item: T): P -> left.select(right, item).
"#
    )
}

#[test]
fn bound_dispatch_preserves_same_named_provider_defaults() {
    run_with_modules(
        &[
            ("First", &pick_provider("First", "value")),
            ("Second", &pick_provider("Second", "other")),
            (
                "Both",
                r#"import provider.First.{Pick as Earlier}.
import provider.Second.{Pick as Later}.
module provider.Both.
pub struct Parcel[V] { side: Bool, item: V }.
pub pack[V](side: Bool, item: V): Parcel[V] -> Parcel {side: side, item: item}.
pub impl Earlier for Parcel[V] {}.
pub impl Later for Parcel[V] {}.
"#,
            ),
        ],
        r#"import provider.{First, Second}.
import provider.Both.{Parcel, pack}.
"#,
        |i| {
            format!(
                r#"let left = pack(false, a);
    let right = pack(true, b);
    let x = First.forward(left, right, if {{flag -> a; _ -> b}});
    let y = Second.forward(left, right, if {{flag -> b; _ -> a}});
    not x.side and y.side and x.item == a and y.item == b
        and Domains.scalar{i}(x.item) and Domains.scalar{i}(y.item)"#
            )
        },
    );
}

#[test]
fn bound_dispatch_rejects_competing_providers_independently_of_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    for (name, body) in [("First", "value"), ("Second", "other")] {
        super::fs::write(
            root.join(format!("src/provider/{name}.terl")),
            pick_provider(name, body),
        )
        .unwrap();
    }
    for (first, second) in [("Earlier", "Later"), ("ZFirst", "ASecond")] {
        let mut source = format!(
            r#"import provider.Domains.
import provider.First.{{Pick as {first}}}.
import provider.Second.{{Pick as {second}}}.
import std.core.Unit.
"#
        );
        for i in 0..super::DOMAINS.len() {
            let bounds = if i % 2 == 0 {
                format!("{first} + {second}")
            } else {
                format!("{second} + {first}")
            };
            source.push_str(&format!(
                "ambiguous{i}[P: {bounds}](left: P, right: P): P -> left.select(right, Domains.left{i}()).\n"
            ));
        }
        super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
        let errors = super::run(root, &["check", "Invalid.terls"], false);
        assert_eq!(
            errors
                .matches("ambiguous trait receiver method `select`")
                .count(),
            super::DOMAINS.len(),
            "{errors}"
        );
        assert!(
            errors.contains("provider.First.Pick") && errors.contains("provider.Second.Pick"),
            "{errors}"
        );
    }
}

#[test]
fn bound_dispatch_selects_by_argument_across_overlapping_contracts() {
    super::run_domains(
        r#"pub trait ByLeft[P] { (value: P) choose[T](item: T, side: Bool): T -> item. }.
pub trait ByRight[P] { (value: P) choose[T](item: T, side: String): T -> item. }.
pub type Picker.
pub impl ByLeft for Picker {}.
pub impl ByRight for Picker {}.
select[P: ByLeft + ByRight, T](p: P, a: T, b: T): {T, T} -> {p.choose(a, true), p.choose(b, "ok")}.
"#,
        |i| {
            format!(
                r#"let {{x, y}} = select(Picker, a, b);
    Domains.scalar{i}(x) and Domains.scalar{i}(y) and x == a and y == b"#
            )
        },
    );
}

// A renamed import and the original name designate one conformance.
#[test]
fn bound_dispatch_deduplicates_an_aliased_contract() {
    run_with_modules(
        &[("First", &pick_provider("First", "value"))],
        r#"import provider.First.{Pick, Pick as Earlier}.
pub struct Carrier[T] { item: T }.
pub impl Pick for Carrier[T] {}.
choose[P: Pick + Earlier, V](left: P, right: P, value: V): P -> left.select(right, value).
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Carrier {{item: chosen}};
    let right = Carrier {{item: b}};
    let result = choose(left, right, chosen);
    Domains.scalar{i}(result.item) and result.item == chosen"#
            )
        },
    );
}

#[test]
fn bound_dispatch_never_uses_the_expected_result_as_a_tiebreaker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString}.
pub trait Read[P, V] { (value: P) load(): V. }.
pub struct Slot[T] { item: T }.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        let ty = caller_type(i);
        source.push_str(&format!(
            "ambiguous{i}[P: Read[Slot[{ty}]] + Read[Slot[List[{ty}]]]](reader: P): {ty} -> reader.load().item.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors
            .matches("ambiguous trait receiver method `load`")
            .count(),
        super::DOMAINS.len(),
        "{errors}"
    );
    assert!(!errors.contains("found Dynamic"), "{errors}");
}

#[test]
fn bound_dispatch_rejects_defaults_that_assume_the_receivers_payload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
pub struct Slot[T] { item: T }.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "pub trait Wrong{i}[Owner] {{ (_value: Owner) renew(): Owner -> Slot {{item: Domains.left{i}()}}. }}.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert!(!errors.contains("$trait_default$"), "{errors}");
    for i in 0..super::DOMAINS.len() {
        assert!(
            errors.contains(&format!("default method Wrong{i}.renew")),
            "{errors}"
        );
    }
}

#[test]
fn bound_dispatch_cannot_borrow_a_same_named_providers_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    for (name, body) in [("First", "value"), ("Second", "other")] {
        super::fs::write(
            root.join(format!("src/provider/{name}.terl")),
            pick_provider(name, body),
        )
        .unwrap();
    }
    super::fs::write(
        root.join("src/provider/One.terl"),
        r#"import provider.First.{Pick}.
module provider.One.
pub struct Parcel[V] { item: V }.
pub pack[V](item: V): Parcel[V] -> Parcel { item: item }.
pub impl Pick for Parcel[V] {}.
"#,
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import provider.First.{Pick}.
import provider.Second.{forward}.
import provider.One.{Parcel, pack}.
import std.core.Unit.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "wrong{i}(): Bool -> let value = Domains.left{i}(); let parcel = pack(value); let _bad = forward(parcel, parcel, value); true.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors
            .matches("expected trait bound `provider.Second.Pick")
            .count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

const TWO_OWNERS: &str = r#"import provider.Contract.{Pick}.
import provider.Derived.{Last, forward, enclosed, remember}.
import provider.Carrier.{Parcel}.
import provider.Peer.{Peer}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
"#;

fn peer() -> String {
    CARRIER
        .replace("provider.Carrier", "provider.Peer")
        .replace("Parcel", "Peer")
}

#[test]
fn separate_owners_can_share_a_trait_and_independent_method_argument() {
    run_with_modules(
        &[
            ("Contract", CONTRACT),
            ("Derived", DERIVED),
            ("Carrier", CARRIER),
            ("Peer", &peer()),
        ],
        TWO_OWNERS,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = Parcel(chosen);
    let right = Peer(chosen);
    let first = forward(Parcel(b), left);
    let next = Peer(a).select(right);
    let kept = remember(first, next);
    Domains.scalar{i}(kept.item) and kept.item == chosen and first.item == chosen"#
            )
        },
    );
}

fn crossed_owners(call: &str, diagnostic: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    for (name, body) in [
        ("Contract", CONTRACT),
        ("Derived", DERIVED),
        ("Carrier", CARRIER),
        ("Peer", &peer()),
    ] {
        super::fs::write(root.join(format!("src/provider/{name}.terl")), body).unwrap();
    }
    let mut source = format!("import provider.Domains.\nimport std.core.Unit.\n{TWO_OWNERS}");
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "wrong{i}(): Bool -> let value = Domains.left{i}(); let left = Parcel(value); let right = Peer(value); let _bad = {call}; true.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    for i in 0..super::DOMAINS.len() {
        assert!(errors.contains(&format!("wrong{i}()")), "{errors}");
    }
    assert!(
        errors.contains("Parcel") && errors.contains("Peer"),
        "{errors}"
    );
    assert_eq!(
        errors.matches("error[").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
    assert_eq!(
        errors.matches(diagnostic).count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn separate_owners_are_rejected_by_a_direct_method() {
    crossed_owners("left.select(right)", "no impl for trait method Pick.select");
}

#[test]
fn separate_owners_are_rejected_by_an_inherited_default() {
    crossed_owners("left.nested(right)", "no impl for trait method Pick.nested");
}

#[test]
fn separate_owners_are_rejected_by_a_forwarded_constraint() {
    crossed_owners("forward(left, right)", "error[type_mismatch]");
}

#[test]
fn separate_owners_are_rejected_by_an_exported_nested_result() {
    crossed_owners("enclosed(right, left)", "error[type_mismatch]");
}
