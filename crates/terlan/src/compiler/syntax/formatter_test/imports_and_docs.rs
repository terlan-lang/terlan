use super::super::{format_module, format_source_module};
use crate::terlan_syntax::parse_module;

/// Verifies block documentation is emitted with canonical marker spacing.
///
/// Inputs:
/// - A source module containing a TypeDoc-style block where body lines are
///   written as `*Text` instead of `* Text`.
///
/// Output:
/// - Formatted source preserving the doc block with one space after each body
///   marker.
///
/// Transformation:
/// - Parses documentation through the lexer-normalized doc metadata and renders
///   it back as canonical `/** ... */` formatter output.
#[test]
pub(super) fn formatter_normalizes_doc_block_marker_spacing() {
    let output = format_source_module(
        r#"
module doc_spacing_fmt.

/**
 *Core boolean conformance helpers.
 *@param value input value.
 *@returns canonical bool.
 */
pub value(value: Bool): Bool ->
    value.

/** One-line documentation. */
pub one_line(): Bool -> true.
"#,
    )
    .expect("source with doc block should format");

    assert!(output.contains(" * Core boolean conformance helpers."));
    assert!(output.contains(" * @param value input value."));
    assert!(output.contains(" * @returns canonical bool."));
    assert!(!output.contains("*Core boolean"));
    assert!(!output.contains("*@param"));
    assert!(!output.contains("*@returns"));
    assert!(output.contains(" * One-line documentation.\n"));
    assert!(!output.contains(" * One-line documentation. \n"));
}

/// Verifies wildcard imports use the braced selector form after formatting.
///
/// Inputs:
/// - Canonical braced wildcard import syntax.
///
/// Output:
/// - Canonical import source using `.{*}.`.
///
/// Transformation:
/// - Renders the stable wildcard import selector form so the declaration
///   terminator stays visually clear.
#[test]
pub(super) fn formatter_preserves_braced_wildcard_imports() {
    let output = format_source_module(
        r#"
module wildcard_import_fmt.

import test.Other.{*}.

pub main(): Int -> 1.
"#,
    )
    .expect("format wildcard import");

    assert!(output.contains("import test.Other.{*}."));
    assert!(!output.contains("import test.Other.*."));
}

/// Verifies declaration annotations are preserved by source formatting.
///
/// Inputs:
/// - A module with a marker `@test` annotation and a metadata annotation.
///
/// Output:
/// - Formatted source containing both annotations before their declarations.
///
/// Transformation:
/// - Exercises the formatter's declaration/annotation pairing so directory
///   formatting cannot silently remove test or target metadata.
#[test]
pub(super) fn formatter_preserves_declaration_annotations() {
    let output = format_source_module(
        r#"
module annotation_fmt.

@test
pub parses_float(): Bool ->
    1.0 == 1.0.

@target.vm {process_mailbox: true}
pub timeout(): Int ->
    1.
"#,
    )
    .expect("format annotated source");

    assert!(output.contains("@test\npub parses_float(): Bool ->"));
    assert!(output.contains("@target.vm"));
    assert!(output.contains("process_mailbox"));
    assert!(output.contains("true"));
    assert!(output.contains("}\npub timeout(): Int ->"));
}

/// Verifies formatter output organizes imports alphabetically.
///
/// Inputs:
/// - A source module with imports in non-alphabetical order.
///
/// Output:
/// - Formatted source whose import declarations are sorted by canonical import
///   text before ordinary declarations.
///
/// Transformation:
/// - Parses and formats the module, then compares the emitted import line order
///   after wildcard spelling has been canonicalized.
#[test]
pub(super) fn formatter_sorts_imports_alphabetically() {
    let output = format_source_module(
        r#"
module sorted_import_fmt.

import std.io.Console.{println}.
import app.z.Zed.
import app.alpha.Alpha.
import app.middle.Tools.{*}.

pub main(): Int -> 1.
"#,
    )
    .expect("format sorted imports");

    let import_lines = output
        .lines()
        .filter(|line| line.starts_with("import "))
        .collect::<Vec<_>>();
    let mut sorted_import_lines = import_lines.clone();
    sorted_import_lines.sort();
    assert_eq!(import_lines, sorted_import_lines);
    assert_eq!(import_lines.first(), Some(&"import app.alpha.Alpha."));
    assert_eq!(
        import_lines.last(),
        Some(&"import std.io.Console.{println}.")
    );
}

