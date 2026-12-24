//! Exercise imported implementations through source, specialization and execution.
use super::{caller_type, fs, run, write_provider, DOMAINS};

const ACCESS: &str = r#"module provider.Access.
pub struct Parcel[Item] { item: Item }.
pub constructor Parcel[Item] { (item: Item): Parcel[Item] -> Parcel { item: item } }.
pub trait Project[T] {
    (value: T) project[U](convert: (T) -> U): U -> convert(value).
}.
pub impl Project for Parcel[Item] {}.
pub trait Read[Owner, Item] {
    (value: Owner) read(): Item.
}.
pub impl Read[T] for Parcel[T] {
    (value: Parcel[T]) read(): T -> value.item.
}.
pub trait Pair[T] {
    (receiver: T) first[A](left: A, right: A): A.
}.
pub impl Pair for Int {
    (_receiver: Int) first[A](left: A, _right: A): A -> left.
}.
"#;

fn check_calls(declarations: &str, expression: &str, valid: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(root.join("src/provider/Access.terl"), ACCESS).unwrap();
    let mut source = format!(
        r#"import provider.Domains.
import std.core.Unit.
import std.core.Option.{{Option}}.
import std.core.Result.{{Result}}.
import std.vm.{{Bytes, BitString}}.
import std.collections.List.
import provider.Access.{{Parcel, Project, Read, Pair}}.
{declarations}
"#
    );
    let mut checks = String::new();
    for i in 0..DOMAINS.len() {
        let expression = expression.replace('$', caller_type(i));
        let call = if expression.starts_with("let ") {
            expression
        } else {
            format!("let answer = {expression}")
        };
        source.push_str(&format!(
            r#"verify{i}(flag: Bool): Bool ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let selected = if {{flag -> a; _ -> b}};
    {call};
    Domains.scalar{i}(answer) and answer == selected.
"#
        ));
        checks.push_str(&format!(
            "assert(verify{i}(true)); assert(verify{i}(false));\n"
        ));
    }
    fs::write(root.join("Access.terls"), source + &checks + "Unit.\n").unwrap();
    if valid {
        for mode in ["check", "run"] {
            run(root, &[mode, "Access.terls"], true);
        }
    } else {
        let error = run(root, &["check", "Access.terls"], false);
        assert_eq!(
            error.matches("no impl for trait method Pair.first").count(),
            DOMAINS.len(),
            "{error}"
        );
        assert!(!error.contains("native_ir."), "{error}");
    }
}

#[test]
fn explicit_method_arguments_preserve_value_domains() {
    check_calls("", "0.first[$](selected, b)", true);
}

#[test]
fn inferred_method_arguments_preserve_value_domains() {
    check_calls("", "0.first(selected, b)", true);
}

#[test]
fn direct_trait_projections_preserve_value_domains() {
    check_calls("", "Parcel(selected).read()", true);
}

#[test]
fn trait_bound_projections_preserve_value_domains() {
    check_calls(
        "get[P: Read[V], V](p: P): V -> p.read().",
        "get(Parcel(selected))",
        true,
    );
}

#[test]
fn explicit_trait_bound_projections_preserve_value_domains() {
    check_calls(
        "get[P: Read[V], V](p: P): V -> p.read().",
        "get[Parcel[$], $](Parcel(selected))",
        true,
    );
}

#[test]
fn default_method_callbacks_preserve_value_domains() {
    check_calls("", "Parcel(selected).project((v) -> v.item)", true);
}

#[test]
fn explicit_default_method_callbacks_preserve_value_domains() {
    check_calls("", "Parcel(selected).project[$]((v) -> v.item)", true);
}

#[test]
fn explicit_tuple_arguments_preserve_value_domains() {
    check_calls(
        "",
        "let {answer, _} = 0.first[{$, Bool}]({selected, true}, {b, false})",
        true,
    );
}

#[test]
fn incompatible_tuple_arguments_are_rejected() {
    check_calls(
        "",
        "let {answer, _} = 0.first[{$, Bool}]({selected, true}, {b, 42})",
        false,
    );
}

