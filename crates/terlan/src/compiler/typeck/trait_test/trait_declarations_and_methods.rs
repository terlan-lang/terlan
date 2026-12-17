use super::*;

use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;

#[test]
pub(super) fn provider_parameter_accepts_alias_of_imported_generic_with_local_arguments() {
    let queries = r#"
module alias_probe.Queries.
pub struct Query[Scope, Predicate, Order] { scope: Scope, predicates: List[Predicate], order: Order }.
pub trait QueryProvider[Provider, Scope, Predicate, Order, Output] {
    (provider: Provider) fetch_page(selection: Query[Scope, Predicate, Order]): Output.
}.
"#;
    let store = r#"
module alias_probe.Store.
import alias_probe.Queries.{Query, QueryProvider}.
pub type Oldest.
pub type Newest.
pub type TaskOrder = Oldest | Newest.
pub struct TitleContains { text: String }.
pub type TaskQuery = Query[String, TitleContains, TaskOrder].
pub struct TaskReader { url: String }.
pub impl QueryProvider[String, TitleContains, TaskOrder, String] for TaskReader {
    (reader: TaskReader) fetch_page(selection: TaskQuery): String -> selection.scope.
}.
"#;
    let diagnostics = check_syntax_output_with_interfaces(store, &[queries]);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let primary = store.replace(
        "module alias_probe.Store.",
        "module alias_probe.TitleContains.",
    );
    let diagnostics = check_syntax_output_with_interfaces(&primary, &[queries]);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let other = "module alias_probe.Other. pub struct TitleContains { text: String }.";
    let wrong = store
        .replace(
            "import alias_probe.Queries",
            "import alias_probe.Other.\nimport alias_probe.Queries",
        )
        .replace(
            "Query[String, TitleContains, TaskOrder]",
            "Query[String, alias_probe.Other.TitleContains, TaskOrder]",
        );
    let diagnostics = check_syntax_output_with_interfaces(&wrong, &[queries, other]);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("parameter 2 in trait")),
        "{diagnostics:#?}"
    );
}

/// Verifies trait text qualification preserves compiler-owned primitive names.
#[test]
pub(super) fn imported_trait_type_refs_qualify_nominal_types_but_preserve_primitives() {
    let imported = HashMap::from([
        (
            "List".to_string(),
            QualifiedTypeName {
                module: Some("std.collections.List".to_string()),
                name: "List".to_string(),
            },
        ),
        (
            "Unit".to_string(),
            QualifiedTypeName {
                module: Some("std.core.Unit".to_string()),
                name: "Unit".to_string(),
            },
        ),
    ]);

    let refs = imported_type_text_refs(&imported);

    assert_eq!(refs.get("List"), Some(&"std.collections.List".to_string()));
    assert!(!refs.contains_key("Unit"));
}