/// Verifies formatter sorts and deduplicates all imports.
///
/// Inputs:
/// - A source module with repeated imports in mixed order.
///
/// Output:
/// - Formatted source with a single alphabetized import group.
///
/// Transformation:
/// - Parses and formats the module, then checks both import group ordering and
///   deduplication and a single alphabetized import group.
#[test]
pub(super) fn formatter_sorts_and_deduplicates_all_imports() {
    let output = format_source_module(
        r#"
module sorted_type_import_fmt.

import app.zeta.Zeta.
import app.beta.Beta.
import app.alpha.Alpha.
import app.alpha.Alpha.

pub main(): Int -> 1.
"#,
    )
    .expect("format sorted type imports");

    let import_lines = output
        .lines()
        .filter(|line| line.starts_with("import"))
        .collect::<Vec<_>>();
    assert_eq!(
        import_lines,
        vec![
            "import app.alpha.Alpha.",
            "import app.beta.Beta.",
            "import app.zeta.Zeta.",
        ]
    );
    assert!(output.contains("import app.alpha.Alpha.\nimport app.beta.Beta."));
    assert!(output.contains("import app.beta.Beta.\nimport app.zeta.Zeta."));
}

/// Verifies formatter keeps import groups dense and alphabetized.
///
/// Inputs:
/// - A source module with selected imports and module imports in mixed
///   order.
///
/// Output:
/// - Formatted source with one dense, alphabetized group of imports.
///
/// Transformation:
/// - Parses and formats the module, asserting canonical import spelling and
///   group spacing so fmt enforces std import layout instead of relying on
///   manual cleanup.
#[test]
pub(super) fn formatter_groups_imports_without_extra_blank_lines() {
    let output = format_source_module(
        r#"
module grouped_import_fmt.

import std.collections.Map.
import std.collections.Set.
import std.collections.Enumerable.{Enumerable}.
import std.collections.List.
import std.collections.List.

pub main(): Int -> 1.
"#,
    )
    .expect("format grouped imports");

    assert!(output.contains("import std.collections.Enumerable.{Enumerable}.\nimport std.collections.{List, Map, Set}."), "{output}");
    assert!(!output.contains("import std.collections.{Enumerable, List, Map, Set}."));
}

/// Verifies case formatting keeps simple branch bodies compact and expands
/// nested case bodies.
///
/// Inputs:
/// - A function whose outer `case` contains one nested `case`.
///
/// Output:
/// - Formatted source with outer clauses indented one level, short branch
///   bodies on one line, and the nested `case` body expanded below `->`.
///
/// Transformation:
/// - Locks formatter behavior for pattern-heavy std functions so source
///   readability is owned by `terlc fmt`, not manual cleanup.
#[test]
pub(super) fn formatter_formats_nested_case_with_compact_short_branches() {
    let output = format_source_module(
        r#"
module nested_case_fmt.

pub filter_iterator(iterator: Iterator[T], predicate: (T) -> Bool): List[T] ->
    case Iterator.next(iterator) {
    Some({value: value, next: next}) -> case predicate(value) {
        true -> [value | filter_iterator(next, predicate)];
        false -> filter_iterator(next, predicate)
        };
    None -> []
    }.
"#,
    )
    .expect("format nested case");

    assert!(output.contains(
        "case Iterator.next(iterator) {\n        Some({value: value, next: next}) ->\n            case predicate(value) {\n                true -> [value | filter_iterator(next, predicate)];\n                false -> filter_iterator(next, predicate)\n            };\n        None -> []\n    }."
    ));
    assert!(!output.contains("-> case predicate"));
    assert!(!output.contains("\n    Some({value: value, next: next}) -> case"));
}

