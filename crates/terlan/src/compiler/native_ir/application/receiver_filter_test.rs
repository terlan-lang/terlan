//! Imported receiver composition retains concrete trait-constrained payloads.

#[test]
fn imported_trait_composition_retains_provider_local_constructors() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module constructor_composition.App.
import constructor_composition.Library.
import constructor_composition.Library.Read.
pub struct Token { value: Bool }.
pub struct Value { number: Int }.
pub impl Read for Value { (value: Value) read(): Int -> value.number. }.
pub check(): Bool ->
    let callback = Library.capture(Value(number = 31));
    Library.run(Value(number = 35)) == 42 and callback() == 42
        and Library.with_handler(Value(number = 41)) == 42
        and Library.shadowed_handler(Value(number = 40)) == 42
        and Library.lambda_handler(Value(number = 39)) == 42
        and Token(value = true).value.
"#,
        r#"
module constructor_composition.Library.
pub trait Read[T] { (value: T) read(): Int. }.
pub struct Token { value: Int }.
pub impl Read for Token { (value: Token) read(): Int -> value.value. }.
combine(left: Read, right: Read): Int -> left.read() + right.read().
pub run(source: Read): Int -> combine(source, Token(value = 7)).
pub capture(source: Read): (() -> Int) -> () -> combine(source, Token(value = 11)).
accepted(value: Int): Int -> value + 1.
apply(source: Read, handler: (Int) -> Int): Int -> handler(source.read()).
pub with_handler(source: Read): Int -> apply(source, accepted).
pub shadowed_handler(source: Read): Int ->
    let accepted = ((value: Int) -> value + 2);
    apply(source, accepted).
pub lambda_handler(source: Read): Int ->
    let invoke = ((accepted: (Int) -> Int) -> apply(source, accepted));
    invoke((value: Int) -> value + 3).
"#,
    ]);
}

#[test]
fn square_generic_bounds_preserve_binders_and_native_trait_dispatch() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module square_bound.App.
import square_bound.Service.{Read, Value, Host}.
import square_bound.Service.
pub check(): Bool ->
    let host = Host;
    Service.read(Value(number = 41)) == 41
        and host.pick(Value(number = 42), true) == 42.
"#,
        r#"
module square_bound.Service.
pub trait Read[T] { (value: T) read(): Int. }.
pub struct Value { number: Int }.
pub type Host.
pub impl Read for Value { (value: Value) read(): Int -> value.number. }.
pub read[T: Read](value: T): Int -> value.read().
pub (host: Host) pick[T: Read, Unconstrained](value: T, other: Unconstrained): Int -> value.read().
"#,
    ]);
}

#[test]
fn multi_argument_trait_parameters_preserve_distinct_result_types() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module linked_trait.App.
import linked_trait.Source.{Read, Numbers, Words}.
import linked_trait.Library.
pub check(): Bool -> Library.read(Numbers, 0) == 42 and Library.read(Words, "") == "hello".
"#,
        r#"
module linked_trait.Source.
pub trait Read[Source, Value] { (source: Source) read(): Value. }.
pub type Numbers.
pub type Words.
pub impl Read[Int] for Numbers { (source: Numbers) read(): Int -> 42. }.
pub impl Read[String] for Words { (source: Words) read(): String -> "hello". }.
"#,
        r#"
module linked_trait.Library.
import linked_trait.Source.{Read as Reader}.
pub read[S, V](source: Reader[S, V], fallback: V): V -> source.read().
"#,
    ]);
}

#[test]
fn trait_call_in_record_argument_retains_its_declared_result_type() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module trait_record.App.
import trait_record.Service.{Greeting, Other, Prefix}.
import trait_record.Service.
pub check(): Bool -> Service.message(Prefix(text = "hello")).
"#,
        r#"
module trait_record.Service.
pub trait Greeting[Source] { (source: Source) read(): String. }.
pub trait Other[Source] { (source: Source) read(): Int. }.
pub struct Prefix { text: String }.
pub type Count.
pub impl Greeting for Prefix {
    (source: Prefix) read(): String -> source.text.
}.
pub impl Other for Count {
    (source: Count) read(): Int -> 42.
}.
accept[T](value: T): Bool -> true.
pub message(source: Greeting): Bool -> accept({message: source.read()}).
"#,
    ]);
}

#[test]
fn receiver_filter_factory_preserves_concrete_argument_type() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module receiver_filter.App.
import receiver_filter.Owner.Host.
import receiver_filter.Compose.Wrap.
import receiver_filter.Policy.Read.
pub struct Value { number: Int }.
pub impl Read for Value {
    (value: Value) read(): Int -> value.number.
}.
pub check(): Bool ->
    let host = Host;
    let first = host.wrap(Value(number = 41));
    let second = host.wrap(Value(number = 42));
    let direct = host.direct(Value(number = 43));
    first() == 41 and second() == 42 and first() == 41 and direct() == 43.
"#,
        r#"
module receiver_filter.Owner.
pub type Host.
"#,
        r#"
module receiver_filter.Policy.
pub trait Read[Value] { (value: Value) read(): Int. }.
pub capture(value: Read): (() -> Int) -> () -> value.read().
"#,
        r#"
