use super::*;

#[test]
fn grouped_field_call_bypasses_same_named_trait_method() {
    let source = r#"
module reader_dispatch.
trait Read[Provider] {
    (reader: Provider) seek(cursor: Int): Bool.
}.
struct Reader { seek: (Int) -> Int }.
impl Read for Reader {
    (reader: Reader) seek(cursor: Int): Bool -> (reader.seek)(cursor) == 1.
}.
pub invoke(reader: Reader): Int -> (reader.seek)(1).
pub dispatch(reader: Reader): Bool -> reader.seek(1).
"#;
    let diagnostics = check_syntax_output(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let invalid = source.replace("(reader.seek)(1)", "(reader.seek)(cursor = 1)");
    assert!(check_syntax_output(&invalid).iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("function-valued fields do not accept named arguments")
    }));
}

#[test]
fn field_calls_require_callable_field_types() {
    let valid = check_syntax_output(
        "module callable_field. struct Handler { callback: (Int) -> String }. pub call(handler: Handler): String -> handler.callback(7).",
    );
    assert!(valid.is_empty(), "callable field diagnostics: {valid:?}");

    let invalid = check_syntax_output(
        "module scalar_field. struct Failure { message: String }. pub call(failure: Failure): String -> failure.message().",
    );
    assert!(
        invalid.iter().any(|diagnostic| diagnostic
            .message
            .contains("field `message` is not callable")),
        "scalar field call was not rejected: {invalid:?}"
    );
}

/// Fresh constructor variables must not capture a later field's live binding.
#[test]
fn option_of_struct_field_does_not_pollute_following_field_type() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module option_struct_field.\n\
import std.core.Option.{None, Some}.\n\
import std.core.Option.\n\
pub struct Payload { value: Int }.\n\
pub type Mode: Int = FAST = 1 | SAFE = 2.\n\
pub struct Container { payload: Option[Payload], mode: Mode }.\n\
pub build(input: Payload, mode: Mode): Container ->\n\
    Container {payload: Some(input), mode: mode}.\n\
",
        "std/core/Option.terl",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:?}");
}

#[test]
fn generic_calls_keep_unrelated_locals_across_field_orders_and_bindings() {
    let prefix = "module generic_field_scope.\nimport std.core.Option.{None, Some}.\nimport std.core.Option.\npub struct Payload { value: Int }.\npub type Mode: Int = FAST = 1 | SAFE = 2.\npub struct Container { payload: Option[Payload], mode: Mode }.\npub identity[T](value: T): T -> value.\npub build(input: Payload, mode: Mode): Container -> ";
    for body in [
        "Container {mode: mode, payload: Some(input)}.",
        "let value = Some(input); Container {payload: value, mode: mode}.",
        "let value = identity(input); Container {payload: Some(value), mode: mode}.",
    ] {
        let diagnostics = check_syntax_output_with_std_interfaces(
            &format!("{prefix}{body}"),
            "std/core/Option.terl",
        );
        assert!(diagnostics.is_empty(), "{body}: {diagnostics:?}");
    }
    let diagnostics = check_syntax_output_with_std_interfaces(
        &format!("{prefix}Container {{payload: Some(input), mode: input}}."),
        "std/core/Option.terl",
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("Mode")
                && diagnostic.message.contains("Payload")),
        "invalid field accepted: {diagnostics:?}"
    );
}

#[test]
fn fresh_generics_preserve_shared_constraints_and_independent_unbound_results() {
    let source = "module generic_scope.Main.\nimport std.core.Option.{None, Some}.\nimport std.core.Option.\npub struct Pair[T] { first: T, second: T }.\npub pair[T](left: T, right: T): Pair[T] -> Pair {first: left, second: right}.\npub independent(): {Option[Int], Option[String]} -> {None, None}.\n";
    let diagnostics = check_syntax_output_with_std_interfaces(source, "std/core/Option.terl");
    assert!(
        diagnostics.is_empty(),
        "valid shared and independent generics: {diagnostics:?}"
    );
    let invalid =
        format!("{source}\npub invalid(): Pair[Int] -> Pair {{first: 1, second: \"wrong\"}}.\n");
    let diagnostics = check_syntax_output_with_std_interfaces(&invalid, "std/core/Option.terl");
    assert!(
        !diagnostics.is_empty(),
        "shared generic field constraint was discarded"
    );
    let callbacks = check_syntax_output("module callback_scope.Main.\npub callbacks(): {(Int) -> Int, (String) -> String} -> {(value: T) -> value, (value: U) -> value}.\n");
    assert!(
        callbacks.is_empty(),
        "independent lambda variables collided: {callbacks:?}"
    );
    let callbacks = check_syntax_output("module callback_values.Main.\npub identity[T](value: T): T -> value.\npub callbacks(): {(Int) -> Int, (String) -> String} -> {identity, identity}.\n");
    assert!(
        callbacks.is_empty(),
        "independent function values collided: {callbacks:?}"
    );
}