/// Verifies formatter collapses imports sharing a module prefix.
///
/// Inputs:
/// - A std.collections-shaped import block with imports that
///   share the same module prefix.
///
/// Output:
/// - One selected import per module prefix.
///
/// Transformation:
/// - Merges compatible module imports after promotion and before final import
///   ordering so std source and generated tests cannot drift into repeated
///   single-symbol import lines.
#[test]
pub(super) fn formatter_collapses_imports_by_module_prefix() {
    let output = format_source_module(
        r#"
module collapsed_import_fmt.

import std.collections.Iterator.
import std.collections.List.
import std.collections.Map.
import std.collections.Set.
import std.core.Option.{None, Some}.
import std.core.Unit.{Unit}.
import std.collections.List.
import std.collections.Map.
import std.collections.Set.

pub main(): Int -> 1.
"#,
    )
    .expect("format collapsed imports");

    assert!(output.contains(
        "import std.collections.{Iterator, List, Map, Set}.\nimport std.core.Option.{None, Some}.\nimport std.core.Unit."
    ));
    assert!(!output.contains("import std.collections.Iterator."));
    assert!(!output.contains("import std.collections.List."));
    assert!(!output.contains("import std.collections.Map."));
}

/// Selected sibling types retain their provider paths and import scope.
#[test]
pub(super) fn formatter_preserves_default_selected_sibling_imports() {
    let output = format_source_module(
        r#"
module sibling_default_import_fmt.

import std.collections.Enumerable.{Enumerable}.
import std.collections.List.{List}.
import std.collections.Map.{Map}.
import std.collections.Set.{Set}.

pub main(): Int -> 1.
"#,
    )
    .expect("format default selected sibling imports");

    assert!(!output.contains("import std.collections.{Enumerable, List, Map, Set}."));
    for name in ["Enumerable", "List", "Map", "Set"] {
        assert!(
            output.contains(&format!("import std.collections.{name}.{{{name}}}.")),
            "{output}"
        );
    }
}

/// Formatting must preserve provider identities in exported callback types.
#[test]
pub(super) fn formatter_preserves_selected_type_interface_identity() {
    let source = r#"
module callback_types.
import std.http.Request.{Request}.
import std.http.Response.{Response}.
pub type Handler = (Request) -> Response.
pub type Respond = {Atom["respond"], response: Response}.
pub handle(request: Request, callback: Handler): Response -> callback(request).
"#;
    let interface = |text| {
        let module = crate::terlan_syntax::parse_module_as_syntax_output(text)
            .expect("parse callback types");
        crate::terlan_hir::syntax_module_output_to_interface(&module).to_terlan_interface_text()
    };
    let expected = interface(source);
    assert!(expected.contains("pub type Handler =\n    (std.http.Request) -> std.http.Response."));
    assert!(expected
        .contains("pub handle(request: std.http.Request, callback: Handler): std.http.Response."));
    let formatted = format_source_module(source).expect("format callback types");
    assert_eq!(interface(&formatted), expected);
    assert_eq!(format_source_module(&formatted).unwrap(), formatted);
}

/// Verifies multi-field structs keep explicit field separators.
///
/// Inputs:
/// - A source module with a struct containing adjacent fields.
///
/// Output:
/// - Formatted source with commas between fields.
///
/// Transformation:
/// - Keeps formatter output parse-stable so subsequent fmt runs cannot merge
///   `code: Atom` and `message: String` into one field annotation.
#[test]
pub(super) fn formatter_separates_multi_field_struct_fields() {
    let output = format_source_module(
        r#"
module struct_field_separator_fmt.

pub struct Error {
    code: Atom,
    message: String
}.
"#,
    )
    .expect("format multi-field struct");

    assert!(output.contains("pub struct Error {\n    code: Atom,\n    message: String,\n}."));
    assert!(!output.contains("code: Atom message"));
}