/// Verifies `Unit = Atom["unit"]` aliases can satisfy trait impl methods.
///
/// Inputs:
/// - A syntax-output module defining `Unit = Atom["unit"]`.
/// - A trait implementation for `Show[Unit]`.
/// - An impl method that passes its `Unit` parameter into a function whose
///   parameter is also annotated as `Unit`.
///
/// Output:
/// - Empty typecheck diagnostics.
///
/// Transformation:
/// - Typechecks explicit trait impl method bodies and confirms the named
///   `Unit` alias unifies with its singleton `Atom["unit"]` representation
///   without admitting lowercase `unit` as a source-level value.
#[test]
pub(super) fn syntax_output_accepts_unit_alias_in_explicit_trait_impl_methods() {
    let diagnostics = check_syntax_output(
        "\
module unit_trait_impl_alias_bridge.\n\
pub type Unit = Atom[\"unit\"].\n\
\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub unit_to_string(value: Unit): String ->\n\
    \"unit\".\n\
\n\
pub impl Show for Unit {\n\
    (value: Unit) to_string(): String ->\n\
        unit_to_string(value).\n\
}.\n\
",
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_checks_trait_decls_on_formal_path() {
    let module = parse_module_as_syntax_output(
        "\
module trait_extends_bad.\n\
pub trait Derived[A] extends NoSuch[A] {\n\
    (value: A) derived(): A.\n\
}.\n\
",
    )
    .expect("parse syntax output trait diagnostic fixture");
    let resolved = resolve_syntax_module_output(&module).module;
    let trait_signatures = collect_syntax_trait_signatures(&module, &resolved);
    let diagnostics = check_syntax_trait_decls(&module, &trait_signatures);

    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("unknown super trait")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_checks_declared_implements_receiver_methods_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_ok.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) to_string(): String ->\n\
    user.name.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_inherited_receiver_method_satisfies_declared_implements() {
    let diagnostics = check_syntax_output(
        "\
module derived_receiver_trait_ok.\n\
\n\
pub trait Display[T] {\n\
    (value: T) display(): String.\n\
}.\n\
\n\
pub struct Error {\n\
    message: String\n\
}.\n\
\n\
pub (error: Error) display(): String ->\n\
    error.message.\n\
\n\
pub struct FileError includes Error implements Display[FileError] {\n\
    path: String\n\
}.\n\
\n\
pub show(error: FileError): String ->\n\
    error.display().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_declared_implements_missing_required_method_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_missing_method.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("missing receiver method `to_string` for `User` implementing `Show`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_declared_implements_trait_default_methods_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_default_method.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String -> \"<value>\".\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_declared_implements_receiver_signature_mismatch_on_formal_path()
{
    let diagnostics = check_syntax_output(
        "\
module declared_implements_signature_mismatch.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) to_string(): Int ->\n\
    1.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag.message.contains(
            "receiver method `to_string` return type for `User` expects String, found Int"
        )),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_resolves_declared_implements_trait_method_calls_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_dispatch.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) to_string(): String ->\n\
    user.name.\n\
\n\
pub stringify(user: User): String ->\n\
    user.to_string().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Generic declaration-site owners retain their applied receiver identity.
#[test]
pub(super) fn syntax_output_accepts_generic_declared_implements_receiver() {
    let diagnostics = check_syntax_output(
        r#"
module generic_declared_implements_receiver.

pub trait Validate[T] {
    (value: T) validate(): Bool.
}.

pub struct Generic[T] implements Validate[Generic[T]] {
    value: T
}.

pub (value: Generic[T]) validate(): Bool -> true.
"#,
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

/// Verifies mutable trait receiver requirements are enforced.
///
/// Inputs:
/// - A trait whose first method parameter is declared `mut`.
/// - One struct declaring `implements` with a matching mutable receiver
///   method.
///
/// Output:
/// - Test passes when declaration-site conformance accepts the mutable
///   receiver method.
///
/// Transformation:
/// - Checks that `mut` in trait parameter metadata participates in
///   receiver-method conformance validation instead of being treated as
///   documentation-only syntax.
#[test]
pub(super) fn syntax_output_accepts_declared_implements_mutable_receiver_requirement() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_mut_receiver.\n\
\n\
pub trait IndexSet[C, I, T] {\n\
    (mut collection: C) set_at(index: I, value: T): Unit.\n\
}.\n\
\n\
pub struct Bag implements IndexSet[Bag, Int, Int] {\n\
    value: Int\n\
}.\n\
\n\
pub (mut bag: Bag) set_at(index: Int, value: Int): Unit ->\n\
    bag.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies immutable receivers do not satisfy mutable trait requirements.
///
/// Inputs:
/// - A trait whose first method parameter is declared `mut`.
/// - A struct declaring `implements` with an immutable receiver method.
///
/// Output:
/// - Test passes when a diagnostic reports the missing mutable receiver.
///
/// Transformation:
/// - Prevents source contracts such as `IndexSet` from being implemented
///   by read-only receiver methods when bracket assignment later relies on
///   mutable receiver rebinding semantics.
#[test]
pub(super) fn syntax_output_rejects_declared_implements_missing_mutable_receiver() {
    let diagnostics = check_syntax_output(
        "\
module declared_implements_missing_mut_receiver.\n\
\n\
pub trait IndexSet[C, I, T] {\n\
    (mut collection: C) set_at(index: I, value: T): Unit.\n\
}.\n\
\n\
pub struct Bag implements IndexSet[Bag, Int, Int] {\n\
    value: Int\n\
}.\n\
\n\
pub (bag: Bag) set_at(index: Int, value: Int): Unit ->\n\
    Unit.\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("must use a mutable receiver")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies generic trait bounds supply local trait-method evidence.
///
/// Inputs:
/// - Two source modules: one generic function with an `Eq` bound and one
///   generic function without that bound.
///
/// Output:
/// - The bounded module produces no diagnostics.
/// - The unbounded module reports a missing trait implementation at the
///   trait-method call site.
///
/// Transformation:
/// - Exercises syntax-output typechecking so `left.equal(right)` can be
///   checked from the active function bound without synthesizing a global
///   implementation candidate.
#[test]
pub(super) fn syntax_output_uses_generic_bounds_for_trait_method_dispatch_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module generic_trait_bound_dispatch.\n\
pub trait Eq[A] {\n\
    (left: A) equal(right: A): Bool.\n\
}.\n\
\n\
pub is_same[A: Eq](left: A, right: A): Bool ->\n\
    left.equal(right).\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );

    let missing_bound = check_syntax_output(
        "\
module generic_trait_bound_dispatch_missing.\n\
pub trait Eq[A] {\n\
    (left: A) equal(right: A): Bool.\n\
}.\n\
\n\
pub is_same[A](left: A, right: A): Bool ->\n\
    left.equal(right).\n\
",
    );

    assert!(
        missing_bound
            .iter()
            .any(|diag| diag.message.contains("no impl for trait method Eq.equal")),
        "diagnostics: {:?}",
        missing_bound
    );
}

#[test]
pub(super) fn syntax_output_checks_explicit_trait_impl_methods_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_ok.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for ExternalUser {\n\
    (value: ExternalUser) to_string(): String ->\n\
        value.name.\n\
}.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_explicit_trait_impl_missing_required_method_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_missing_method.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for ExternalUser {\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("missing method `to_string` in impl of trait `Show`")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_explicit_trait_impl_default_methods_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_default_method.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String -> \"<value>\".\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for ExternalUser {\n\
}.\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_imported_trait_impl_default_methods_on_formal_path() {
    let interface_source = "\
module lifecycle.\n\
pub trait Lifecycle[T] {\n\
    (value: T) start(): T.\n\
    (value: T) stop(): Unit -> terlan_interface_default.\n\
}.\n";
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_trait_default_method.\n\
import lifecycle.{Lifecycle}.\n\
\n\
pub struct Worker implements Lifecycle[Worker] {\n\
    value: Int\n\
}.\n\
\n\
pub (worker: Worker) start(): Worker ->\n\
    worker.\n\
",
        interface_source,
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Public declaration-site conformances may live in a module other than the
/// module defining their traits. Consumers must discover both conformances
/// through imported interface metadata for direct dispatch and generic bounds.
#[test]
pub(super) fn syntax_output_resolves_cross_provider_declaration_site_conformances() {
    let contract = "\
module multi.Contract.\n\
pub trait First[T] {\n\
    (value: T) first(): Int.\n\
}.\n\
pub trait Second[T] {\n\
    (value: T) second(increment: Int): Int.\n\
}.\n";
    let value = "\
module multi.Value.\n\
import multi.Contract.{First, Second}.\n\
pub struct Value implements First[Value], Second[Value] {\n\
    number: Int\n\
}.\n\
pub constructor Value {\n\
    (number: Int): Value -> Value {number: number}\n\
}.\n\
pub (value: Value) first(): Int -> value.number.\n\
pub (value: Value) second(increment: Int): Int -> value.number + increment.\n";
    let diagnostics = check_syntax_output_with_interfaces(
        "\
module multi.Consumer.\n\
import multi.Contract.{First, Second}.\n\
import multi.Value.{Value}.\n\
call_first[T: First](value: T): Int -> value.first().\n\
call_second[T: Second](value: T, increment: Int): Int ->\n\
    value.second(increment).\n\
pub verify(): Bool ->\n\
    let value = Value(4);\n\
    value.first() == 4\n\
        and value.second(3) == 7\n\
        and call_first(value) == 4\n\
        and call_second(value, 3) == 7.\n",
        &[contract, value],
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

/// Imported declaration-site conformances determine trait parameters that do
/// not appear in a method's value arguments, including parameters nested in a
/// generic return type.
#[test]
pub(super) fn imported_conformance_specializes_output_only_trait_parameters() {
    let outcome = r#"
module generic.Outcome.
pub type Ok[T] = {Atom["ok"], value: T}.
pub type Err[E] = {Atom["error"], reason: E}.
pub type Outcome[T, E] = Ok[T] | Err[E].
"#;
    let transition = r#"
module generic.Transition.
pub struct Transition[S, O] { state: S, observation: O }.
"#;
    let contract = r#"
module generic.Streaming.
import generic.Outcome.{Outcome}.
import generic.Transition.{Transition}.
pub trait Streaming[M, S, I, O, F] {
    (model: M) initial(): Outcome[S, F].
    (model: M) observe(state: S, input: I): Outcome[Transition[S, O], F].
}.
"#;
    let model = r#"
module generic.Model.
import generic.Streaming.{Streaming}.
import generic.Outcome.{Outcome}.
import generic.Transition.{Transition}.
pub struct Model implements Streaming[Model, State, Input, Observation, Failure] {}.
pub struct State { value: Int }.
pub struct Input { value: Int }.
pub struct Observation { value: Int }.
pub type Failure = Atom["failed"].
pub (model: Model) initial(): Outcome[State, Failure].
pub (model: Model) observe(state: State, input: Input): Outcome[Transition[State, Observation], Failure].
"#;
    let diagnostics = check_syntax_output_with_interfaces(
        r#"
module generic.Consumer.
import generic.Streaming.{Streaming}.
import generic.Model.{Model}.
import generic.Streaming.{Streaming}.
import generic.Model.{Failure, Input, Model, Observation, State}.
import generic.Outcome.{Outcome}.
import generic.Transition.{Transition}.
observe_with[M: Streaming[S, I, O, F], S, I, O, F](
    model: M,
    state: S,
    input: I,
): Outcome[Transition[S, O], F] ->
    model.observe(state, input).
pub initial(model: Model): Outcome[State, Failure] ->
    model.initial().
pub observe(model: Model, state: State, input: Input): Outcome[Transition[State, Observation], Failure] ->
    observe_with(model, state, input).
"#,
        &[outcome, transition, contract, model],
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

#[test]
pub(super) fn imported_receiver_infers_factory_output_from_local_explicit_impl() {
    let contract = r#"
module factory.Batch.
pub trait Factory[Provider, Value] {
    (provider: Provider) build(sequence: Int): Value.
}.
pub type Batch.
pub (batch: Batch) make[Provider, Value](provider: Factory[Provider, Value]): Value -> provider.build(1).
"#;
    let diagnostics = check_syntax_output_with_interfaces(
        r#"
module factory.Consumer.
import factory.Batch.{Batch, Factory}.
struct Names { prefix: String }.
impl Factory[String] for Names {
    (provider: Names) build(sequence: Int): String -> provider.prefix.
}.
pub check(): String -> let batch = Batch; batch.make(Names(prefix = "Task")).
"#,
        &[contract],
    );
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let ambiguous = check_syntax_output_with_interfaces(
        r#"
module factory.Ambiguous.
import factory.Batch.{Batch, Factory}.
type Names.
impl Factory[String] for Names {
    (provider: Names) build(sequence: Int): String -> "Task".
}.
impl Factory[Int] for Names {
    (provider: Names) build(sequence: Int): Int -> sequence.
}.
pub check(): String -> let batch = Batch; batch.make(Names).
"#,
        &[contract],
    );
    assert!(
        ambiguous
            .iter()
            .any(|diagnostic| diagnostic.message.contains("no receiver method")),
        "multiple factory outputs must remain ambiguous: {ambiguous:#?}"
    );
}

/// A local declaration-site conformance keeps imported nominal arguments
/// qualified while it completes output-only generic parameters.
#[test]
pub(super) fn local_conformance_preserves_imported_nominal_trait_arguments() {
    let handler = r#"
module message.Handler.
pub trait Handler[Owner, Message, Output, Failure] {
    (owner: Owner) handle(message: Message): Output.
}.
"#;
    let envelope = r#"
module message.Envelope.
pub struct Envelope { value: Int }.
"#;
    let diagnostics = check_syntax_output_with_interfaces(
        r#"
module message.Consumer.
import message.Handler.{Handler}.
import message.Envelope.{Envelope}.
import message.Handler.{Handler}.
pub struct Inbox implements Handler[Inbox, Envelope, Int, Bool] {}.
pub (inbox: Inbox) handle(message: Envelope): Int -> message.value.
handle_with[Owner: Handler[Message, Output, Failure], Message, Output, Failure](
    owner: Owner,
    message: Message,
): Output ->
    owner.handle(message).
pub run(inbox: Inbox, message: Envelope): Int -> handle_with(inbox, message).
"#,
        &[handler, envelope],
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

#[test]
pub(super) fn syntax_output_accepts_std_vm_gen_server_source_policy() {
    let diagnostics = check_syntax_output_with_std_interfaces(
        "\
module vm_gen_server_source_policy.\n\
\n\
import std.vm.GenServer.{CallReply, init_succeeded}.\n\
\n\
pub transition(state: Int, request: Int): CallReply[Int, Int] ->\n\
    CallReply(request, state).\n\
\n\
pub initialized(): Bool ->\n\
    init_succeeded(true).\n\
",
        "std/vm/GenServer.terl",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected std.vm.GenServer diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_explicit_trait_impl_signature_mismatch_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_signature_mismatch.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for ExternalUser {\n\
    (value: ExternalUser) to_string(): Int ->\n\
        1.\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("method `to_string` return type in trait `Show` expects String, found Int")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_accepts_qualified_local_trait_result_in_explicit_impl() {
    let diagnostics = check_syntax_output(
        "\
module qualified_local_impl_return.\n\
pub struct Wrapper[T] { value: T }.\n\
pub trait Identity[T] {\n\
    (value: Wrapper[T]) identity(): qualified_local_impl_return.Wrapper[T].\n\
}.\n\
pub impl Identity[T] for Wrapper[T] {\n\
    (value: Wrapper[T]) identity(): Wrapper[T] -> value.\n\
}.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:?}");
}

#[test]
pub(super) fn syntax_output_rejects_explicit_trait_impl_body_return_mismatch_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_body_mismatch.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for ExternalUser {\n\
    (value: ExternalUser) to_string(): String ->\n\
        1.\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(
            |diag| diag.message.contains("expected Binary") && diag.message.contains("found 1")
        ),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_duplicate_declared_and_explicit_trait_impl_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_duplicate_pair.\n\
pub trait Show[T] {\n\
    (value: T) to_string(): String.\n\
}.\n\
\n\
pub struct User implements Show[User] {\n\
    name: String\n\
}.\n\
\n\
pub (user: User) to_string(): String ->\n\
    user.name.\n\
\n\
pub impl Show for User {\n\
    (value: User) to_string(): String ->\n\
        value.name.\n\
}.\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag.message.contains(
            "coherent impl conflict for `Show[explicit_trait_impl_duplicate_pair.User] for explicit_trait_impl_duplicate_pair.User`"
        )),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_resolves_explicit_trait_impl_method_calls_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_dispatch.\n\
pub trait Identity[T] {\n\
    (value: T) id(): T.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub impl Identity for ExternalUser {\n\
    (value: ExternalUser) id(): ExternalUser ->\n\
        value.\n\
}.\n\
\n\
pub roundtrip(value: ExternalUser): ExternalUser ->\n\
    value.id().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies explicit trait implementations are callable with receiver syntax.
///
/// Inputs:
/// - A trait whose method takes the implemented value as its first parameter.
/// - An explicit `impl` block for a concrete struct.
/// - A call using `value.method()` instead of `Trait.method(value)`.
///
/// Output:
/// - No diagnostics; receiver dispatch resolves through the trait
///   implementation rather than requiring a duplicate concrete receiver method.
///
/// Transformation:
/// - Prepends the receiver to the call arguments and reuses ordinary trait
///   method dispatch, preserving the trait as the single API contract.
#[test]
pub(super) fn syntax_output_resolves_explicit_trait_impl_receiver_calls_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_receiver_dispatch.\n\
pub trait Show[T] {\n\
    (value: T) show(): String.\n\
}.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub impl Show for User {\n\
    (value: User) show(): String ->\n\
        value.name.\n\
}.\n\
\n\
pub describe(value: User): String ->\n\
    value.show().\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// An ordinary first parameter remains an ordinary parameter. Receiver-call
/// syntax is unavailable unless the trait contract declares a receiver.
#[test]
pub(super) fn syntax_output_does_not_infer_trait_receivers_from_first_parameters() {
    let diagnostics = check_syntax_output(
        "\
module associated_trait_method_is_not_receiver.\n\
pub trait Show[T] {\n\
    show(value: T): String.\n\
}.\n\
\n\
pub struct User {\n\
    name: String\n\
}.\n\
\n\
pub impl Show[User] for User {\n\
    show(value: User): String -> value.name.\n\
}.\n\
\n\
pub describe(value: User): String -> value.show().\n\
",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("show")),
        "diagnostics: {diagnostics:#?}"
    );
}

/// Explicit receiver methods cannot be called through the removed
/// `Trait.method(receiver, ...)` compatibility form.
#[test]
pub(super) fn syntax_output_rejects_qualified_receiver_first_trait_calls() {
    let diagnostics = check_syntax_output(
        "\
module qualified_receiver_first_removed.\n\
pub trait Show[T] {\n\
    (value: T) show(): String.\n\
}.\n\
pub struct User { name: String }.\n\
pub impl Show for User {\n\
    (value: User) show(): String -> value.name.\n\
}.\n\
pub describe(value: User): String -> Show.show(value).\n\
",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("trait `Show` is not callable; invoke `show` through a receiver value")),
        "diagnostics: {diagnostics:#?}"
    );
}

/// Public receiver conformances are discovered from interface metadata even
/// when the consumer imports the receiver type but not the trait name.
#[test]
pub(super) fn syntax_output_discovers_imported_receiver_capabilities_without_trait_imports() {
    let provider = "\
module receiver_capability_provider.\n\
pub struct Box { value: String }.\n\
pub trait Label[T] {\n\
    (value: T) label(): String.\n\
}.\n\
pub impl Label for Box {\n\
    (value: Box) label(): String -> value.value.\n\
}.\n\
pub sample(): Box.\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module receiver_capability_consumer.\n\
import receiver_capability_provider.{Box, sample}.\n\
pub describe(): String -> sample().label().\n\
",
        provider,
    );

    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
}

/// Verifies HKT trait implementations specialize constructor parameters.
///
/// Inputs:
/// - A unary higher-kinded trait `Functor[F[_]]`.
/// - A concrete `Option` type constructor implementing that trait.
/// - A trait method call returning `Option[String]`.
///
/// Output:
/// - No diagnostics; `F[A]` in the trait method specializes to
///   `Option[Int]`, and `F[B]` specializes to `Option[String]`.
///
/// Transformation:
/// - Exercises explicit trait impl dispatch with a higher-kinded constructor
///   argument so raw `F[_]` parameter text cannot leak into method parsing.
#[test]
pub(super) fn syntax_output_resolves_explicit_hkt_trait_impl_method_calls_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_hkt_trait_impl_dispatch.\n\
\n\
pub type None = Atom[\"none\"].\n\
pub type Some[T] = {Atom[\"some\"], value: T}.\n\
pub type Option[T] = None | Some[T].\n\
\n\
pub trait Functor[F[_]] {\n\
    (value: F[A]) map[A, B](f: (A) -> B): F[B].\n\
}.\n\
\n\
pub impl Functor for Option {\n\
    (value: Option[A]) map(f: (A) -> B): Option[B] ->\n\
        case value {\n\
            None -> None;\n\
            Some(x) -> Some(f(x))\n\
        }.\n\
}.\n\
\n\
pub render(value: Int): String ->\n\
    \"value\".\n\
\n\
pub demo(value: Option[Int]): Option[String] ->\n\
    value.map(render).\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported HKT trait implementations specialize provider types.
///
/// Inputs:
/// - A provider interface exposing `Functor[F[_]]`, provider-owned `Option`,
///   and a public `Functor[Option] for Option` conformance.
/// - A consumer module importing the trait, provider option types, and a
///   provider function that returns `Option[Int]`.
///
/// Output:
/// - No diagnostics; `Functor.map` sees the imported conformance and returns
///   the provider-owned `Option[String]`.
///
/// Transformation:
/// - Exercises interface-summary conformance import, provider-local type
///   qualification, HKT constructor substitution, and trait-method dispatch in
///   one cross-module call.
#[test]
pub(super) fn syntax_output_resolves_imported_hkt_trait_impl_method_calls_on_formal_path() {
    let interface_source = "\
module hkt_functor_provider.\n\
\n\
pub type None = Atom[\"none\"].\n\
pub type Some[T] = {Atom[\"some\"], value: T}.\n\
pub type Option[T] = None | Some[T].\n\
\n\
pub trait Functor[F[_]] {\n\
    (value: F[A]) map[A, B](f: (A) -> B): F[B].\n\
}.\n\
\n\
pub impl Functor for Option {\n\
    (value: Option[A]) map(f: (A) -> B): Option[B].\n\
}.\n\
\n\
pub sample(): Option[Int].\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_hkt_trait_impl_dispatch.\n\
\n\
import hkt_functor_provider.{Functor, Option, sample}.\n\
\n\
pub render(value: Int): String ->\n\
    \"value\".\n\
\n\
pub demo(): Option[String] ->\n\
    sample().map(render).\n\
",
        interface_source,
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// A private conformance must not shadow a generic provider from another module.
#[test]
pub(super) fn private_impl_coexists_with_imported_generic_provider() {
    let source = r#"
module demo.Source.
pub trait Source[Provider, Value, Failure] {
    (provider: Provider) get(): Value.
}.
"#;
    let runner = r#"
module demo.Runner.
import demo.Source.Source.
pub execute[Provider: Source[Value, Failure], Value, Failure](provider: Provider): Value ->
    provider.get().
"#;
    let stored = r#"
module demo.Stored.
import demo.Source.Source.
pub struct Stored[Value] { value: Value }.
pub impl Source[Value, Bool] for Stored[Value] {
    (provider: Stored[Value]) get(): Value -> provider.value.
}.
"#;
    let consumer = r#"
module demo.Consumer.
import demo.Source.Source.
import demo.Stored.Stored.
import demo.Runner.execute.
type Local.
impl Source[Int, String] for Local {
    (provider: Local) get(): Int -> 1.
}.
pub verify(): Bool ->
    execute(Stored(value = 2)) == 2 and execute(Local) == 1
        and execute[Stored[Int], Int, Bool](Stored(value = 3)) == 3.
"#;
    let interfaces = [source, runner, stored];
    let diagnostics = check_syntax_output_with_interfaces(consumer, &interfaces);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let grouped = runner.replace("demo.Source.Source.", "demo.Source.{Source}.");
    let diagnostics = check_syntax_output_with_interfaces(consumer, &[source, &grouped, stored]);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let local = consumer.replace(
        "import demo.Runner.execute.",
        "pub execute[Provider: Source[Value, Failure], Value, Failure](provider: Provider): Value -> provider.get().",
    );
    let diagnostics = check_syntax_output_with_interfaces(&local, &interfaces);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let invalid = consumer.replace("Int, Bool]", "Int, String]");
    let diagnostics = check_syntax_output_with_interfaces(&invalid, &interfaces);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("expected trait bound")),
        "{diagnostics:#?}"
    );
}

/// Matching Stored[V] must not bind V to the already inferred strategy failure.
#[test]
pub(super) fn generic_provider_variables_do_not_alias_other_bound_outputs() {
    let contract = r#"
module pipeline.Contracts.
pub trait Open[S, State, Value, Failure] {
    (strategy: S) open(value: Value): State.
}.
pub trait Source[P, Value, Failure] {
    (provider: P) get(): Value.
}.
"#;
    let stored = r#"
module pipeline.Stored.
import pipeline.Contracts.Source.
pub struct Stored[V] { value: V }.
pub impl Source[V, Bool] for Stored[V] {
    (provider: Stored[V]) get(): V -> provider.value.
}.
"#;
    let consumer = r#"
module pipeline.Consumer.
import pipeline.Contracts.{Open, Source}.
import pipeline.Stored.Stored.
type Local.
impl Open[Int, Int, String] for Local {
    (strategy: Local) open(value: Int): Int -> value.
}.
execute[S: Open[State, V, SF], State, P: Source[V, PF], V, PF, SF](strategy: S, provider: P): State ->
    strategy.open(provider.get()).
pub run(): Int -> execute(Local, Stored(value = 2)).
"#;
    for params in ["V, PF, SF", "V, SF, PF"] {
        let diagnostics = check_syntax_output_with_interfaces(
            &consumer.replace("V, PF, SF", params),
            &[contract, stored],
        );
        assert!(diagnostics.is_empty(), "{params}: {diagnostics:#?}");
    }
}

#[test]
fn trait_default_body_is_checked_without_local_implementations() {
    let diagnostics = check_syntax_output(
        r#"
module defaults.Invalid.
pub trait Driver[D] {
    (driver: D) mailer(): String -> 1.
}.
"#,
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("expected Binary") && d.message.contains("found 1")),
        "{diagnostics:#?}"
    );
}
