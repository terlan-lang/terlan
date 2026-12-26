use super::*;

#[test]
fn concrete_required_fields_survive_an_unrelated_argument_bound() {
    let source = r#"module probe.Use.
import probe.Service.{Service, titled as render, defaults as render}.
pub invalid(value: Service[{ready: Bool}]): String -> value.render("item").
"#;
    let provider = r#"module probe.Service.
import std.js.Record.{NoRequiredFields}.
pub opaque type Service[E].
pub (value: Service[E]) titled[T => {title: String}](item: T): String -> item.title.
pub (value: Service[E]) defaults[E: NoRequiredFields[E]](item: String): String -> item.
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0].message.contains(
            "`render` requires a JavaScript record with no required fields, found #{ready: Bool}"
        ),
        "{diagnostics:?}"
    );
}

#[test]
fn record_key_overload_does_not_hide_the_argument_contract() {
    let source = r#"module probe.Use.
import probe.Service.{Service, titled as render, by_key as render}.
pub invalid(value: Service[{ready: Bool}]): String -> value.render({name: "Ada"}).
"#;
    let provider = r#"module probe.Service.
import std.js.Record.{StringKey}.
pub opaque type Service[E].
pub (value: Service[E]) titled[T => {title: String}](item: T): String -> item.title.
pub (value: Service[E]) by_key[K, E: StringKey[E, K]](item: K): String -> "selected".
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert!(
        diagnostic
            .message
            .contains("unproven_implication: `render` requires field `title`"),
        "{diagnostic:?}"
    );
    assert_eq!(
        &source[diagnostic.span.start..diagnostic.span.end],
        r#"{name: "Ada"}"#
    );
}

#[test]
fn missing_event_key_precedes_unresolved_payload_evidence() {
    let diagnostics = check_syntax_output(
        r#"module probe.Events.
import std.js.Record.{RawValue, FieldType, StringKey}.
pub opaque type Events[E].
pub (events: Events[E]) select_event[K, V: RawValue[V], E: FieldType[E, K, V] + StringKey[E, K]](key: K): Bool -> true.
pub invalid(events: Events[{finish: String}]): Bool -> events.select_event("unknown").
"#,
    );
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let message = &diagnostics[0].message;
    assert!(
        message.starts_with("unproven record key: `select_event`") && message.contains("finish"),
        "{message}"
    );
}

#[test]
fn failed_receiver_bound_still_allows_valid_trait_dispatch() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module probe.Use.
import probe.Service.{Service, titled as render}.
pub trait Display[T] {
    (value: T) render(item: Bool): String.
}.
pub impl Display for Service {
    (value: Service) render(item: Bool): String -> "ok".
}.
pub valid(value: Service): String -> value.render(false).
"#,
        r#"module probe.Service.
pub opaque type Service.
pub (value: Service) titled[T => {title: String}](item: T): String -> item.title.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn overloaded_receiver_reports_the_failed_field_bound_at_the_argument() {
    let source = r#"module probe.Use.
import probe.Service.{Service, titled as render, numbered as render}.
pub valid(value: Service): String -> value.render(4).
pub invalid(value: Service): String -> value.render({name: "Ada"}).
"#;
    let provider = r#"module probe.Service.
pub opaque type Service.
pub (value: Service) titled[T => {title: String}](item: T): String -> item.title.
pub (value: Service) numbered(item: Int): String -> "number".
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert!(
        diagnostic
            .message
            .contains("unproven_implication: `render` requires field `title`"),
        "{diagnostic:?}"
    );
    assert_eq!(
        &source[diagnostic.span.start..diagnostic.span.end],
        r#"{name: "Ada"}"#
    );
}

#[test]
fn unimported_trait_with_same_arity_does_not_hide_receiver_argument_error() {
    let source = r#"module probe.Use.
import probe.Service.{Service}.
pub invalid(value: Service): Bool -> value.call(false).
"#;
    let provider = r#"module probe.Service.
pub opaque type Service.
pub trait Bridge[T] { (value: T) call(input: Int): Bool. }.
pub (value: Service) call(input: Int): Bool -> true.
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.message, "expected Int found Bool");
    assert_eq!(&source[diagnostic.span.start..diagnostic.span.end], "false");
}

