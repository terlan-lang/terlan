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
    verify_calls(declarations, expression, valid, true);
}

fn verify_calls(declarations: &str, expression: &str, valid: bool, overloaded: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_domains(root, overloaded);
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
        let check = if overloaded {
            format!("Domains.scalar{i}(answer) and ")
        } else {
            String::new()
        };
        source.push_str(&format!(
            r#"verify{i}(flag: Bool): Bool ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let selected = if {{flag -> a; _ -> b}};
    {call};
    {check}answer == selected.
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

#[test]
fn call_evidence_binds_a_trait_output_before_the_callback() {
    check_calls(
        "map[P: Read[V], V, R](p: P, f: (V) -> R): R -> f(p.read()).",
        "map(Parcel(selected), (v) -> v)",
        true,
    );
}

#[test]
fn call_evidence_binds_a_trait_output_after_the_callback() {
    check_calls(
        "map[P: Read[V], V, R](f: (V) -> R, p: P): R -> f(p.read()).",
        "map((v) -> v, Parcel(selected))",
        true,
    );
}

#[test]
fn call_evidence_passes_the_bound_output_to_a_named_function() {
    check_calls(
        "retain[T](v: T): T -> v.\nmap[P: Read[V], V, R](p: P, f: (V) -> R): R -> f(p.read()).",
        "map(Parcel(selected), retain)",
        true,
    );
}

#[test]
fn call_evidence_reaches_a_second_callback_through_the_first() {
    check_calls(
        "chain[P: Read[V], V, S, R](p: P, f: (V) -> S, g: (S) -> R): R -> g(f(p.read())).",
        "chain(Parcel(selected), (v) -> v, (next) -> next)",
        true,
    );
}

#[test]
fn call_evidence_reaches_the_dependent_callback_in_reverse_order() {
    check_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P): R -> g(f(p.read())).",
        "chain((next) -> next, (v) -> v, Parcel(selected))",
        true,
    );
}

#[test]
fn direct_chain_needs_no_overload_pass() {
    verify_calls(
        "chain[P: Read[V], V, S, R](p: P, f: (V) -> S, g: (S) -> R): R -> g(f(p.read())).",
        "chain(Parcel(selected), (v) -> v, (next) -> next)",
        true,
        false,
    );
}

#[test]
fn direct_chain_needs_no_overload_pass_in_reverse_order() {
    verify_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P): R -> g(f(p.read())).",
        "chain((next) -> next, (v) -> v, Parcel(selected))",
        true,
        false,
    );
}

#[test]
fn callback_dependency_projects_a_new_record() {
    check_calls(
        "chain[P: Read[V], V, S, R](p: P, f: (V) -> S, g: (S) -> R): R -> g(f(p.read())).",
        "chain(Parcel(selected), (v) -> Parcel(v), (next) -> next.item)",
        true,
    );
}

#[test]
fn callback_dependency_projects_a_new_record_in_reverse_order() {
    check_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P): R -> g(f(p.read())).",
        "chain((next) -> next.item, (v) -> Parcel(v), Parcel(selected))",
        true,
    );
}

#[test]
fn callback_dependency_invokes_another_method_in_reverse_order() {
    check_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P): R -> g(f(p.read())).",
        "chain((next) -> next.read(), (v) -> Parcel(v), Parcel(selected))",
        true,
    );
}

#[test]
fn callback_dependency_projects_a_tuple_in_reverse_order() {
    check_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P): R -> g(f(p.read())).",
        "chain((next) -> (let {_, v} = next; v), (v) -> {true, v}, Parcel(selected))",
        true,
    );
}

#[test]
fn callback_dependency_distinguishes_declared_dynamic_from_pending() {
    reject_open_inputs(
        "apply[T, R](v: T, f: (T) -> R): R -> f(v).",
        "apply(open_value(Domains.left#()), (v) -> v.missing())",
    );
}

#[test]
fn field_dependency_rejects_an_unnarrowed_dynamic_input() {
    reject_open_inputs(
        "struct Link[T, R] { base: T, project_field: (T) -> R }.",
        "Link {project_field: (v) -> v.missing(), base: open_value(Domains.left#())}",
    );
}

fn reject_open_inputs(declaration: &str, expression: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = format!(
        "import provider.Domains.\nimport std.core.Unit.\nopen_value[T](v: T): Dynamic -> v.\n{declaration}\n",
    );
    for i in 0..DOMAINS.len() {
        let call = expression.replace('#', &i.to_string());
        source.push_str(&format!("invalid{i}(): Dynamic -> {call}.\n"));
    }
    fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let error = run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        error
            .matches(
                "cannot select receiver method `missing`: found Dynamic, narrow the receiver first"
            )
            .count(),
        DOMAINS.len(),
        "{error}"
    );
    assert!(!error.contains("native_ir."), "{error}");
}

#[test]
fn callback_dependency_uses_the_declaration_with_an_omitted_default() {
    check_calls(
        "chain[P: Read[V], V, S, R](g: (S) -> R, f: (V) -> S, p: P, enabled: Bool = true): R -> g(f(p.read())).",
        "chain((next) -> next.item, (v) -> Parcel(v), Parcel(selected))",
        true,
    );
}

