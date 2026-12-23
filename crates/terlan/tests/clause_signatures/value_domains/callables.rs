//! Exercise callback and projection results through the package boundary.
use super::{run_domains, run_with_modules};

const RELAY: &str = "relay[T](value: T, f: (T) -> T): T -> f(value).\n";
const FACTORY: &str = "keep[T](v: T): (T) -> T -> (_unused: T) -> v.\n";

fn check(modules: &[(&str, &str)], declarations: &str, bindings: &str) {
    run_with_modules(modules, declarations, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    {bindings};
    Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn branch_factories_preserve_value_domains() {
    check(
        &[],
        &format!("{RELAY}{FACTORY}"),
        "let answer = relay(a, if {flag -> keep(a); _ -> keep(b)})",
    );
}

#[test]
fn matched_factories_preserve_value_domains() {
    let source = format!(
        r#"import std.core.Option.{{Option, None, Some}}.
{RELAY}{FACTORY}choose[T](v: Option[T], other: T): (T) -> T ->
    case v {{Some(item) -> keep(item); None -> keep(other)}}.
"#
    );
    check(
        &[],
        &source,
        "let answer = relay(a, choose(if {flag -> Some(a); _ -> None}, b))",
    );
}

#[test]
fn repeated_callbacks_preserve_value_domains() {
    let source = format!("{FACTORY}twice[T](value: T, f: (T) -> T): T -> f(f(value)).\n");
    check(&[], &source, "let answer = twice(a, keep(selected))");
}

#[test]
fn lexical_callbacks_preserve_value_domains() {
    let source = format!("{RELAY}invoke[T](v: T, relay: (T) -> T): T -> relay(v).\n");
    check(
        &[],
        &source,
        r#"let first = relay(a, (v) -> v);
    let relay = ((v) -> if {flag -> v; _ -> b});
    let answer = invoke(first, relay)"#,
    );
}

#[test]
fn aliased_callbacks_shadow_generics_in_each_domain() {
    check(
        &[],
        r#"choose[T](v: T): T -> v.
invoke[T](v: T, f: (T) -> T): T -> f(v).
"#,
        r#"let first = choose(a);
    let choose = ((v) -> if {flag -> v; _ -> b});
    let alias = choose;
    let answer = invoke(first, alias)"#,
    );
}

#[test]
fn list_callback_results_preserve_value_domains() {
    run_domains(RELAY, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = [relay(a, (x) -> if {{flag -> x; _ -> b}}), relay(b, (x) -> x)];
    Domains.items{i}(values) and values == [selected, b]"#
        )
    });
}

#[test]
fn comprehension_callback_results_preserve_value_domains() {
    run_domains(RELAY, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = [{{relay(v, (x) -> if {{flag -> x; _ -> b}}), v}} | v <- [a, b]];
    case values {{
        [{{first, _}} | _] -> Domains.scalar{i}(first) and values == [{{selected, a}}, {{b, b}}];
        _ -> false
    }}"#
        )
    });
}

const OBSERVATION: (&str, &str) = (
    "Observation",
    r#"module provider.Observation.
pub struct Observation[T] { payload: T }.
pub constructor Observation[T] { (value: T): Observation[T] -> Observation {payload: value} }.
pub (value: Observation[T]) extract(): T -> value.payload.
"#,
);

const STATE: (&str, &str) = (
    "State",
    r#"module provider.State.
import provider.Observation.
pub struct State[S, T] { existing: S, current: Observation[T] }.
pub constructor State[S, T] {
    (existing: S, current: Observation[T]): State[S, T] -> State {existing: existing, current: current}
}.
pub (state: State[S, T]) observed(): Observation[T] -> state.current.
"#,
);

const BATCH: (&str, &str) = (
    "Batch",
    r#"module provider.Batch.
import provider.State.
import provider.Observation.
pub struct Batch[S, T] { state: State[S, T] }.
pub constructor Batch[S, T] {
    (state: State[S, T]): Batch[S, T] -> Batch {state: state}
}.
pub (batch: Batch[S, T]) latest(): T -> batch.state.observed().extract().
"#,
);

#[test]
fn nested_record_receivers_preserve_value_domains() {
    check(
        &[OBSERVATION, STATE, BATCH],
        "import provider.Observation.\nimport provider.State.\nimport provider.Batch.\n",
        "let batch = Batch(State(flag, Observation(selected))); let answer = batch.latest()",
    );
}

const READ: &str =
    "import provider.Observation.\nread[T](value: Observation[T]): T -> value.payload.\n";

#[test]
fn private_record_projections_preserve_value_domains() {
    check(
        &[OBSERVATION],
        READ,
        "let obs = Observation(selected); let answer = read(obs)",
    );
}

#[test]
fn recursive_record_projections_preserve_value_domains() {
    check(
        &[OBSERVATION],
        r#"import provider.Observation.
read[T](value: Observation[T], more: Bool): T ->
    if {more -> read(value, false); _ -> value.payload}.
"#,
        "let answer = read(Observation(selected), true)",
    );
}

#[test]
fn returned_record_projections_preserve_value_domains() {
    let source = format!("{READ}access[T](_example: T): (Observation[T]) -> T -> read.\n");
    check(
        &[OBSERVATION],
        &source,
        "let call = access(selected); let answer = call(Observation(selected))",
    );
}