#[test]
fn unrelated_trait_arity_preserves_receiver_argument_diagnostic() {
    let diagnostics = check_syntax_output(
        r#"module query_arity.
pub type Query.
pub type ProductField.
pub type WarehouseField.
pub trait Counts[T] { (value: T) count_distinct(): Int. }.
pub (query: Query) count_distinct(field: ProductField): Int -> 0.
pub probe(query: Query, other: WarehouseField): Int -> query.count_distinct(other).
"#,
    );
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(
        diagnostics[0].message,
        "expected ProductField found warehouse_field"
    );
}

#[test]
fn exact_receiver_keeps_the_narrower_result_type() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module overload.Consumer.
import overload.Provider.
import overload.Provider.{Context}.
pub required(context: Context[Bool]): Bool -> context.payload().
"#,
        r#"module overload.Provider.
pub type Context[T].
pub (context: Context[Bool | String]) payload(): Bool | String.
pub (context: Context[Bool]) payload(): Bool.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Verifies the release Iterable contract typechecks as receiver methods.
///
/// Inputs:
/// - A source module containing the release-shaped `Iterator[T]` and
///   `Iterable[C, T]` contracts.
/// - A struct declaring `implements Iterable[Int]`.
/// - A matching receiver method `iterator(): Iterator[Int]`.
///
/// Output:
/// - Test passes when declaration-site conformance reports no diagnostics.
///
/// Transformation:
/// - Exercises formal typecheck conformance without traversal lowering:
///   the trait method's first parameter maps to the receiver and the return
///   type is specialized from `Iterator[T]` to `Iterator[Int]`.
#[test]
pub(super) fn syntax_output_checks_release_traversal_contracts_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module iterable_contract_ok.\n\
\n\
pub trait Iterable[C, T] {\n\
    (collection: C) iterator(): Iterator[T].\n\
}.\n\
\n\
pub struct IntCollection implements Iterable[Int] {\n\
    size: Int\n\
}.\n\
\n\
pub type Iterator[T] = IntCollection.\n\
\n\
pub (collection: IntCollection) iterator(): Iterator[Int] ->\n\
    collection.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies Iterable conformance requires the receiver method.