/// Case and if results must satisfy the return annotation on every branch.
#[test]
fn syntax_output_return_annotation_checks_all_control_flow_branches() {
    for expression in [
        "case flag { true -> 1; false -> false }",
        "case flag { true -> false; false -> 1 }",
        "if { flag -> 1; _ -> false }",
        "if { flag -> false; _ -> 1 }",
    ] {
        let diagnostics = check_syntax_output(&format!(
            "module branch_return. pub inspect(flag: Bool): Int -> {expression}."
        ));
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("expected Int found") && d.message.contains("Bool")),
            "must reject mixed result {expression}: {diagnostics:?}"
        );
        let diagnostics = check_syntax_output(&format!(
            "module branch_return. pub inspect(flag: Bool): Int | Bool -> {expression}."
        ));
        assert!(
            diagnostics.is_empty(),
            "declared union {expression}: {diagnostics:?}"
        );
    }
}

/// Verifies that syntax-output boolean operators typecheck as Bool.
///
/// Inputs:
/// - A module whose function body combines `and`, `or`, and comparison
///   expressions with a `Bool` return annotation.
///
/// Output:
/// - Test passes when no type diagnostics are produced.
///
/// Transformation:
/// - Parses through the formal syntax-output path, resolves the module, and
///   typechecks the resulting expression tree.
#[test]
fn syntax_output_boolean_binary_ops_typecheck_as_bool() {
    let diagnostics = check_syntax_output(
        "\
module boolean_ops.\n\
pub decide(ready: Bool, fallback: Bool, value: Int): Bool ->\n\
    ready and value == 1 or fallback.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies that syntax-output boolean operators reject non-Bool operands.
///
/// Inputs:
/// - A module whose function body uses an `Int` as the right operand of
///   `and`.
///
/// Output:
/// - Test passes when typechecking reports a Bool operand mismatch.
///
/// Transformation:
/// - Parses through the formal syntax-output path and checks the generated
///   diagnostics for the Bool mismatch emitted by binary operator inference.
#[test]
fn syntax_output_boolean_binary_ops_require_bool_operands() {
    let diagnostics = check_syntax_output(
        "\
module boolean_ops_bad.\n\
pub decide(ready: Bool): Bool ->\n\
    ready and 1.\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("expected Bool found")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies different integer literals remain comparable through a binding.
///
/// Inputs:
/// - A local binding initialized with integer literal `0`.
/// - A second local binding initialized with integer literal `2`.
/// - Later numeric comparisons against the literal and bound value.
///
/// Output:
/// - Test passes when typechecking accepts the comparison without forcing the
///   two literal values to unify exactly.
///
/// Transformation:
/// - Locks comparison typing to widen literal integers for comparison while
///   preserving exact literal types for pattern matching.
#[test]
fn syntax_output_accepts_bound_integer_literal_comparison() {
    let diagnostics = check_syntax_output(
        "\
module literal_comparison.\n\
\n\
pub decide(): Bool ->\n\
    let a = 0; let b = 2; if { a > 1 -> true; b > a -> true; _ -> false }.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies unresolved qualified calls fail during typechecking.
///
/// Inputs:
/// - A module that calls `Other.test()` without importing or defining
///   `Other`.
///
/// Output:
/// - Test passes when the typechecker reports the missing module.
///
/// Transformation:
/// - Locks the compiler contract that backend targets must not receive
///   unresolved qualified calls that would become target-specific runtime
///   failures.
#[test]
fn syntax_output_rejects_unresolved_qualified_call_module() {
    let diagnostics = check_syntax_output(
        "\
module missing_remote_call.\n\
\n\
pub main(): Unit ->\n\
    Other.test().\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("cannot resolve module `Other` for call `Other.test/0`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies local private struct fields can be accessed with `#`.
#[test]
fn syntax_output_accepts_local_private_struct_field_access() {
    let diagnostics = check_syntax_output(
        "\
module private_field_access.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub email(user: User): String ->\n\
    user.#email.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies private struct fields require private access spelling.
#[test]
fn syntax_output_rejects_bare_access_to_private_struct_field() {
    let diagnostics = check_syntax_output(
        "\
module private_field_access_bad.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub email(user: User): String ->\n\
    user.email.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("private field email on struct User must be accessed as #email")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies local private struct fields can be updated with `#`.
#[test]
fn syntax_output_accepts_local_private_struct_field_update() {
    let diagnostics = check_syntax_output(
        "\
module private_field_update.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub update(user: User): User ->\n\
    User { #email: \"next@example.com\" }.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies private struct field updates require private spelling.
#[test]
fn syntax_output_rejects_bare_update_to_private_struct_field() {
    let diagnostics = check_syntax_output(
        "\
module private_field_update_bad.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub update(user: User): User ->\n\
    User { email: \"next@example.com\" }.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("private field email on struct User must be accessed as #email")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies local private struct fields can be pattern matched with `#`.
#[test]
fn syntax_output_accepts_local_private_struct_field_pattern() {
    let diagnostics = check_syntax_output(
        "\
module private_field_pattern.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub read(user: User): String ->\n\
    case user {\n\
      User { #email: email } -> email\n\
    }.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies private struct field patterns require private spelling.
#[test]
fn syntax_output_rejects_bare_pattern_for_private_struct_field() {
    let diagnostics = check_syntax_output(
        "\
module private_field_pattern_bad.\n\
\n\
pub struct User {\n\
    #email: String\n\
}.\n\
\n\
pub read(user: User): String ->\n\
    case user {\n\
      User { email: email } -> email\n\
    }.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("private field email on struct User must be accessed as #email")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies local type-alias constructor calls accept tuple field labels.
///
/// Inputs:
/// - A transparent alias `Pair = {Atom["pair"], left: Int, right: Int}`.
/// - A constructor call using out-of-order named arguments.
///
/// Output:
/// - Test passes when typechecking accepts the call.
///
/// Transformation:
/// - Exercises alias-derived constructor schemes that retain source tuple
///   labels after the runtime tuple type erases those labels.
#[test]
fn syntax_output_accepts_alias_constructor_field_labels() {
    let diagnostics = check_syntax_output(
        "\
module alias_constructor_field_labels.\n\
pub type Pair = {Atom[\"pair\"], left: Int, right: Int}.\n\
pub make(): Dynamic ->\n\
    Pair(right = 2, left = 1).\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies local type-alias constructor calls reject unknown field labels.
///
/// Inputs:
/// - A transparent alias `Pair = {Atom["pair"], left: Int, right: Int}`.
/// - A constructor call using an unknown named argument.
///
/// Output:
/// - Test passes when typechecking reports an unknown named argument on the
///   source constructor call.
///
/// Transformation:
/// - Routes alias constructor labels through the shared named-argument
///   validator used by ordinary constructor declarations.
#[test]
fn syntax_output_rejects_unknown_alias_constructor_field_label() {
    let diagnostics = check_syntax_output(
        "\
module alias_constructor_bad_field_label.\n\
pub type Pair = {Atom[\"pair\"], left: Int, right: Int}.\n\
pub make(): Dynamic ->\n\
    Pair(first = 1, right = 2).\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diag| { diag.message == "unknown named argument `first` for call to `Pair`" }),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported type-alias constructor calls preserve field labels.
///
/// Inputs:
/// - A provider interface exporting `Ok[T] = {Atom["ok"], value: T}`.
/// - A consumer importing `Ok` and calling it with `value = 1`.
///
/// Output:
/// - Test passes when the imported alias constructor accepts its field label.
///
/// Transformation:
/// - Confirms interface-derived aliases retain constructor parameter names
///   across module boundaries for selected imports.
#[test]
fn syntax_output_accepts_imported_alias_constructor_field_labels() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_alias_constructor_field_labels.\n\
import result.{Ok}.\n\
pub make(): Dynamic ->\n\
    Ok(value = 1).\n\
",
        "\
module result.\n\
pub type Ok[T] = {Atom[\"ok\"], value: T}.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn syntax_output_checks_unary_expr_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_unary_expr.\n\
pub flip(flag: Bool): Bool ->\n\
    not flag.\n\
pub negate(value: Int): Int ->\n\
    -value.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies assignment-compatible casts typecheck without conversion errors.
///
/// Inputs:
/// - A module using literal widening and a local type alias with `as`.
///
/// Output:
/// - Test passes when no diagnostics are produced.
///
/// Transformation:
/// - Parses source through the formal syntax-output path and proves the
///   typechecker accepts casts that require no runtime conversion after alias
///   expansion.
#[test]
fn syntax_output_accepts_assignable_casts_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_cast_assignable.\n\
\n\
pub type UserId = Int.\n\
\n\
pub literal(): Int ->\n\
    1 as Int.\n\
\n\
pub alias(id: UserId): Int ->\n\
    id as Int.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies unsupported casts still require explicit conversion semantics.
///
/// Inputs:
/// - A module attempting to cast a `String` value to `Int`.
///
/// Output:
/// - Test passes when typechecking reports the stable trait-backed conversion
///   diagnostic.
///
/// Transformation:
/// - Confirms `as` does not silently become an unchecked backend cast when the
///   source type is not already assignment-compatible with the target type.
#[test]
fn syntax_output_rejects_unproven_casts_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_cast_unproven.\n\
\n\
pub value(text: String): Int ->\n\
    text as Int.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| {
            diag.message
                .contains("cast from Binary to Int requires trait-backed conversion")
        }),
        "expected cast conversion diagnostic, got {:?}",
        diagnostics
    );
}

/// Verifies explicit conversion conformances satisfy non-assignable casts.
///
/// Inputs:
/// - A module declaring `Convertable[From, To]`, an explicit
///   `Convertable[String, Int] for Int` implementation, and a cast from
///   `String` to `Int`.
///
/// Output:
/// - Test passes when the cast no longer reports the unsupported conversion
///   diagnostic.
///
/// Transformation:
/// - Parses through the formal syntax-output path and confirms `as` conversion
///   proof reuses the same trait conformance table as ordinary generic bounds.
#[test]
fn syntax_output_accepts_trait_backed_casts_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_cast_convertable.\n\
\n\
pub trait Convertable[From, To] {\n\
    convert(value: From): To.\n\
}.\n\
\n\
pub impl Convertable[String, Int] for Int {\n\
    convert(value: String): Int ->\n\
        1.\n\
}.\n\
\n\
pub value(text: String): Int ->\n\
    text as Int.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn syntax_output_checks_if_expr_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_if_expr.\n\
pub choose(flag: Bool): Int ->\n\
    if {\n\
        flag -> 1;\n\
        true -> 0\n\
    }.\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn syntax_output_binds_list_comprehension_patterns_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_list_patterns.\n\
pub inc_all(values: List[Int]): List[Int] ->\n\
    [x + 1 | x <- values].\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn syntax_output_accepts_stacked_list_comprehension_filters_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module syntax_list_stacked_filters.\n\
pub values(items: List[Int]): List[Int] ->\n\
    [x | x <- items, x > 0, x < 10].\n\
",
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn shared_generic_arguments_keep_the_full_union_in_either_order() {
    let diagnostics = check_syntax_output(
        "module shared_generic. pub type Left. pub type Right. \
         pub type Choice = Left | Right. \
         pub same[A](left: A, right: A): Bool -> left == right. \
         pub check(value: Choice): Bool -> same(Left, value) and same(value, Left).",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    for expression in ["same(1, true)", "same[Int](1, true)"] {
        let diagnostics = check_syntax_output(&format!(
            "module shared_generic_negative. \
             pub same[A](left: A, right: A): Bool -> left == right. \
             pub check(): Bool -> {expression}."
        ));
        assert!(!diagnostics.is_empty(), "must reject {expression}");
    }
}