/// Verifies repeated direct type mappings are promoted to type imports.
///
/// Inputs:
/// - A generated-test-shaped module using `std.js.Number.JsNumber` in multiple
///   type positions.
///
/// Output:
/// - Formatted source imports `JsNumber` once and rewrites the repeated direct
///   type references to the local type name.
///
/// Transformation:
/// - Exercises formatter normalization for generated std.js tests so direct
///   mapped types do not remain noisy after two or more uses.
#[test]
pub(super) fn formatter_promotes_repeated_direct_type_mappings_to_type_imports() {
    let output = format_source_module(
        r#"
module direct_type_import_fmt.

import std.js.ArrayBuffer.{ArrayBuffer}.

pub byte_length_typechecks(receiver: ArrayBuffer): std.js.Number.JsNumber ->
    receiver.byte_length().

pub slice_typechecks(receiver: ArrayBuffer, begin: std.js.Number.JsNumber, end: std.js.Number.JsNumber): ArrayBuffer ->
    receiver.slice(begin, end).
"#,
    )
    .expect("format repeated direct type mappings");

    assert!(output
        .contains("import std.js.ArrayBuffer.{ArrayBuffer}.\nimport std.js.Number.{JsNumber}."));
    assert!(output.contains("pub byte_length_typechecks(receiver: ArrayBuffer): JsNumber ->"));
    assert!(output.contains(
        "pub slice_typechecks(receiver: ArrayBuffer, begin: JsNumber, end: JsNumber): ArrayBuffer ->"
    ));
    assert!(!output.contains("std.js.Number.JsNumber"));
}

#[test]
fn formatter_preserves_qualified_types_shadowed_by_generics() {
    for source in [
        "module example.Factory.
         pub type Factory[Payload] = {external.Payload[Payload], external.Payload[Payload]}.",
        "module example.Store.
         pub struct Store[Payload] { a: external.Payload[Payload], b: external.Payload[Payload] }.",
        "module example.Identity.
         pub identity[Payload](x: external.Payload[Payload]): external.Payload[Payload] -> x.",
        "module example.Source.
         pub trait Source[Payload] {
             (s: Payload) read(x: external.Payload[Payload]): external.Payload[Payload].
         }.",
    ] {
        let output = format_source_module(source).expect("format generic declaration");
        assert_eq!(
            output.matches("external.Payload[Payload]").count(),
            2,
            "{output}"
        );
        assert_eq!(format_source_module(&output).unwrap(), output);
    }
}

#[test]
pub(super) fn formatter_preserves_qualified_types_with_the_same_leaf_name() {
    let output = crate::terlan_syntax::format_interface_source_module(
        "module host.ScopeAlias.
         pub first(value: host.first.Scope): host.first.Scope.
         pub second(value: host.second.Scope): host.second.Scope.",
    )
    .expect("format both scope types");
    assert!(output.contains("import host.first.{Scope}."));
    assert!(output.contains("pub second(value: host.second.Scope): host.second.Scope."));
    assert!(!output.contains("import host.second.{Scope}."));
}

/// Verifies repeated fully-qualified value calls are promoted to imports.
///
/// Inputs:
/// - A std-test-shaped module that repeats `std.test.Test.assert_equal`.
///
/// Output:
/// - Formatted source imports `assert_equal` once and rewrites repeated direct
///   calls to the selected local function.
///
/// Transformation:
/// - Exercises formatter normalization for repeated std test assertions so
///   test files do not keep noisy fully-qualified assertion calls.
#[test]
pub(super) fn formatter_promotes_repeated_direct_value_calls_to_imports() {
    let output = format_source_module(
        r#"
module direct_value_import_fmt.

@test
pub one(): Bool ->
    std.test.Test.assert_equal(1, 1).

@test
pub two(): Bool ->
    std.test.Test.assert_equal(2, 2).
"#,
    )
    .expect("format repeated direct value calls");

    assert!(output.contains("import std.test.Test.{assert_equal}."));
    assert!(output.contains("pub one(): Bool ->\n    assert_equal(1, 1)."));
    assert!(output.contains("pub two(): Bool ->\n    assert_equal(2, 2)."));
    assert!(!output.contains("std.test.Test.assert_equal"));
}

