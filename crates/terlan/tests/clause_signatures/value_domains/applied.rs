//! Exercise applied parameters and callable domains through provider interfaces.
use super::{caller_type, run_with_modules};

const HIGHER: &str = r#"module provider.Higher.
pub struct Pair[K, V] { key: K, value: V }.
pub struct Box[T] { value: T }.
pub box_item[T](v: T): Box[T] -> Box {value: v}.
pub entry[K, V](k: K, v: V): Pair[K, V] -> Pair {key: k, value: v}.
pub keep[F[_], T](item: F[T]): F[T] -> item.
pub nested[F[_], G[_], T](item: F[G[T]]): F[G[T]] -> item.
pub pick[F[_], T](flag: Bool, x: F[T], y: F[T]): F[T] ->
    if {flag -> x; _ -> y}.
"#;

fn check(provider: &str, imports: &str, body: &str) {
    run_with_modules(
        &[("Higher", provider)],
        &format!(
            r#"import provider.Higher.{{{imports}}}.
import std.core.Option.{{Option, Some, None}}.
import std.core.Result.{{Result, Ok, Err}}.
import std.vm.{{Bytes, BitString}}.
"#
        ),
        |i| {
            let body = body
                .replace('$', caller_type(i))
                .replace('#', &i.to_string());
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    {body};
    Domains.scalar{i}(answer) and answer == chosen"#
            )
        },
    );
}

#[test]
fn keep_preserves_fixed_arguments() {
    check(
        HIGHER,
        "keep, entry",
        r#"let pair = keep(entry("left", chosen));
    assert(pair.key == "left");
    let answer = pair.value"#,
    );
}

