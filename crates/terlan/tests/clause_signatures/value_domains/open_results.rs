//! A projected value and its enclosing product can require different
//! layouts inside the same declared result. Exercise both branch exits,
//! both equality operand orders and a real suspension before construction.

fn wrapped_projection(domain: &str, ty: &str, wrap: &str) {
    let output = ty.replace('_', domain);
    let projected = wrap.replace('$', "value");
    let original = wrap.replace('$', "item");
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{Option, Some, None}}.
import std.core.Result.{{Result, Ok, Err}}.
extract(item: {domain}, project: Bool): {output} ->
    let _yielded = Process.yield_now();
    case item {{ {{_, value}} where project -> {projected}; _ -> {original} }}.
"#
        ),
        |i| {
            let yes = wrap.replace('$', "chosen");
            let no = wrap.replace('$', "packed");
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {{flag, chosen}};
    Domains.scalar{i}(chosen) and extract(packed, true) == {yes} and {no} == extract(packed, false)"#
            )
        },
    );
}

#[test]
fn wrapped_projection_in_tuple_term() {
    wrapped_projection("Term", "{Bool, _}", "{true, $}");
}

#[test]
fn wrapped_projection_in_tuple_dynamic() {
    wrapped_projection("Dynamic", "{Bool, _}", "{true, $}");
}

#[test]
fn wrapped_projection_in_option_term() {
    wrapped_projection("Term", "Option[_]", "Some($)");
}

#[test]
fn wrapped_projection_in_option_dynamic() {
    wrapped_projection("Dynamic", "Option[_]", "Some($)");
}

#[test]
fn wrapped_projection_in_result_term() {
    wrapped_projection("Term", "Result[_, String]", "Ok($)");
}

#[test]
fn wrapped_projection_in_result_dynamic() {
    wrapped_projection("Dynamic", "Result[_, String]", "Ok($)");
}

#[test]
fn wrapped_projection_in_list_term() {
    wrapped_projection("Term", "List[_]", "[$]");
}

#[test]
fn wrapped_projection_in_list_dynamic() {
    wrapped_projection("Dynamic", "List[_]", "[$]");
}

#[test]
fn wrapped_projection_in_record_term() {
    wrapped_projection("Term", "{entry: _}", "{entry: $}");
}

#[test]
fn wrapped_projection_in_record_dynamic() {
    wrapped_projection("Dynamic", "{entry: _}", "{entry: $}");
}

#[test]
fn wrapped_projection_in_nested_term() {
    wrapped_projection("Term", "{Bool, Option[_]}", "{true, Some($)}");
}

#[test]
fn wrapped_projection_in_nested_dynamic() {
    wrapped_projection("Dynamic", "{Bool, Option[_]}", "{true, Some($)}");
}

#[test]
fn wrapped_projection_in_list_of_records() {
    wrapped_projection("Term", "List[{entry: _}]", "[{entry: $}]");
}

#[test]
fn wrapped_projection_in_record_of_lists() {
    wrapped_projection("Dynamic", "{entry: List[_]}", "{entry: [$]}");
}

#[test]
fn wrapped_projection_in_list_of_tuples() {
    wrapped_projection("Term", "List[{Bool, _}]", "[{true, $}]");
}

#[test]
fn wrapped_projection_in_option_of_lists() {
    wrapped_projection("Dynamic", "Option[List[_]]", "Some([$])");
}

#[test]
fn wrapped_projection_in_tuple_of_lists() {
    wrapped_projection("Term", "{Bool, List[_]}", "{true, [$]}");
}

#[test]
fn concrete_parameters_publish_open_aggregate_results() {
    super::run_domains(
        r#"import std.vm.Process.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {{flag, chosen}};
    Domains.scalar{i}(chosen) and both{i}(packed, true) == {{[chosen], {{entry: chosen}}}}
        and both{i}(packed, false) == {{[packed], {{entry: packed}}}}.
both{i}(item: {{Bool, {ty}}}, project: Bool): {{List[Term], {{entry: Dynamic}}}} ->
    let _yielded = Process.yield_now();
    let {{_, value}} = item;
    if {{project -> {{[value], {{entry: value}}}}; _ -> {{[item], {{entry: item}}}}}}"#
            )
        },
    );
}

#[test]
fn an_open_field_cannot_prove_a_stored_list_layout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.collections.List.
"#,
    );
    let mut rejected = Vec::new();
    for domain in ["Term", "Dynamic"] {
        for i in 0..super::DOMAINS.len() {
            let ty = super::caller_type(i);
            let name = format!("wrong{domain}{i}");
            invalid.push_str(&format!(
                "{name}(input: {{entry: {domain}}}): List[{ty}] -> input.entry.\n"
            ));
            rejected.push(name);
        }
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    for name in &rejected {
        assert!(errors.contains(&format!("{name}(")), "{errors}");
    }
    assert_eq!(
        errors.matches("error[type_mismatch]").count(),
        rejected.len(),
        "{errors}"
    );
}