/// Verifies direct calls join an existing selected import from the same module.
///
/// Inputs:
/// - A std-test-shaped module importing `assert_equal` and using
///   `std.test.Test.assert` once.
///
/// Output:
/// - Formatted source imports both functions in one sorted selected import and
///   rewrites the direct call to `assert(...)`.
///
/// Transformation:
/// - Promotes direct calls from a module that already has a selected value
///   import, even when the direct call appears only once.
#[test]
pub(super) fn formatter_promotes_direct_value_call_next_to_existing_selected_import() {
    let output = format_source_module(
        r#"
module selected_value_import_fmt.

import std.test.Test.{assert_equal}.

@test
pub one(): Bool ->
    std.test.Test.assert(1 == 1).

@test
pub two(): Bool ->
    assert_equal(2, 2).
"#,
    )
    .expect("format direct call next to selected import");

    assert!(output.contains("import std.test.Test.{assert, assert_equal}."));
    assert!(output.contains("pub one(): Bool ->\n    assert(1 == 1)."));
    assert!(output.contains("pub two(): Bool ->\n    assert_equal(2, 2)."));
    assert!(!output.contains("std.test.Test.assert("));
}

/// Verifies nested first-argument module calls are preserved by the formatter.
///
/// Inputs:
/// - A nested traversal call where the inner call result is the first argument
///   to the outer call.
///
/// Output:
/// - Canonical formatter output that keeps the nested call shape.
///
/// Transformation:
/// - Keeps semantic call rewriting out of `terlc fmt`.
#[test]
pub(super) fn formatter_preserves_nested_module_calls_without_call_rewriting() {
    let output = format_source_module(
        r#"
module nested_call_fmt.

pub main(collection: Set[Int], cb: (Int) -> Unit): Unit ->
    Iterator.each(Set.iterator(collection), cb).
"#,
    )
    .expect("format nested module call");

    assert!(output.contains(
        "pub main(collection: Set[Int], cb: (Int) -> Unit): Unit ->\n    Iterator.each(Set.iterator(collection), cb)."
    ));
}

/// Verifies receiver calls inside nested calls are preserved.
///
/// Inputs:
/// - A nested call whose first argument is a receiver call.
///
/// Output:
/// - Formatter output that keeps the nested receiver call shape.
///
/// Transformation:
/// - Keeps receiver-call call rewriting out of `terlc fmt`; lint owns
///   any later safe rewrite.
#[test]
pub(super) fn formatter_preserves_nested_receiver_calls_without_call_rewriting() {
    let output = format_source_module(
        r#"
module receiver_call_fmt.

pub main(list: List[Int], cb: (Int) -> Unit): Unit ->
    Iterator.each(list.iterator(), cb).
"#,
    )
    .expect("format nested receiver call");

    assert!(output.contains(
        "pub main(list: List[Int], cb: (Int) -> Unit): Unit ->\n    Iterator.each(list.iterator(), cb)."
    ));
}

/// Verifies selected imports do not trigger call rewriting.
///
/// Inputs:
/// - A selected value import used by the inner call of a nested traversal.
///
/// Output:
/// - Import remains canonical and the nested call shape is preserved.
///
/// Transformation:
/// - Ensures import normalization does not smuggle semantic call rewrites back
///   into the formatter pass.
#[test]
pub(super) fn formatter_preserves_nested_selected_import_calls_without_call_rewriting() {
    let output = format_source_module(
        r#"
module selected_import_call_fmt.

import std.collections.Set.{iterator}.

pub main(collection: Set[Int], cb: (Int) -> Unit): Unit ->
    Iterator.each(iterator(collection), cb).
"#,
    )
    .expect("format selected import call");

    assert!(output.contains("import std.collections.Set.{iterator}."));
    assert!(output.contains(
        "pub main(collection: Set[Int], cb: (Int) -> Unit): Unit ->\n    Iterator.each(iterator(collection), cb)."
    ));
}

/// Verifies named arguments retain their explicit call shape.
///
/// Inputs:
/// - A nested call whose outer call has named arguments.
///
/// Output:
/// - Formatter output preserves the nested call shape.
///
/// Transformation:
/// - Guards against rewrites that could obscure named-argument meaning.
#[test]
pub(super) fn formatter_does_not_promote_named_argument_calls_to_nested_chain() {
    let output = format_source_module(
        r#"
module named_arg_call_fmt.

pub main(response: Response): Response ->
    Response.cookie(response, name = "session", value = "abc").
"#,
    )
    .expect("format named argument candidate");

    assert!(output.contains(
        "pub main(response: Response): Response ->\n    Response.cookie(response, name = \"session\", value = \"abc\")."
    ));
}