#[test]
fn keep_preserves_a_list_constructor() {
    check(
        HIGHER,
        "keep",
        r#"let items = keep([chosen]);
    assert(Domains.items#(items) and items == [chosen]);
    let answer = chosen"#,
    );
}

#[test]
fn nested_preserves_both_constructors() {
    check(
        HIGHER,
        "nested, entry, box_item",
        r#"let pair = nested(entry(true, box_item(chosen)));
    assert(pair.key);
    let answer = pair.value.value"#,
    );
}

#[test]
fn repeated_constructor_preserves_selected_value() {
    check(
        HIGHER,
        "pick, entry",
        r#"let pair = pick(flag, entry(true, a), entry(false, b));
    assert(pair.key == flag);
    let answer = pair.value"#,
    );
}

#[test]
fn higher_kinded_binder_shadows_standard_callable() {
    check(
        &format!("{HIGHER}pub identity[Callable[_], T](x: Callable[T]): Callable[T] -> x.\n"),
        "identity, box_item",
        "let answer = identity(box_item(chosen)).value",
    );
}

const CALLS: &str = r#"import std.core.Unit.{Unit as Marker}.
module provider.Higher.
pub apply[T](f: Callable[{T}, T, EmptyEffects], x: T): T -> f(x).
pub empty[T](f: Callable[Marker, T, EmptyEffects]): T -> f().
pub single[T](f: Callable[{Unit}, T, EmptyEffects], value: Unit): T -> f(value).
pub pair[T](f: Callable[{T, T}, T, EmptyEffects], x: T, y: T): T -> f(x, y).
pub boxed[T](f: Callable[{{T, T}}, T, EmptyEffects], x: T, y: T): T -> f({x, y}).
"#;

#[test]
fn unary_callable_preserves_the_domain() {
    check(CALLS, "apply", "let answer = apply((x: $) -> x, chosen)");
}

#[test]
fn empty_callable_captures_its_result() {
    check(CALLS, "empty", "let answer = empty(() -> chosen)");
}

#[test]
fn unit_argument_is_distinct_from_an_empty_domain() {
    check(
        CALLS,
        "single",
        "let answer = single((_marker: Unit) -> chosen, Unit)",
    );
}

#[test]
fn two_arguments_are_distinct_from_a_boxed_pair() {
    check(
        CALLS,
        "pair",
        "let answer = pair((x: $, y: $) -> if {flag -> x; _ -> y}, a, b)",
    );
}

#[test]
fn one_tuple_argument_preserves_the_product() {
    check(
        CALLS,
        "boxed",
        "let answer = boxed((p: {$, $}) -> let {x, y} = p; if {flag -> x; _ -> y}, a, b)",
    );
}

#[test]
fn unary_arrow_preserves_the_domain() {
    check(
        "module provider.Higher.\npub apply[T](f: (T) -> T, x: T): T -> f(x).\n",
        "apply",
        "let answer = apply((x: $) -> x, chosen)",
    );
}

#[test]
fn unary_callable_value_first() {
    check("module provider.Higher.\npub apply[T](x: T, f: Callable[{T}, T, EmptyEffects]): T -> f(x).\n", "apply", "let answer = apply(chosen, (x: $) -> x)");
}

#[test]
fn empty_arrow_captures_its_result() {
    check(
        "module provider.Higher.\npub empty[T](f: () -> T): T -> f().\n",
        "empty",
        "let answer = empty(() -> chosen)",
    );
}

#[test]
fn empty_callable_captures_an_explicit_result() {
    check(CALLS, "empty", "let answer = empty[$](() -> chosen)");
}

#[test]
fn explicit_arrow_input_resolves_imported_aliases() {
    check(
        "module provider.Higher.\npub apply[T](f: (T) -> T, x: T): T -> f(x).\n",
        "apply",
        "let answer = apply[$]((x: $) -> x, chosen)",
    );
}

#[test]
fn unary_arrow_value_first() {
    check(
        "module provider.Higher.\npub apply[T](x: T, f: (T) -> T): T -> f(x).\n",
        "apply",
        "let answer = apply(chosen, (x: $) -> x)",
    );
}

#[test]
fn named_nullary_callback_binds_the_result() {
    check(
        CALLS,
        "empty",
        "let answer = if {flag -> empty(Domains.left#); _ -> empty(Domains.right#)}",
    );
}

#[test]
fn inferred_callback_inputs_use_later_arguments() {
    check(CALLS, "apply", "let answer = apply((x) -> x, chosen)");
}

#[test]
fn returned_callable_preserves_the_invocation_domain() {
    check("module provider.Higher.\npub relay[T](x: T): Callable[{T}, T, EmptyEffects] -> (y: T) -> y.\n", "relay", "let f = relay(a); let answer = f(chosen)");
}

#[test]
fn boxed_callable_infers_the_result() {
    check("module provider.Higher.\npub relay[T](v: {Callable[Unit, T, EmptyEffects], Bool}): T -> let {f, ok} = v; f().\n", "relay", "let answer = relay({() -> chosen, flag})");
}

fn reject(declarations: &str, expression: &str, diagnostic: &str) {
    reject_input(declarations, "$", expression, diagnostic);
}

fn reject_input(declarations: &str, input: &str, expression: &str, diagnostic: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut source = format!(
        r#"import provider.Domains.
import std.core.Unit.
import std.collections.List.
import std.core.Option.{{Option}}.
import std.core.Result.{{Result}}.
import std.vm.{{Bytes, BitString}}.
{declarations}
"#
    );
    for i in 0..super::DOMAINS.len() {
        let ty = caller_type(i);
        let expression = expression.replace('$', ty).replace('#', &i.to_string());
        let input = input.replace('$', ty);
        source.push_str(&format!("bad{i}(x: {input}): {ty} -> {expression}.\n"));
    }
    super::fs::write(root.join("Rejected.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Rejected.terls"], false);
    assert_eq!(
        errors.matches(diagnostic).count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn reject_different_constructor_heads() {
    reject(
        r#"struct Box[T] { value: T }.
struct Cell[T] { value: T }.
keep[F[_], T](a: F[T], b: F[T]): F[T] -> a."#,
        "keep(Box {value: x}, Cell {value: x}).value",
        "error[type_mismatch]",
    );
}

#[test]
fn reject_mismatched_fixed_arguments() {
    reject(
        r#"struct Pair[K, V] { key: K, value: V }.
keep[F[_], T](a: F[T], b: F[T]): F[T] -> a."#,
        r#"keep(Pair {key: true, value: x}, Pair {key: "left", value: x}).value"#,
        "error[type_mismatch]",
    );
}

#[test]
fn reject_empty_as_unary() {
    reject(
        "apply[T](f: Callable[{Unit}, T, EmptyEffects]): T -> f(Unit).",
        "apply[$](() -> x)",
        "arity mismatch",
    );
}

#[test]
fn reject_shadowed_empty_effects_in_a_pure_position() {
    reject_input(
        r#"opaque type EmptyEffects.
apply[T](f: () -> T): T -> f()."#,
        "Callable[Unit, $, EmptyEffects]",
        "apply[$](x)",
        "error[type_mismatch]",
    );
}

#[test]
fn reject_distinct_effect_rows_in_an_applied_callback() {
    reject_input(
        r#"opaque type Read.
opaque type Write.
apply[T](f: Callable[Unit, T, Effects[Read]]): T -> f()."#,
        "Callable[Unit, $, Effects[Write]]",
        "apply[$](x)",
        "error[type_mismatch]",
    );
}

#[test]
fn reject_two_arguments_as_one_product() {
    reject_input(
        "apply[T](f: Callable[{{T, T}}, T, EmptyEffects], x: T): T -> f({x, x}).",
        "Callable[{$, $}, $, EmptyEffects]",
        "apply[$](x, Domains.left#())",
        "arity mismatch",
    );
}

#[test]
fn pure_callback_fits_a_larger_effect_row() {
    check(
        "module provider.Higher.\npub opaque type Read.\npub apply[T](f: Callable[Unit, T, Effects[Read]]): T -> f().\n",
        "apply",
        "let answer = apply(() -> chosen)",
    );
}

const ROWS: &str = r#"module provider.Higher.
pub opaque type Read.
pub opaque type Write.
consume[T](f: Callable[Unit, T, Effects[Read, Write]]): T -> f().
pub relay[T](f: Callable[Unit, T, Effects[Read]]): T -> consume(f).
"#;

#[test]
fn explicit_pure_callback_fits_a_larger_effect_row() {
    check(ROWS, "relay", "let answer = relay[$](() -> chosen)");
}

#[test]
fn inferred_callback_can_forward_a_subset_of_effects() {
    check(ROWS, "relay", "let answer = relay(() -> chosen)");
}

#[test]
fn reject_larger_effect_set_before_invocation() {
    reject_input(
        r#"opaque type Read.
opaque type Write.
apply[T](f: Callable[Unit, T, Effects[Read]]): T -> f()."#,
        "Callable[Unit, $, Effects[Read, Write]]",
        "apply(x)",
        "error[type_mismatch]",
    );
}

#[test]
fn explicit_pure_callback_can_supply_an_effectful_parameter() {
    check(
        "module provider.Higher.\npub opaque type Read.\npub apply[T](f: Callable[Unit, T, Effects[Read]]): T -> f().\n",
        "apply",
        "let answer = apply[$](() -> chosen)",
    );
}

#[test]
fn standard_unit_denotes_no_inputs_before_alias_expansion() {
    check("module provider.Higher.\npub empty[T](f: Callable[std.core.Unit, T, EmptyEffects]): T -> f().\n",
    "empty", "let answer = empty(() -> chosen)");
}

#[test]
fn singleton_atom_is_a_value_domain_even_when_unit_shaped() {
    check(
        r#"module provider.Higher.
pub single[T](f: Callable[Atom["unit"], T, EmptyEffects]): T -> f(Atom["unit"]).
"#,
        "single",
        r#"let answer = single((_v: Atom["unit"]) -> chosen)"#,
    );
}

#[test]
fn generic_scalar_domain_remains_unary_for_unit_and_tuples() {
    check("module provider.Higher.\npub apply[T](x: T, f: Callable[T, T, EmptyEffects]): T -> f(x).\n",
    "apply", "let answer = apply(chosen, (v: $) -> v)");
}

#[test]
fn qualified_unit_alias_keeps_one_input_inside_a_product() {
    check(
        r#"import std.core.Unit.{Unit as Marker}.
module provider.Higher.
pub single[T](f: Callable[{Marker}, T, EmptyEffects]): T -> f(Unit).
"#,
        "single",
        "let answer = single((_v: Unit) -> chosen)",
    );
}

#[test]
fn direct_reference_with_an_explicit_domain() {
    check(
        CALLS,
        "empty",
        "let answer = if {flag -> empty[$](Domains.left#); _ -> empty[$](Domains.right#)}",
    );
}

#[test]
fn escaping_reference_retains_the_provider_result() {
    check(
        "module provider.Higher.\npub retain[T](f: () -> T): () -> T -> f.\n",
        "retain",
        "let f = if {flag -> retain(Domains.left#); _ -> retain(Domains.right#)}; let answer = f()",
    );
}

#[test]
fn literal_unit_in_a_product_supplies_one_argument() {
    check(
        r#"module provider.Higher.
pub single[T](f: Callable[{Unit}, T, EmptyEffects]): T -> f(Atom["unit"]).
"#,
        "single",
        "let answer = single((_v: Unit) -> chosen)",
    );
}

#[test]
fn unit_atom_is_still_available_as_an_atom() {
    check(
        r#"module provider.Higher.
pub single[T](f: Callable[{Atom}, T, EmptyEffects]): T -> f(Atom["unit"]).
"#,
        "single",
        r#"let answer = single((v: Atom) -> if {v == Atom["unit"] -> chosen; _ -> a})"#,
    );
}

#[test]
fn callback_named_only_keeps_the_declared_result() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
empty[T](f: () -> T): T -> f().
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let answer = if {{flag -> empty(first{i}); _ -> empty(second{i})}};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}}).
first{i}(): {ty} -> Domains.left{i}().
second{i}(): {ty} -> Domains.right{i}()"#
            )
        },
    );
}