#[test]
fn incompatible_owners_do_not_supply_concrete_implementations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(
        root.join("src/provider/Concrete.terl"),
        r#"module provider.Concrete.
pub struct Container[T] { item: T }.
pub constructor Container[T] { (item: T): Container[T] -> Container {item: item} }.
pub trait Validate[P] { (value: P) validate(): Bool. }.
pub impl Validate for Container[{Int, Int, Bool}] {
    (_value: Container[{Int, Int, Bool}]) validate(): Bool -> true.
}.
"#,
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import provider.Concrete.{Container, Validate}.
valid[P: Validate](p: P): Bool -> p.validate().
"#,
    );
    let path = root.join("Owners.terls");
    fs::write(
        &path,
        format!("{source}assert(valid(Container({{1, 2, true}})));\nUnit.\n"),
    )
    .unwrap();
    run(root, &["run", "Owners.terls"], true);
    for i in 0..DOMAINS.len() {
        source.push_str(&format!(
            "bad{i}(): Bool -> valid(Container(Domains.left{i}())).\n"
        ));
    }
    fs::write(path, source + "Unit.\n").unwrap();
    let error = run(root, &["check", "Owners.terls"], false);
    assert_eq!(
        error.matches("expected trait bound").count(),
        DOMAINS.len(),
        "{error}"
    );
    for i in 0..DOMAINS.len() {
        assert!(error.contains(&format!("bad{i}()")), "{error}");
    }
}

#[test]
fn named_default_method_callbacks_preserve_value_domains() {
    check_calls(
        "item[T](p: Parcel[T]): T -> p.item.",
        "Parcel(selected).project(item)",
        true,
    );
}

// Substituting a higher-kinded owner removes a declaration slot. Implicit
// receiver binders precede method arguments, even if an impl renames them.
const HIGHER_KINDED: &str = r#"
struct Bag[V] { value: V }.
trait Fold[C[_]] {
    (values: C[Item]) reduce[Acc](initial: Acc, combine: (Acc, Item) -> Acc): Acc.
}.
impl Fold for Bag {
    (values: Bag[Element]) reduce[Accumulator](
        initial: Accumulator, combine: (Accumulator, Element) -> Accumulator
    ): Accumulator -> combine(initial, values.value).
}.
struct Path[Start, End] { start: Start, end: End }.
trait Join[C[_, _]] {
    (values: C[Left, Right]) join[Output](f: (Left, Right) -> Output): Output.
}.
impl Join for Path {
    (path: Path[Right, Left]) join[Target](f: (Right, Left) -> Target): Target ->
        f(path.start, path.end).
}.
"#;

#[test]
fn higher_kinded_methods_bind_only_independent_arguments() {
    check_calls(
        HIGHER_KINDED,
        "let bag = Bag {value: selected}; let answer = bag.reduce[$](b, (_previous: $, item: $) -> item)",
        true,
    );
}

#[test]
fn higher_kinded_methods_preserve_full_and_receiver_relative_order() {
    check_calls(
        HIGHER_KINDED,
        "let path = Path {start: flag, end: selected}; let one = path.join[$]((_key: Bool, item: $) -> item); let answer = path.join[Bool, $, $]((_key: Bool, _item: $) -> one)",
        true,
    );
}

#[test]
fn higher_kinded_methods_keep_private_traits_local() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(
        root.join("src/provider/Hidden.terl"),
        format!("module provider.Hidden.\n{HIGHER_KINDED}"),
    )
    .unwrap();
    fs::write(
        root.join("Hidden.terls"),
        "import provider.Hidden.{Fold, Join}.\ntrue.\n",
    )
    .unwrap();
    let error = run(root, &["check", "Hidden.terls"], false);
    for name in ["Fold", "Join"] {
        assert!(
            error.contains(&format!("provider.Hidden.{name}")),
            "{error}"
        );
    }
    assert!(
        error.contains("not exported") || error.contains("private"),
        "{error}"
    );
    assert!(!error.contains("in signature"), "{error}");
}