#[test]
fn callback_dependency_uses_a_direct_receiver_with_an_omitted_default() {
    check_calls(
        "struct Link[T] { item: T }.\n(p: Link[V]) chain[V, S, R](g: (S) -> R, f: (V) -> S, enabled: Bool = true): R -> g(f(p.item)).",
        "chain(Link {item: selected}, (next) -> next.item, (v) -> Parcel(v))",
        true,
    );
}

#[test]
fn callback_dependency_uses_a_dot_receiver_with_an_omitted_default() {
    check_calls(
        "struct Link[T] { item: T }.\n(p: Link[V]) chain[V, S, R](g: (S) -> R, f: (V) -> S, enabled: Bool = true): R -> g(f(p.item)).",
        "Link {item: selected}.chain((next) -> next.item, (v) -> Parcel(v))",
        true,
    );
}

const FIELD_CHAIN: &str = r#"
struct Link[V, S, R] { base: V, make: (V) -> S, project_field: (S) -> R }.
evaluate[V, S, R](link: Link[V, S, R]): R -> link.project_field(link.make(link.base)).
"#;

#[test]
fn field_dependency_reaches_a_later_record_field() {
    check_calls(
        FIELD_CHAIN,
        "evaluate(Link {base: selected, make: (v) -> Parcel(v), project_field: (next) -> next.item})",
        true,
    );
}

#[test]
fn field_dependency_reaches_an_earlier_record_field() {
    check_calls(
        FIELD_CHAIN,
        "evaluate(Link {project_field: (next) -> next.item, make: (v) -> Parcel(v), base: selected})",
        true,
    );
}

#[test]
fn field_dependency_reaches_an_earlier_named_argument() {
    check_calls(
        FIELD_CHAIN,
        "evaluate(Link(project_field = (next) -> next.item, make = (v) -> Parcel(v), base = selected))",
        true,
    );
}

#[test]
fn field_dependency_uses_an_imported_receiver_method() {
    verify_calls(
        FIELD_CHAIN,
        "evaluate(Link {project_field: (next) -> next.read(), make: (v) -> Parcel(v), base: selected})",
        true,
        false,
    );
}

#[test]
fn field_dependency_keeps_callable_fields_with_unrelated_method_names() {
    check_calls(
        "struct Accessor[T] { take: (T) -> T }.\nuse_field[T](x: Accessor[T], item: T): T -> x.take(item).",
        "use_field(Accessor {take: (v: $) -> v}, selected)",
        true,
    );
}

#[test]
fn field_dependency_keeps_grouped_field_distinct_from_method() {
    check_calls(
        r#"
struct Accessor[T] { fetch_item: (T) -> T }.
(value: Accessor[T]) fetch_item[T](_item: T): Bool -> true.
use_field[T](x: Accessor[T], item: T): T ->
    assert(x.fetch_item(item));
    (x.fetch_item)(item).
"#,
        "use_field(Accessor {fetch_item: (v: $) -> v}, selected)",
        true,
    );
}

#[test]
fn field_dependency_provides_call_context_for_a_nested_lambda() {
    check_calls(
        r#"
struct Accessor[T] { base: T, transform_item: ((Parcel[T]) -> T) -> T }.
apply_to[T](x: Accessor[T]): T -> x.transform_item((p) -> p.item).
"#,
        "apply_to(Accessor {base: selected, transform_item: (project) -> project(Parcel(selected))})",
        true,
    );
}

#[test]
fn field_dependency_keeps_named_inputs_without_an_overload_pass() {
    verify_calls(
        FIELD_CHAIN,
        "evaluate(Link(make = (v) -> Parcel(v), project_field = (next) -> next.item, base = selected))",
        true,
        false,
    );
}

#[test]
fn field_dependency_keeps_raw_inputs_without_an_overload_pass() {
    verify_calls(
        FIELD_CHAIN,
        "evaluate(Link {project_field: (next) -> next.item, base: selected, make: (v) -> Parcel(v)})",
        true,
        false,
    );
}

#[test]
fn field_dependency_keeps_the_layout_of_an_escaping_record_result() {
    check_calls(
        &format!("{FIELD_CHAIN}\nstruct Packet[T] {{ item: T }}."),
        "evaluate(Link {project_field: (next) -> next.item, make: (v) -> Packet {item: v}, base: selected})",
        true,
    );
}

#[test]
fn field_dependency_keeps_the_layout_of_a_named_record_result() {
    check_calls(
        &format!("{FIELD_CHAIN}\nstruct Packet[T] {{ item: T }}."),
        "evaluate(Link(project_field = (next) -> next.item, make = (v) -> Packet(item = v), base = selected))",
        true,
    );
}

#[test]
fn field_dependency_keeps_the_layout_of_branch_results() {
    check_calls(
        &format!("{FIELD_CHAIN}\nstruct Packet[T] {{ item: T }}."),
        "evaluate(Link {base: selected, make: (v) -> if {flag -> Packet {item: v}; _ -> Packet {item: selected}}, project_field: (next) -> next.item})",
        true,
    );
}