#[test]
fn chained_aliases_keep_the_provider_and_concrete_result() {
    check(CALLS, "empty",
    "let left = Domains.left#; let right = Domains.right#; let first = left; let second = right; let answer = if {flag -> first(); _ -> second()}");
}

#[test]
fn chained_aliases_of_a_named_callback_survive_a_yield() {
    check("import std.vm.Process.\nmodule provider.Higher.\npub read[T](f: () -> T): T -> let x = f; let y = x; let _pause = Process.yield_now(); y().\n",
    "read", "let answer = if {flag -> read(Domains.left#); _ -> read(Domains.right#)}");
}

#[test]
fn shadowed_callback_parameter_keeps_its_lexical_target() {
    check(
        r#"module provider.Higher.
choose[T](x: T, y: T): T -> x.
pub run[T](choose: (T, T) -> T, x: T, y: T): T ->
    let first = choose;
    let second = first;
    second(x, y).
"#,
        "run",
        "let answer = run((x: $, y: $) -> if {flag -> x; _ -> y}, a, b)",
    );
}

#[test]
fn chained_aliases_keep_a_local_result() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let f = choose{i};
    let g = f;
    let answer = g(flag, a, b);
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}}).
choose{i}(flag: Bool, x: {ty}, y: {ty}): {ty} -> if {{flag -> x; _ -> y}}"#
            )
        },
    );
}