#[test]
fn stored_results_keep_nested_payloads_across_a_second_suspension() {
    super::run_domains(
        r#"import std.vm.Process.
select(item: Term, project: Bool): {entry: List[Term]} ->
    let _yielded = Process.yield_now();
    case item {
        {_, value} where project -> {entry: [value]};
        _ -> {entry: [item]}
    }.
read(item: {entry: List[Term]}, expected: Term): Bool ->
    let _yielded = Process.yield_now();
    case item.entry { [value] -> value == expected; _ -> false }.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let packed = {{flag, chosen}};
    let first = select(packed, true);
    let second = select(packed, false);
    Domains.scalar{i}(chosen) and read(first, chosen) and read(second, packed)"#
            )
        },
    );
}

/// A stored aggregate already has a layout. Forward it through a second
/// declaration and a suspension before comparing it with the original.
fn forwarded(domain: &str, ty: &str, wrap: &str) {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString, Process}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let input = ty.replace('_', super::caller_type(i));
            let result = ty.replace('_', domain);
            let value = wrap.replace('$', "chosen");
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let stored = {value};
    Domains.scalar{i}(chosen) and relay{i}(stored) == stored and stored == identity{i}(stored).
relay{i}(xs: {input}): {result} ->
    let _yielded = Process.yield_now();
    identity{i}(xs).
identity{i}(xs: {input}): {result} -> xs"#
            )
        },
    );
}

#[test]
fn forwarded_list_keeps_concrete_elements_in_dynamic() {
    forwarded("Dynamic", "List[_]", "[$]");
}

#[test]
fn forwarded_list_keeps_concrete_elements_in_term() {
    forwarded("Term", "List[_]", "[$]");
}

#[test]
fn forwarded_record_keeps_concrete_fields() {
    forwarded("Dynamic", "{entry: _}", "{entry: $}");
}

#[test]
fn forwarded_product_keeps_nested_list_elements() {
    forwarded("Term", "{Bool, List[_]}", "{flag, [$]}");
}

/// Inlining wrapper([value]) removes the call that originally carried the
/// element type. A separately built list must still compare in the same ABI.
#[test]
fn inlined_list_forwarders_retain_the_literal_element_type() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    Domains.scalar{i}(chosen) and wrapper{i}([chosen]) == full{i}(chosen).
wrapper{i}(xs: List[{ty}]): List[Dynamic] -> keep{i}(xs).
full{i}(item: {ty}): List[Dynamic] -> keep{i}([item]).
keep{i}(xs: List[{ty}]): List[Dynamic] -> xs"#
            )
        },
    );
}

/// A literal has no surrounding binder to restore its layout after inlining.
#[test]
fn list_literal_survives_forwarder_elimination_without_a_local_witness() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::provider_project(root);
    super::fs::write(
        root.join("Forward.terls"),
        r#"keep(xs: List[Int]): List[Dynamic] -> xs.
wrapper(xs: List[Int]): List[Dynamic] -> keep(xs).
full(): List[Dynamic] -> keep([1]).
assert(wrapper([1]) == full()).
"#,
    )
    .unwrap();
    for mode in ["check", "run"] {
        super::run(root, &[mode, "Forward.terls"], true);
    }
}

/// A caller can name the source type, but only the implementation supplies
/// the layout of its output. Cross a yield between the two call forms.
#[test]
fn explicit_and_inferred_trait_outputs_agree_for_stored_list_elements() {
    super::run_with_modules(
        &[(
            "Shelf",
            r#"module provider.Shelf.
import std.collections.List.
pub trait Reader[P, O] {
    (p: P) read(): O.
}.
pub struct Shelf[T] { item: T }.
pub constructor Shelf[T] { (value: T): Shelf[T] -> Shelf {item: value} }.
pub impl Reader[List[T]] for Shelf[T] {
    (s: Shelf[T]) read(): List[T] -> [s.item].
}.
"#,
        )],
        r#"import provider.Shelf.{Reader, Shelf}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString, Process}.
fetch[P: Reader[O], O](p: P): O -> p.read().
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let shelf = Shelf(chosen);
    let explicit = fetch[Shelf[{ty}], List[{ty}]](shelf);
    let _yielded = Process.yield_now();
    let inferred = fetch(shelf);
    Domains.items{i}(explicit) and Domains.items{i}(inferred)
        and explicit == [chosen] and inferred == explicit"#
            )
        },
    );
}

/// A nullary alternative can follow a payload arm. Neither its position
/// nor a standard type name should determine the payload's storage.
#[test]
fn mailbox_payload_survives_a_user_defined_nullary_alternative() {
    super::run_domains(
        r#"import std.vm.{Message, Process, Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
pub type Absent.
pub type Present[T] = {Atom["present"], payload: T}.
pub type Event[T] = Present[T] | Absent.
read[T](ready: Bool): Event[T] ->
    if { ready -> Present(Process.receive[T]().unwrap()); _ -> Absent }.
"#,
        |i| {
            let ty = super::caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let address = Process.current[{ty}]();
    let _sent = address.send(Message.wrap[{ty}](chosen));
    when {{
        Absent <- read[{ty}](false);
        Present(value) <- read[{ty}](true)
    }} else {{ _ -> false }};
    Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}