module receiver_filter.Compose.
import receiver_filter.Owner.Host.
import receiver_filter.Policy.
import receiver_filter.Policy.Read.
pub trait Wrap[Owner] {
    (owner: Owner) wrap(value: Read): (() -> Int).
    (owner: Owner) direct(value: Read): (() -> Int).
}.
pub impl Wrap for Host {
    (owner: Host) wrap(value: Read): (() -> Int) -> Policy.capture(value).
    (owner: Host) direct(value: Read): (() -> Int) -> () -> value.read().
}.
"#,
    ]);
}

#[test]
fn direct_trait_parameters_specialize_independent_concrete_values() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module direct_trait.App.
import direct_trait.Policy.RequestFilter.
import direct_trait.Library.
import direct_trait.Library.Choose.
import direct_trait.Owner.Host.
pub struct Allowed { value: Bool }.
pub type Denied.
pub impl RequestFilter for Allowed {
    (value: Allowed) accepts(): Bool -> value.value.
}.
pub impl RequestFilter for Denied {
    (value: Denied) accepts(): Bool -> false.
}.
pub check(): Bool ->
    let host = Host;
    Library.accept(Allowed(value = true))
        and not Library.accept(Denied)
        and Library.either(Denied, Allowed(value = true))
        and not Library.either(Denied, Allowed(value = false))
        and host.choose(Allowed(value = true)) and not host.choose(Denied)
        and Library.keep(Allowed(value = true)).value
        and not Library.keep(Allowed(value = false)).value.
"#,
        r#"
module direct_trait.Policy.
pub trait RequestFilter[Filter] { (value: Filter) accepts(): Bool. }.
"#,
        r#"
module direct_trait.Library.
import direct_trait.Policy.RequestFilter.
import direct_trait.Owner.Host.
pub accept(value: RequestFilter): Bool -> value.accepts().
pub keep[Value](value: RequestFilter[Value]): Value ->
    let _accepted = value.accepts();
    value.
pub either(left: RequestFilter, right: RequestFilter): Bool -> left.accepts() or right.accepts().
pub trait Choose[Receiver] {
    (receiver: Receiver) choose(value: RequestFilter): Bool.
}.
pub impl Choose for Host {
    (receiver: Host) choose(value: RequestFilter): Bool -> value.accepts().
}.
"#,
        r#"
module direct_trait.Owner.
pub type Host.
"#,
    ]);
}

#[test]
fn trait_constructor_captures_independent_imported_drivers() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module bound.App.
import bound.Mail.{Mailer, Driver}.
type Offline.
type Online.
impl Driver for Offline { (driver: Offline) deliver(n: Int): Int -> n - 1. }.
impl Driver for Online { (driver: Online) deliver(n: Int): Int -> n + 1. }.
pub check(): Bool ->
    let first = Mailer(Offline, Online);
    let second = Mailer(Online, Offline);
    first.perform(3) == 24 and second.perform(3) == 42.
"#,
        r#"
module bound.Mail.
pub trait Driver[D] { (driver: D) deliver(n: Int): Int. }.
pub struct Mailer { send: (Int) -> Int }.
call(driver: Driver, n: Int): Int -> driver.deliver(n).
pub constructor Mailer {
    (a: Driver, b: Driver): Mailer ->
        Mailer { send: (n: Int) -> a.deliver(n) * 10 + call(b, n) }
}.
pub (m: Mailer) perform(n: Int): Int ->
    let run = m.send;
    run(n).
"#,
    ]);
}

#[test]
fn explicit_constructor_owner_leaves_the_driver_inferred() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module witness.App.
import witness.Mail.{Driver, Mailer}.
type Local.
impl Driver for Local { (driver: Local) deliver(n: Int): Int -> n + 2. }.
pub check(): Bool ->
    let selected = Mailer[Int](Local, 40);
    let send = selected.send;
    send(selected.value) == 42.
"#,
        r#"
module witness.Mail.
pub trait Driver[D] { (driver: D) deliver(n: Int): Int. }.
pub struct Mailer[T] { value: T, send: (Int) -> Int }.
pub constructor Mailer[T] {
    (driver: Driver, value: T): Mailer[T] ->
        Mailer { value: value, send: (n: Int) -> driver.deliver(n) }
}.
"#,
    ]);
}

#[test]
fn imported_default_uses_provider_helper_and_respects_override() {
    super::super::super::source_constructor_test::check_sources(&[
        r#"
module inherited.App.
import inherited.Mail.{Mailer, Driver}.
import inherited.Providers.{Offline, Online}.
pub check(): Bool ->
    Offline.mailer().perform(3) == 2 and Online.mailer().perform(3) == 13.
"#,
        r#"
module inherited.Providers.
import inherited.Mail.{Mailer, Driver, custom}.
pub type Offline.
pub type Online.
pub impl Driver for Offline {
    (driver: Offline) deliver(n: Int): Int -> n - 1.
}.
pub impl Driver for Online {
    (driver: Online) deliver(n: Int): Int -> n + 1.
    (driver: Online) mailer(): Mailer -> custom().
}.
"#,
        r#"
module inherited.Mail.
pub trait Driver[D] {
    (driver: D) deliver(n: Int): Int.
    (driver: D) mailer(): Mailer -> transport(driver).
}.
pub struct Mailer { send: (Int) -> Int }.
pub custom(): Mailer -> Mailer { send: (n: Int) -> n + 10 }.
transport(driver: Driver): Mailer ->
    Mailer { send: (n: Int) -> driver.deliver(n) }.
pub (m: Mailer) perform(n: Int): Int ->
    let run = m.send;
    run(n).
"#,
    ]);
}