/// Verifies function-value calls retain their explicit call shape.
///
/// Inputs:
/// - A function-value call whose argument is a nested module call.
///
/// Output:
/// - Formatter output preserves the function-value call shape.
///
/// Transformation:
/// - Keeps `callee(arg)` distinct from normal module/local calls because its
///   invocation semantics are intentionally explicit.
#[test]
pub(super) fn formatter_does_not_promote_function_value_calls_to_nested_chain() {
    let output = format_source_module(
        r#"
module function_value_call_fmt.

pub main(collection: Set[Int], runner: (Iterator[Int]) -> Unit): Unit ->
    runner(Set.iterator(collection)).
"#,
    )
    .expect("format function-value candidate");

    assert!(output.contains(
        "pub main(collection: Set[Int], runner: (Iterator[Int]) -> Unit): Unit ->\n    runner(Set.iterator(collection))."
    ));
}

/// Verifies promotion does not leak into ordinary call argument lists.
///
/// Inputs:
/// - A nested call chain used as the second argument to another call.
///
/// Output:
/// - Formatter output keeps the argument inline instead of emitting a multiline
///   nested expression inside the argument list.
///
/// Transformation:
/// - Restricts call rewriting to statement/body contexts where multiline call
///   layout is syntactically clear.
#[test]
pub(super) fn formatter_does_not_promote_nested_call_arguments_to_nested_chain() {
    let output = format_source_module(
        r#"
module nested_argument_call_fmt.

pub main(collection: Set[Int], label: String): Unit ->
    Debug.log(label, Iterator.each(Set.iterator(collection), cb)).
"#,
    )
    .expect("format nested argument candidate");

    assert!(output.contains(
        "pub main(collection: Set[Int], label: String): Unit ->\n    Debug.log(label, Iterator.each(Set.iterator(collection), cb))."
    ));
}

/// Verifies formatter preserves callable generics and type delimiter spacing.
///
/// Inputs:
/// - An Enumerable-shaped trait and implementation with method-level generic
///   parameters and nested generic type expressions.
///
/// Output:
/// - Formatted source that keeps `[U]` on callable names and does not introduce
///   spaces before commas or closing delimiters in types.
///
/// Transformation:
/// - Parses and formats generic trait/method declarations so directory fmt
///   cannot corrupt std collection signatures.
#[test]
pub(super) fn formatter_preserves_generic_callable_signatures() {
    let output = format_source_module(
        r#"
module generic_callable_fmt.

import std.collections.List.
import std.collections.Map.
import std.core.Unit.{Unit}.

pub type Step[T] =
    {value: T, next: List[T]}.

pub trait Enumerable[C[_]] {
    update[T](mut collection: C[T], value: T): Unit.
    map[T, U](collection: C[T], cb: (T) -> U): C[U].
    fold[T, U](collection: C[T], initial: U, reducer: (U, T) -> U): U.
}.

pub impl Enumerable[List] for List {
    map[U](collection: List[T], cb: (T) -> U): List[U] ->
        List().
    fold[U](collection: List[T], initial: U, reducer: (U, T) -> U): U ->
        initial.
}.
"#,
    )
    .expect("format generic callable signatures");

    assert!(output.contains("pub type Step[T] = {value: T, next: List[T]}."));
    assert!(output.contains("pub trait Enumerable[C[_]]"));
    assert!(output.contains("update[T](mut collection: C[T], value: T): Unit."));
    assert!(output.contains("map[T, U](collection: C[T], cb: (T) -> U): C[U]."));
    assert!(output.contains("fold[T, U](collection: C[T], initial: U, reducer: (U, T) -> U): U."));
    assert!(output.contains("pub impl Enumerable[List] for List"));
    assert!(output.contains("map[U](collection: List[T], cb: (T) -> U): List[U] ->"));
    assert!(output.contains("fold[U](collection: List[T], initial: U, reducer: (U, T) -> U): U ->"));
    assert!(!output.contains("T )"));
    assert!(!output.contains("K ,"));
    assert!(!output.contains("V }"));
    assert!(!output.contains("value :"));
}