#[test]
fn chained_aliases_in_a_tuple_keep_their_own_result() {
    check(CALLS, "empty",
    "let values = {Domains.left#, Domains.right#}; let {left, right} = values; let answer = if {flag -> left(); _ -> right()}");
}

#[test]
fn higher_kinded_binder_shadows_standard_list() {
    check(
        &format!("{HIGHER}pub identity[List[_], T](x: List[T]): List[T] -> x.\n"),
        "identity, box_item",
        "let answer = identity(box_item(chosen)).value",
    );
}

#[test]
fn local_declaration_shadows_standard_list() {
    check(
        r#"module provider.Higher.
pub struct List[T] { payload: T }.
pub pack[T](value: T): List[T] -> List {payload: value}.
pub unpack[T](wrapped: List[T]): T -> wrapped.payload.
"#,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn selected_import_shadows_standard_list_in_provider() {
    run_with_modules(
        &[
            (
                "Boxes",
                r#"module provider.Boxes.
pub struct List[T] { payload: T }.
pub new_list[T](value: T): provider.Boxes.List[T] -> List {payload: value}.
"#,
            ),
            (
                "Higher",
                r#"import provider.Boxes.{List, new_list}.
module provider.Higher.
pub pack[T](value: T): List[T] -> new_list(value).
pub unpack[T](wrapped: List[T]): T -> wrapped.payload.
"#,
            ),
        ],
        "import provider.Higher.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = Higher.unpack(Higher.pack(chosen));
    Domains.scalar{i}(answer) and answer == chosen and Domains.items{i}([chosen])"#
            )
        },
    );
}