///
/// Inputs:
/// - A source module containing the release-shaped `Iterable[C, T]`
///   contract.
/// - A struct declaring `implements Iterable[Int]` without an
///   `iterator` receiver method.
///
/// Output:
/// - Test passes when typecheck emits the stable missing receiver method
///   diagnostic.
///
/// Transformation:
/// - Runs declaration-site conformance validation and proves traversal
///   contracts are checked before any collection traversal lowering exists.
#[test]
pub(super) fn syntax_output_rejects_release_traversal_contracts_missing_receiver_method() {
    let diagnostics = check_syntax_output(
        "\
module iterable_contract_missing_method.\n\
\n\
pub opaque type Iterator[T].\n\
\n\
pub trait Iterable[C, T] {\n\
    (collection: C) iterator(): Iterator[T].\n\
}.\n\
\n\
pub struct IntCollection implements Iterable[Int] {\n\
    size: Int\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag.message.contains(
            "missing receiver method `iterator` for `IntCollection` implementing `Iterable`"
        )),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_resolves_local_receiver_method_calls_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_ok.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) display_name(): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.display_name().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_local_receiver_named_call_arguments() {
    let diagnostics = check_syntax_output(
        "\
module receiver_named_args_ok.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) label(prefix: String, suffix: String): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.label(suffix = \"!\", prefix = \"User\").\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies omitted receiver-method arguments can use declaration defaults.
///
/// Inputs:
/// - A receiver method whose final non-receiver parameter has a default.
/// - A call that supplies only the required positional argument.
///
/// Output:
/// - Test passes when typechecking accepts the shorter call.
///
/// Transformation:
/// - Routes the call through receiver-method dispatch and lets the checker
///   complete the omitted parameter from the method signature metadata.
#[test]
pub(super) fn syntax_output_accepts_omitted_receiver_method_default_argument() {
    let diagnostics = check_syntax_output(
        "\
module receiver_default_arg_ok.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) label(prefix: String, suffix: String = \"!\"): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.label(\"User\").\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies named receiver-method calls still require non-default parameters.
///
/// Inputs:
/// - A receiver method with one required parameter and one defaulted parameter.
/// - A named call that supplies only the defaulted parameter.
///
/// Output:
/// - Test passes when typechecking reports the missing required parameter.
///
/// Transformation:
/// - Computes supplied receiver-method slots from named arguments and rejects
///   required slots that do not have a declaration default.
#[test]
pub(super) fn syntax_output_rejects_omitted_required_receiver_method_argument() {
    let diagnostics = check_syntax_output(
        "\
module receiver_default_arg_missing_required.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) label(prefix: String, suffix: String = \"!\"): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.label(suffix = \"?\").\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("missing required argument `prefix` for call to `label`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_unknown_local_receiver_named_call_argument() {
    let diagnostics = check_syntax_output(
        "\
module receiver_named_args_unknown.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) label(prefix: String): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.label(text = \"User\").\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("unknown named argument `text` for call to `label`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_local_receiver_named_call_argument_supplied_positionally() {
    let diagnostics = check_syntax_output(
        "\
module receiver_named_args_positional_duplicate.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) label(prefix: String, suffix: String): String ->\n\
    user.name.\n\
\n\
pub show(user: User): String ->\n\
    user.label(\"User\", prefix = \"Admin\").\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("argument `prefix` for call to `label` is already supplied positionally")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_typechecks_inherited_receiver_method_call() {
    let diagnostics = check_syntax_output(
        "\
module derived_receiver_method_ok.\n\
\n\
pub struct Error {\n\
    message: String\n\
}.\n\
\n\
pub (error: Error) message_text(): String ->\n\
    error.message.\n\
\n\
pub struct FileError includes Error {\n\
    path: String\n\
}.\n\
\n\
pub show(error: FileError): String ->\n\
    error.message_text().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_typechecks_imported_inherited_receiver_method_call() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_derived_receiver_method_ok.\n\
\n\
import std.core.{Error}.\n\
\n\
pub struct FileError includes Error {\n\
    path: String\n\
}.\n\
\n\
pub show(error: FileError): String ->\n\
    error.message_text().\n\
",
        "\
module std.core.\n\
\n\
pub struct Error {\n\
    code: Atom,\n\
    message: String\n\
}.\n\
\n\
pub (error: Error) message_text(): String.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported mutable receiver methods dispatch directly.
///
/// Inputs:
/// - A provider interface exporting a wrapper type and a mutable receiver
///   setter method returning `Unit`.
/// - A consumer module importing the type and using a direct receiver call.
///
/// Output:
/// - Test passes when the direct call types as `Unit`.
///
/// Transformation:
/// - Exercises generated-summary receiver metadata for JS-style wrappers
///   without requiring a local `includes` edge or hand-written adapter method.
#[test]
pub(super) fn syntax_output_typechecks_imported_mutable_receiver_method_call() {
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_mutable_receiver_method_ok.\n\
\n\
import std.js.Dom.{Element}.\n\
import std.js.Dom.\n\
\n\
pub set_once(element: Element): Unit ->\n\
    element.set_text(\"hello\").\n\
",
        "\
module std.js.Dom.\n\
\n\
pub type Element.\n\
\n\
pub (mut element: Element) set_text(value: String): Unit.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported receiver return types retain dependency identity.
///
/// Inputs:
/// - A request provider whose `cookies()` receiver method returns `Jar`, an
///   opaque type owned by a second provider.
/// - Competing `get/1` receiver methods for `Jar` and `Json` with different
///   return types.
///
/// Output:
/// - Test passes when `request.cookies().get(...)` resolves to the `Jar`
///   method and therefore returns `String`.
///
/// Transformation:
/// - Exercises imported interface parsing with the complete dependency alias
///   graph so `Jar` cannot become a free type variable whose dispatch depends
///   on randomized map iteration order.
#[test]
pub(super) fn syntax_output_preserves_imported_receiver_return_type_dependencies() {
    let diagnostics = check_syntax_output_with_interfaces(
        "\
module imported_receiver_dependency_identity.\n\
\n\
import deps.Request.\n\
import deps.Cookies.\n\
import deps.Json.\n\
import deps.Request.{Request}.\n\
\n\
pub read(request: Request): String ->\n\
    let jar = request.cookies();\n\
    jar.get(\"session\").\n\
",
        &[
            "\
module deps.Cookies.\n\
\n\
pub opaque type Jar.\n\
\n\
pub (jar: Jar) get(name: String): String.\n\
",
            "\
module deps.Request.\n\
\n\
import deps.Cookies.Jar.\n\
\n\
pub opaque type Request.\n\
\n\
pub (request: Request) cookies(): Jar.\n\
",
            "\
module deps.Json.\n\
\n\
pub opaque type Json.\n\
\n\
pub (json: Json) get(name: String): Int.\n\
",
        ],
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_command_style_mutable_receiver_body_returning_receiver() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_mutable_command_style.\n\
\n\
pub struct Map {\n\
    size: Int\n\
}.\n\
\n\
pub (mut map: Map) put(): Unit ->\n\
    map.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
pub(super) fn syntax_output_rejects_result_producing_mutable_receiver_methods() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_mutable_arbitrary_return.\n\
\n\
pub struct Map {\n\
    size: Int\n\
}.\n\
\n\
pub (mut map: Map) put(): String ->\n\
    \"map\".\n\
",
    );

    assert!(
            diagnostics.iter().any(|diag| diag.message.contains(
                "mutable receiver method `put` for `Map` may return Unit or `Map`; result type `String` needs the paired mutable receiver result ABI"
            )),
            "diagnostics: {:?}",
            diagnostics
        );
    assert!(
        !diagnostics.iter().any(|diag| diag
            .message
            .contains("mutable receiver method `put` for `Map` must return")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_receiver_returning_mutable_receiver_methods() {
    let diagnostics = check_syntax_output(
        "\
module receiver_dispatch_mutable_receiver_return.\n\
\n\
pub struct Map {\n\
    size: Int\n\
}.\n\
\n\
pub (mut map: Map) put(): Map ->\n\
    map.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
fn selected_singleton_calls_use_receiver_dispatch() {
    let provider = r#"module example.Codecs.
pub type TextCodec.
pub trait Schema[Codec] { (codec: Codec) schema(): Int. }.
pub impl Schema for TextCodec { (codec: TextCodec) schema(): Int -> 7. }.
pub version(): String -> "v1".
"#;
    for (selected, receiver) in [("TextCodec", "TextCodec"), ("TextCodec as Plain", "Plain")] {
        let diagnostics = check_syntax_output_with_interface(
            &format!(
                r#"module example.Consumer.
import example.Codecs.{{{selected}}}.
pub direct(): Int -> {receiver}.schema().
pub bound(): Int -> let codec = {receiver}; codec.schema().
pub remote(): String -> Codecs.version().
"#
            ),
            provider,
        );
        assert!(diagnostics.is_empty(), "{selected}: {diagnostics:?}");
    }
    let diagnostics = check_syntax_output_with_interface(
        "module example.Consumer. import example.Codecs.{TextCodec}. pub wrong(): String -> TextCodec.schema().",
        provider);
    assert!(!diagnostics.is_empty());
}

#[test]
fn explicit_method_arguments_keep_receiver_and_callback_constraints() {
    let provider = r#"module probe.Box.
pub struct Box[A] {item: A}.
pub (box: Box[A]) transform[B](f: (A) -> B): Box[B] -> Box {item: f(box.item)}.
"#;
    let source = r#"module probe.Use.
import probe.Box.
convert(value: Int): String -> "ok".
pub check(box: Box[Int]): Box[String] -> box.transform[String](convert).
"#;
    let diagnostics = check_syntax_output_with_interface(source, provider);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    for incompatible in [
        source.replace("transform[String]", "transform[Bool]"),
        source.replace("value: Int", "value: Bool"),
        source.replace("transform[String]", "transform[String, Int, Bool]"),
    ] {
        assert!(!check_syntax_output_with_interface(&incompatible, provider).is_empty());
    }
}

/// Receiver labels must not hide a matching trait default of the same arity.
#[test]
fn receiver_and_trait_default_accept_their_own_named_arguments() {
    let source = r#"
module selection.Named.
struct Box { n: Int }.
trait Reads[Self] {
    (reader: Self) read(target: String): Int -> 4.
}.
impl Reads for Box {}.
(reader: Box) read(only: Int): Int -> only.
pub check(): Bool ->
    let reader = Box(n = 0);
    reader.read(only = 3) == 3 and reader.read(target = "main") == 4.
"#;
    let diagnostics = check_syntax_output(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let invalid = source.replace("target =", "missing =");
    let diagnostics = check_syntax_output(&invalid);
    assert!(diagnostics.iter().any(|diag| diag
        .message
        .contains("unknown named argument `missing` for call to `read`")));
}