/// Verifies canonical formatting preserves callable trait constraints.
///
/// Inputs:
/// - A free function, receiver method, trait method, and implementation method
///   with declaration-head constraints.
///
/// Output:
/// - Canonical source retaining every constraint list in its original callable
///   position.
///
/// Transformation:
/// - Round-trips all callable declaration forms so formatting cannot erase
///   typechecking evidence from source or generated standard interfaces.
#[test]
pub(super) fn formatter_preserves_callable_head_constraints() {
    let source = r#"
module callable_bounds_fmt.

pub struct User {
    name: String
}.

pub trait Show[T] {
    show[A: Eq[A]](value: A): String.
}.

pub debug[A: Show[A] + Eq[A]](value: A): String ->
    Show.show(value).

pub (user: User) label[A: Show[A]](value: A): String ->
    Show.show(value).

pub impl Show[User] for User {
    show[A: Eq[A]](value: A): String ->
        "user".
}.
"#;

    let output = format_source_module(source).expect("format callable constraint lists");

    assert!(output.contains("show[A: Eq[A]](value: A): String."));
    assert!(output.contains("pub debug[A: Show[A] + Eq[A]](value: A): String ->"));
    assert!(output.contains("pub (user: User) label[A: Show[A]](value: A): String ->"));
    assert!(output.contains("show[A: Eq[A]](value: A): String ->"));
    let reparsed = parse_module(&output).expect("reparse formatted callable constraint lists");
    assert_eq!(format_module(&reparsed), output);
}

/// Verifies structural implications retain their canonical generic-parameter
/// spelling through formatting.
#[test]
pub(super) fn formatter_preserves_structural_generic_implication() {
    let output = format_source_module(
        r#"
module implication_fmt.

pub display_name[T=>{name:String,profile:{title:String}}](value: T): String ->
    value.name.
"#,
    )
    .expect("format structural generic implication");

    assert!(output.contains(
        "pub display_name[T => {name: String, profile: {title: String}}](value: T): String ->"
    ));
}

/// Verifies implication-constrained generic structs use the canonical spacing
/// shared by every generic parameter list.
#[test]
pub(super) fn formatter_preserves_structural_generic_struct_implication() {
    let output = format_source_module(
        r#"
module struct_implication_fmt.

pub struct Page[T=>{title:String}] {
    model: T
}.
"#,
    )
    .expect("format generic struct implication");

    assert!(output.contains("pub struct Page[T => {title: String}] {"));
    assert!(output.contains("    model: T"));
}

#[test]
pub(super) fn formatter_merges_type_and_constructor_selections() {
    let output = format_source_module(
        "module imports.\nimport std.core.Result.{Result}.\nimport std.core.Result.{Err, Ok}.\nimport std.core.Result.{Ok}.\npub main(): Int -> 1.\n",
    ).expect("format unified imports");
    let imports = output
        .lines()
        .filter(|line| line.starts_with("import "))
        .collect::<Vec<_>>();
    assert_eq!(imports, ["import std.core.Result.{Err, Ok, Result}."]);
    assert_eq!(format_source_module(&output).unwrap(), output);
}

#[test]
pub(super) fn formatter_deduplicates_shared_request_response_imports() {
    let output = format_source_module(
        "module imports.\nimport std.http.{Request, Response}.\nimport std.http.{Request, Response}.\npub main(): Int -> 1.\n",
    ).expect("format unified imports");
    assert_eq!(
        output
            .matches("import std.http.{Request, Response}.")
            .count(),
        1
    );
}

#[test]
fn empty_modules_end_after_the_header() {
    for source in [
        "module demo.\n",
        "import std.core.String.\n\n/**\n * Demo\n */\nmodule demo.\n",
    ] {
        let formatted = format_source_module(source).unwrap();
        assert_eq!(formatted, source);
        assert_eq!(format_source_module(&formatted).unwrap(), formatted);
    }
}