#[test]
fn ordinary_literals_cannot_satisfy_a_nominal_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    super::fs::write(
        root.join("src/provider/Boxes.terl"),
        r#"module provider.Boxes.
pub struct List[T] { payload: T }.
pub accepts[T](item: List[T]): Bool -> true.
"#,
    )
    .unwrap();
    let mut source = String::from(
        "import provider.{Boxes, Domains}.\nimport std.collections.List.\nimport std.core.Unit.\n",
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "bad{i}(): Bool -> Boxes.accepts([Domains.left{i}()]).\n"
        ));
    }
    super::fs::write(root.join("Rejected.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Rejected.terls"], false);
    assert_eq!(
        errors.matches("error[type_mismatch]").count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn nominal_list_keeps_both_type_arguments() {
    check(
        r#"module provider.Higher.
pub struct List[K, V] { key: K, value: V }.
pub pack[K, V](k: K, v: V): List[K, V] -> List {key: k, value: v}.
pub unpack[K, V](item: List[K, V]): V -> item.value.
"#,
        "pack, unpack",
        "let boxed = pack(flag, chosen); assert(boxed.key == flag); let answer = unpack(boxed)",
    );
}

#[test]
fn nested_list_binder_does_not_capture_list_literals() {
    check(
        &format!("{HIGHER}pub repeat[List[_], T](x: List[T]): {{List[T], List[T]}} -> {{x, x}}.\n"),
        "repeat, box_item",
        "let {first, second} = repeat(box_item(chosen)); assert(first.value == chosen and Domains.items#([second.value])); let answer = second.value",
    );
}

#[test]
fn list_import_alias_retains_its_foreign_constructor() {
    run_with_modules(
        &[
            (
                "Boxes",
                r#"module provider.Boxes.
pub struct Parcel[T] { payload: T }.
pub pack[T](value: T): Parcel[T] -> Parcel {payload: value}.
"#,
            ),
            (
                "Higher",
                r#"import provider.Boxes.{Parcel as List, pack}.
module provider.Higher.
pub forward[T](value: T): List[T] -> pack(value).
pub unpack[T](wrapped: List[T]): T -> wrapped.payload.
"#,
            ),
        ],
        "import provider.Higher.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = Higher.unpack(Higher.forward(chosen));
    Domains.scalar{i}(answer) and answer == chosen and Domains.items{i}([chosen])"#
            )
        },
    );
}

#[test]
fn unrelated_nominal_list_cannot_capture_an_implicit_list() {
    run_with_modules(
        &[
            (
                "Boxes",
                r#"module provider.Boxes.
pub struct List[T] { payload: T }.
pub check(): Bool -> true.
"#,
            ),
            (
                "Higher",
                r#"import provider.Boxes.
import std.collections.List.
module provider.Higher.
pub forward[T](value: T): List[T] ->
    if { Boxes.check() -> [value]; _ -> [] }.
"#,
            ),
        ],
        "import provider.Higher.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let answer = Higher.forward(chosen);
    Domains.items{i}(answer) and answer == [chosen]"#
            )
        },
    );
}

#[test]
fn user_set_has_its_own_arity_and_layout() {
    check(
        r#"module provider.Higher.
pub struct Set[K, V] { key: K, value: V }.
pub pack[K, V](k: K, v: V): Set[K, V] -> Set {key: k, value: v}.
pub unpack[K, V](item: Set[K, V]): V -> item.value.
"#,
        "pack, unpack",
        "let boxed = pack(flag, chosen); assert(boxed.key == flag); let answer = unpack(boxed)",
    );
}

#[test]
fn user_map_has_its_own_arity_and_layout() {
    check(
        r#"module provider.Higher.
pub struct Map[T] { payload: T }.
pub pack[T](value: T): Map[T] -> Map {payload: value}.
pub unpack[T](wrapped: Map[T]): T -> wrapped.payload.
"#,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn user_array_keeps_record_fields() {
    check(
        r#"module provider.Higher.
pub struct Array[T] { payload: T }.
pub pack[T](value: T): Array[T] -> Array {payload: value}.
pub unpack[T](wrapped: Array[T]): T -> wrapped.payload.
"#,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn user_set_keeps_record_fields() {
    check(
        r#"module provider.Higher.
pub struct Set[T] { payload: T }.
pub pack[T](value: T): Set[T] -> Set {payload: value}.
pub unpack[T](wrapped: Set[T]): T -> wrapped.payload.
"#,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn user_iterator_keeps_record_fields() {
    check(
        r#"module provider.Higher.
pub struct Iterator[T] { payload: T }.
pub pack[T](value: T): Iterator[T] -> Iterator {payload: value}.
pub unpack[T](wrapped: Iterator[T]): T -> wrapped.payload.
"#,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn explicit_phantom_slots_keep_their_declared_positions() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString}.
import std.core.Option.{Option, Some, None}.
import std.core.Result.{Result, Ok, Err}.
first[Marker, Value](item: Value): Value -> item.
middle[Flag, Marker, Value](flag: Flag, item: Value): {Flag, Value} -> {flag, item}.
last[Value, Marker](item: Value): Value -> item.
only[Marker](flag: Bool): Bool -> flag.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let one = first[Bool, {ty}](chosen);
    let {{mark, two}} = middle[Bool, String, {ty}](flag, one);
    let three = last[{ty}, Bool](two);
    only[{ty}](mark) == flag and Domains.scalar{i}(one) and Domains.scalar{i}(two)
        and Domains.scalar{i}(three) and three == chosen"#
            )
        },
    );
}

#[test]
fn explicit_phantom_slots_survive_provider_interfaces_and_receivers() {
    check(
        r#"module provider.Higher.
pub struct Parcel[T] { item: T }.
pub parcel[T](item: T): Parcel[T] -> Parcel {item: item}.
pub (parcel: Parcel[T]) choose[Marker, Value](other: Value): Value -> other.
pub keep[First, Value, Last](item: Value): Value -> item.
"#,
        "parcel, choose, keep",
        "let holder = parcel(flag); let value = holder.choose[String, $](chosen); let answer = keep[Bool, $, String](value)",
    );
}

#[test]
fn explicit_phantom_slots_cannot_be_omitted_from_a_partial_argument_list() {
    reject(
        "retain[Marker, Value](item: Value): Value -> item.",
        "retain[$](x)",
        "wrong type-argument arity for retain: expected 2 type args, found 1",
    );
}

#[test]
fn explicit_phantom_slot_does_not_make_another_argument_optional() {
    reject(
        "retain[Marker, Value](item: Value): Value -> item.",
        "retain[Bool, $, String](x)",
        "wrong type-argument arity for retain: expected 2 type args, found 3",
    );
}

// The result supplies B while A is known only through the input. Preserve
// both across the provider interface and the call site's specialization.
const PARTIAL: &str = r#"module provider.Higher.
pub struct Envelope[A, B] { first: A, rest: List[B] }.
pack[A, B](item: A): Envelope[A, B] -> Envelope {first: item, rest: []}.
pub unboxed[T](x: T): Envelope[T, String] -> pack(x).
apply[A, B, C](x: A, f: (A) -> B): Envelope[B, C] ->
    Envelope {first: f(x), rest: []}.
pub mapped[T](x: T): Envelope[T, String] -> apply(true, (item: Bool) -> x).
"#;

#[test]
fn call_evidence_retains_empty_collection_result() {
    check(
        PARTIAL,
        "unboxed",
        "let box = unboxed(chosen); assert(box.rest == []); let answer = box.first",
    );
}

#[test]
fn call_evidence_retains_input_only_callback_parameter() {
    check(
        PARTIAL,
        "mapped",
        "let box = mapped(chosen); assert(box.rest == []); let answer = box.first",
    );
}

const LOCAL_OPTION: &str = r#"module provider.Higher.
pub struct Option[T] { payload: T }.
pub pack[T](value: T): Option[T] -> Option {payload: value}.
pub unpack[T](wrapped: Option[T]): T -> wrapped.payload.
"#;

#[test]
fn local_declaration_shadows_standard_option() {
    check(
        LOCAL_OPTION,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

const LOCAL_RESULT: &str = r#"module provider.Higher.
pub struct Result[T, E] { payload: T, note: E }.
pub pack[T](value: T): Result[T, String] -> Result {payload: value, note: "saved"}.
pub unpack[T](wrapped: Result[T, String]): T -> wrapped.payload.
"#;

#[test]
fn local_declaration_shadows_standard_result() {
    check(
        LOCAL_RESULT,
        "pack, unpack",
        "let answer = unpack(pack(chosen))",
    );
}

#[test]
fn nested_standard_option_keeps_the_provider_payload() {
    check(
        LOCAL_OPTION,
        "pack, unpack",
        "let saved = if {flag -> Some(pack(a)); _ -> None}; let answer = case saved {Some(item) -> unpack(item); None -> b}",
    );
}

#[test]
fn nested_standard_result_keeps_the_provider_payload() {
    check(
        LOCAL_RESULT,
        "pack, unpack",
        "let saved = if {flag -> Ok(pack(a)); _ -> Err(pack(b))}; let answer = case saved {Ok(item) -> unpack(item); Err(other) -> unpack(other)}",
    );
}

#[test]
fn chained_projections_keep_each_generic_owner_and_field_position() {
    check(
        HIGHER,
        "box_item, entry",
        r#"let left = entry(box_item(entry("left", chosen)), b);
        let right = entry(a, box_item(entry(chosen, "right")));
        let nested = box_item(entry(left, right));
        let answer = if {
            flag -> nested.value.key.key.value.value;
            _ -> nested.value.value.value.value.key
        }"#,
    );
}

#[test]
fn captured_record_fields_retain_their_types_across_invocations() {
    check(
        &format!(r#"{HIGHER}
pub selector[T](left: T, right: T): ((Bool) -> T) ->
    let pair = entry(box_item(left), box_item(right));
    ((pick_left: Bool) -> if {{pick_left -> pair.key.value; _ -> pair.value.value}}).
"#),
        "selector",
        "let select = selector(a, b); assert(select(true) == a); assert(select(false) == b); let answer = select(flag)",
    );
}
