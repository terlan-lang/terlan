//! Preserve both outputs of an imported trait across direct matches and lets.
use super::{caller_type, fs, run, write_provider, DOMAINS};

fn check_handler(call: &str, bind: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(
        root.join("src/provider/Contract.terl"),
        r#"module provider.Contract.
import std.core.Result.{Result}.
pub trait Handler[P, M, O, E] {
    (p: P) handle(m: M): Result[O, E].
}.
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/provider/Router.terl"),
        r#"module provider.Router.
import provider.Contract.{Handler}.
import std.core.Result.{Result, Ok, Err}.
pub struct Router[T] { payload: T }.
pub constructor Router[T] { (value: T): Router[T] -> Router {payload: value} }.
pub impl Handler[Bool, T, {Bool, T}] for Router[T] {
    (r: Router[T]) handle(flag: Bool): Result[T, {Bool, T}] ->
        if {flag -> Ok(r.payload); _ -> Err({false, r.payload})}.
}.
"#,
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import std.core.Option.{Option}.
import std.core.Result.{Result, Ok, Err}.
import std.vm.{Bytes, BitString}.
import std.collections.List.
import provider.Contract.{Handler}.
import provider.Router.
route[P: Handler[M, O, E], M, O, E](p: P, m: M): Result[O, E] -> p.handle(m).
"#,
    );
    let mut checks = String::new();
    let mut repeated = String::new();
    for i in 0..DOMAINS.len() {
        let call = call.replace('$', caller_type(i));
        let matched = if bind {
            format!("let reply = {call};\n    case reply")
        } else {
            format!("case {call}")
        };
        let verify = format!(
            r#"verify{i}(flag: Bool): Bool ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let selected = if {{flag -> a; _ -> b}};
    let router = Router(selected);
    {matched} {{
        Ok(value) -> flag and Domains.scalar{i}(value) and value == selected;
        Err({{marker, value}}) -> not flag and not marker and Domains.scalar{i}(value) and value == selected
    }}.
"#
        );
        source.push_str(&verify);
        if call.starts_with("route[") && !bind {
            // The second caller must reuse the signature from the first.
            repeated.push_str(&verify.replace("verify", "repeat"));
            checks.push_str(&format!(
                "assert(repeat{i}(true)); assert(repeat{i}(false));\n"
            ));
        }

        checks.push_str(&format!(
            "assert(verify{i}(true)); assert(verify{i}(false));\n"
        ));
    }
    fs::write(
        root.join("Handlers.terls"),
        source + &repeated + &checks + "Unit.\n",
    )
    .unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Handlers.terls"], true);
    }
}

#[test]
fn direct_handler_outputs_preserve_value_domains() {
    check_handler("router.handle(flag)", false);
}

#[test]
fn inferred_handler_outputs_preserve_value_domains() {
    check_handler("route(router, flag)", false);
}

const EXPLICIT: &str = "route[Router[$], Bool, $, {Bool, $}](router, flag)";

#[test]
fn explicit_handler_outputs_preserve_value_domains() {
    check_handler(EXPLICIT, false);
}

#[test]
fn bound_handler_outputs_preserve_value_domains() {
    check_handler(EXPLICIT, true);
}

fn returned_runner(invocation: &str, body: &str) {
    super::run_with_modules(
        &[(
            "Runner",
            &format!(
                r#"module provider.Runner.
import std.vm.Process.
pub struct Runner[T] {{ invoke: (Bool, () -> T) -> T }}.
resume[T](load: () -> T): T -> let _pause = Process.yield_now(); load().
pub runner[T](fallback: T): Runner[T] ->
    Runner {{invoke: (flag, load) -> if {{flag -> {body}; _ -> fallback}}}}.
pub dispatch[T](value: Runner[T], flag: Bool, load: () -> T): T ->
    value.invoke(flag, load).
"#,
            ),
        )],
        "import provider.Runner.{Runner, runner, dispatch}.\n",
        |i| {
            format!(
                r#"let current = runner(b);
    let load = (() -> a);
    {invocation};
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn nested_callback_direct_field_retains_its_callable_parameter() {
    returned_runner("let answer = current.invoke(flag, load)", "load()");
}

#[test]
fn nested_callback_projected_field_retains_its_callable_parameter() {
    returned_runner(
        "let run = current.invoke; let answer = run(flag, load)",
        "load()",
    );
}

#[test]
fn nested_callback_forwarded_through_an_export() {
    returned_runner("let answer = dispatch(current, flag, load)", "load()");
}

#[test]
fn nested_callback_invoked_after_a_suspension() {
    returned_runner("let answer = dispatch(current, flag, load)", "resume(load)");
}

#[test]
fn bound_result_preserves_generic_payloads_across_binders() {
    check_reader(
        "Reading[T]",
        "Reading[T] { value: T }",
        "p.value",
        "s.item.value",
    );
}

#[test]
fn bound_result_preserves_concrete_payloads_across_binders() {
    check_reader(
        "Reading",
        "Reading { value: Bool }",
        "flag",
        "s.owner.value",
    );
}

fn check_reader(output: &str, declaration: &str, value: &str, field: &str) {
    super::run_with_modules(
        &[("Reader", &r#"module provider.Reader.
import std.core.Result.{Result, Ok, Err}.
pub trait Read[P, S, F] {
    (p: P) read(flag: Bool): Result[S, F].
}.
pub type Failed.
pub struct $declaration.
pub struct Reader[T] { value: T }.
pub constructor Reader[T] { (value: T): Reader[T] -> Reader {value: value} }.
pub impl Read[$output, Failed] for Reader[T] {
    (p: Reader[T]) read(flag: Bool): Result[$output, Failed] ->
        if {flag -> Ok(Reading {value: $value}); _ -> Err(Failed)}.
}.
pub struct Sample[P, S] { owner: P, item: S }.
pub constructor Sample[P, S] {
    (p: P, s: S): Sample[P, S] -> Sample {owner: p, item: s}
}.
sample[Owner: Read[Value, Failure], Value, Failure](p: Owner, flag: Bool): Result[{Sample[Owner, Value], Bool}, Failure] ->
    case p.read(flag) {
        Ok(v) -> Ok({Sample(p, v), flag});
        Err(reason) -> Err(reason)
    }.
pub collect[P: Read[S, F], S, F](p: P, flag: Bool): Result[{Sample[P, S], Bool}, F] ->
    sample(p, flag).
"#.replace("$declaration", declaration).replace("$output", output).replace("$value", value))],
        "import provider.Reader.{Read, Failed, Reading, Reader, Sample, collect}.\nimport std.core.Result.{Result, Ok, Err}.\n",
        |i| format!(r#"case collect(Reader(a), flag) {{
        Ok({{s, check}}) -> flag and check and Domains.scalar{i}({field}) and {field} == a;
        Err(Failed) -> not flag
    }}"#),
    );
}

#[test]
fn bound_result_keeps_a_concrete_provider_inside_a_generic_product() {
    super::run_with_modules(
        &[("Reader", r#"module provider.Reader.
import std.core.Result.{Result, Ok, Err}.
pub trait Read[P, S, F] {
    (p: P) read(): Result[S, F].
}.
pub type Failed.
pub struct Reading { ready: Bool }.
pub struct Reader { ready: Bool }.
pub constructor Reader { (flag: Bool): Reader -> Reader {ready: flag} }.
pub impl Read[Reading, Failed] for Reader {
    (p: Reader) read(): Result[Reading, Failed] ->
        if {p.ready -> Ok(Reading {ready: p.ready}); _ -> Err(Failed)}.
}.
pub struct Sample[P, S] { owner: P, item: S }.
pub constructor Sample[P, S] {
    (p: P, s: S): Sample[P, S] -> Sample {owner: p, item: s}
}.
sample[Owner: Read[Value, Failure], Value, Failure, T](p: Owner, v: T): Result[{Sample[Owner, Value], T}, Failure] ->
    case p.read() {
        Ok(s) -> Ok({Sample(p, s), v});
        Err(reason) -> Err(reason)
    }.
pub collect[P: Read[S, F], S, F, T](p: P, v: T): Result[{Sample[P, S], T}, F] ->
    sample(p, v).
"#)],
        "import provider.Reader.{Read, Failed, Reading, Reader, Sample, collect}.\nimport std.core.Result.{Result, Ok, Err}.\n",
        |i| format!(r#"case collect(Reader(flag), a) {{
        Ok({{s, v}}) -> flag and s.item.ready and Domains.scalar{i}(v) and v == a;
        Err(Failed) -> not flag
    }}"#),
    );
}

#[test]
fn stored_and_parameter_callbacks_with_the_same_signature_resume_independently() {
    super::run_with_modules(
        &[(
            "Switch",
            r#"module provider.Switch.
import std.vm.Process.
pub struct Switch[T] { read: () -> T }.
pub switch[T](fallback: T): Switch[T] ->
    Switch {read: () -> let _pause = Process.yield_now(); fallback}.
pub choose[T](value: Switch[T], flag: Bool, load: () -> T): T ->
    if {flag -> load(); _ -> value.read()}.
"#,
        )],
        "import provider.Switch.{Switch, switch, choose}.\n",
        |i| {
            format!(
                r#"let current = switch(b);
    let load = (() -> a);
    let answer = choose(current, flag, load);
    Domains.scalar{i}(answer) and answer == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

fn escaping_stages(body: &str) {
    super::run_with_modules(
        &[(
            "Stages",
            &format!(
                r#"module provider.Stages.
import std.vm.Process.
import std.collections.List.
pause[T](value: T): T -> let _p = Process.yield_now(); value.
combine[T](left: T, right: T): {{T, T}} -> let _p = Process.yield_now(); {{left, right}}.
unpack[T](values: List[T], fallback: T): {{T, T}} ->
    let _p = Process.yield_now();
    case values {{ [value] -> {{value, fallback}}; _ -> {{fallback, fallback}} }}.
pub stages[T](seed: T): ((T) -> {{T, T}}) ->
    (value) -> {body}.
"#
            ),
        )],
        "import provider.Stages.\n",
        |i| {
            format!(
                r#"let seed = if {{flag -> a; _ -> b}};
    let input = if {{flag -> b; _ -> a}};
    let apply = Stages.stages(seed);
    let {{first, last}} = apply(input);
    Domains.scalar{i}(first) and Domains.scalar{i}(last) and first == seed and last == input"#
            )
        },
    );
}

#[test]
fn escaping_stages_keep_suspended_siblings_in_order() {
    escaping_stages("combine(pause(seed), pause(value))");
}

#[test]
fn escaping_stages_keep_nested_yields_and_outer_captures() {
    escaping_stages("pause(combine(pause(pause(seed)), value))");
}

#[test]
fn escaping_stages_keep_the_list_element_across_the_next_yield() {
    escaping_stages("unpack(pause([seed]), pause(value))");
}

fn escaping_argument(body: &str) {
    capture_argument(body, "seed: T, ", "input, ", "callback(input)");
}

fn capture_argument(body: &str, parameter: &str, argument: &str, invocation: &str) {
    super::run_with_modules(
        &[(
            "Forward",
            &format!(
                r#"module provider.Forward.
import std.vm.Process.
pub suspend[T](value: T): T -> let _pause = Process.yield_now(); value.
pub capture[T](flag: Bool, {parameter}apply: (T) -> T): ((T) -> T) ->
    {body}.
"#
            ),
        )],
        "import provider.Forward.\n",
        |i| {
            format!(
                r#"let input = if {{flag -> a; _ -> b}};
    let callback = Forward.capture(flag, {argument}(item) -> Forward.suspend(item));
    let answer = {invocation};
    Domains.scalar{i}(answer) and answer == input"#
            )
        },
    );
}

#[test]
fn escaping_argument_returns_a_wrapper_over_another_callable() {
    escaping_argument("(item) -> apply(item)");
}

#[test]
fn escaping_argument_alias_keeps_the_captured_signature() {
    escaping_argument("let saved = apply; (item) -> saved(item)");
}

#[test]
fn escaping_argument_executes_both_callback_branches() {
    escaping_argument(
        "if {flag -> ((item) -> suspend(apply(item))); _ -> ((item) -> apply(suspend(item)))}",
    );
}

#[test]
fn escaping_argument_shadowed_by_the_lambda_parameter() {
    escaping_argument("(apply) -> suspend(apply)");
}

#[test]
fn returned_callback_infers_its_input_from_the_later_invocation() {
    capture_argument("(item) -> apply(item)", "", "", "callback(input)");
}

#[test]
fn returned_callback_infers_its_input_after_an_alias() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let saved = callback; saved(input)",
    );
}

#[test]
fn returned_callback_infers_its_input_after_a_suspension() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "callback(Forward.suspend(input))",
    );
}

#[test]
fn returned_callback_infers_distinct_parameters_from_one_invocation() {
    super::run_with_modules(
        &[(
            "Pair",
            r#"module provider.Pair.
import std.vm.Process.
pub resume[T](value: T): T -> let _p = Process.yield_now(); value.
pub pair[L, R](apply: (L, R) -> {R, L}): ((L, R) -> {R, L}) ->
    (left, right) -> apply(left, right).
"#,
        )],
        "import provider.Pair.\n",
        |i| {
            format!(
                r#"let input = if {{flag -> a; _ -> b}};
    let callback = Pair.pair((left, right) -> Pair.resume({{right, left}}));
    let {{found, selected}} = callback(flag, input);
    Domains.scalar{i}(found) and found == input and selected == flag"#
            )
        },
    );
}

#[test]
fn returned_callback_rejects_conflicting_inputs_after_copying() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    let mut source = String::from(
        "import provider.Domains.\nimport std.core.Unit.\ncapture[T](apply: (T) -> T): ((T) -> T) -> (v) -> apply(v).\n"
    );
    for (i, (ty, ..)) in DOMAINS.iter().enumerate() {
        // Dynamic and Term accept any scalar. Keep a closed outer type
        // around those values to make the second invocation incompatible.
        let input = match *ty {
            "Term" | "Dynamic" => format!("[Domains.left{i}()]"),
            _ => format!("Domains.left{i}()"),
        };
        let wrong = if *ty == "Bool" { "17" } else { "false" };
        source.push_str(&format!(
            "wrong{i}(): Bool -> let callback = capture((item) -> item); let saved = callback; let _first = callback({input}); let _second = saved({wrong}); true.\n"
        ));
    }
    fs::write(root.join("Invalid.terls"), source + "Unit.\n").unwrap();
    let errors = run(root, &["check", "Invalid.terls"], false);
    for i in 0..DOMAINS.len() {
        assert!(errors.contains(&format!("wrong{i}()")), "{errors}");
    }
    assert_eq!(
        errors.matches("error[type_mismatch]").count(),
        DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn returned_callback_infers_a_copied_argument_in_a_nested_binding() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let supplied = input; callback(supplied)",
    );
}

#[test]
fn returned_callback_infers_a_suspended_argument_in_a_nested_binding() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let supplied = Forward.suspend(input); callback(supplied)",
    );
}

#[test]
fn returned_callback_keeps_the_argument_before_inner_shadowing() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let supplied = input; let input = flag; callback(supplied)",
    );
}

#[test]
fn returned_callback_ignores_a_shadowed_call_outside_its_scope() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let _other = (let callback = ((v: Bool) -> v); callback(flag)); callback(input)",
    );
}

#[test]
fn returned_callback_infers_projected_input_after_a_suspension() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let {_, supplied} = Forward.suspend({flag, input}); callback(supplied)",
    );
}

fn suspended_shadow(nested: &str) {
    super::run_domains(
        r#"import std.vm.Process.
park[T](value: T): T -> let _p = Process.yield_now(); value.
"#,
        |i| {
            format!(
                r#"let input = if {{flag -> a; _ -> b}};
    let other = if {{flag -> b; _ -> a}};
    let answer = {nested};
    Domains.scalar{i}(answer) and answer == other
        and Domains.scalar{i}(input) and input == (if {{flag -> a; _ -> b}})"#
            )
        },
    );
}

#[test]
fn suspended_shadow_distinguishes_values_with_the_same_layout() {
    suspended_shadow("let input = other; park(input)");
}

#[test]
fn suspended_shadow_reads_the_outer_value_before_writeback() {
    suspended_shadow("let input = if {input == other -> input; _ -> other}; park(input)");
}

#[test]
fn suspended_shadow_restores_the_original_after_multiple_calls() {
    suspended_shadow("let input = park(other); park(input)");
}

#[test]
fn suspended_shadow_in_an_argument_ends_before_the_next_argument() {
    suspended_shadow("let {found, saved} = {(let input = other; park(input)), park(input)}; if {saved == input -> found; _ -> input}");
}

#[test]
fn suspended_pattern_restores_the_outer_value_after_a_case() {
    suspended_shadow("case other {input -> park(input)}");
}

#[test]
fn suspended_pattern_restores_the_outer_value_after_destructuring() {
    suspended_shadow("let {input, _} = {other, flag}; park(input)");
}

#[test]
fn suspended_pattern_restores_the_outer_value_after_a_guard() {
    suspended_shadow(
        "case {other, flag} {{input, true} -> park(input); {input, false} -> park(input)}",
    );
}

#[test]
fn suspended_pattern_restores_the_outer_value_after_a_direct_yield() {
    suspended_shadow("let input = other; let _pause = Process.yield_now(); input");
}

#[test]
fn suspended_pattern_restores_a_binding_after_a_join() {
    suspended_shadow("if {flag -> let input = other; park(input); _ -> park(other)}");
}

fn suspended_parameter(initialize: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
park[T](value: T): T -> let _p = Process.yield_now(); value.
select[T](input: T, other: T): {{T, T}} ->
    let found = {initialize};
    {{found, input}}.
"#
        ),
        |i| {
            format!(
                r#"let first = if {{flag -> a; _ -> b}};
    let last = if {{flag -> b; _ -> a}};
    let {{found, saved}} = select(first, last);
    Domains.scalar{i}(found) and Domains.scalar{i}(saved)
        and found == last and saved == first"#
            )
        },
    );
}

#[test]
fn suspended_pattern_preserves_a_shadowed_function_parameter() {
    suspended_parameter("case other {input -> park(input)}");
}

#[test]
fn suspended_pattern_preserves_a_parameter_across_tuple_matches() {
    suspended_parameter("case {other, input} {{input, _} -> park(input)}");
}

#[test]
fn suspended_pattern_restores_the_original_across_a_list_match() {
    suspended_parameter("case [other] {[input] -> park(input); _ -> input}");
}

#[test]
fn suspended_pattern_keeps_a_parameter_visible_after_a_branch() {
    suspended_parameter("let input = other; park(input)");
}

#[test]
fn nested_scope_retains_a_parameter_after_try_success() {
    suspended_parameter("try park(other) {input -> park(input) catch _ -> input}");
}

#[test]
fn nested_scope_retains_a_parameter_after_two_pattern_matches() {
    suspended_parameter("case {other, input} {{input, old} -> let saved = case old {input -> park(input)}; if {saved == old -> park(input); _ -> old}}");
}

#[test]
fn nested_scope_retains_the_binding_after_a_range() {
    suspended_shadow("let saved = input; let values = [if {input == 2 -> other; _ -> saved} | input <- 1 .. 2]; case values { [first, tail] -> if {first == input -> park(tail); _ -> input}; _ -> input }");
}

fn grouped_shadow(first: &str, second: &str, success: &str, failure: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{None, Option, Some}}.
import std.core.Result.{{Err, Ok, Result}}.
lookup[T](flag: Bool, value: T): Option[T] ->
    let _p = Process.yield_now();
    if {{flag -> Some(value); _ -> None}}.
accept[T](flag: Bool, value: T): Result[T, T] ->
    let _p = Process.yield_now();
    if {{flag -> Ok(value); _ -> Err(value)}}.
select[T](input: T, other: T, first: Bool, second: Bool): {{T, T}} ->
    let found = when {{ {first}; {second} }} else {{ {failure} }};
        {success};
    {{found, input}}.
"#
        ),
        |i| {
            format!(
                r#"let outer = if {{flag -> a; _ -> b}};
    let inner = if {{flag -> b; _ -> a}};
    let {{yes, original}} = select(outer, inner, true, true);
    let {{early, saved}} = select(outer, inner, false, true);
    let {{late, kept}} = select(outer, inner, true, false);
    Domains.scalar{i}(yes) and Domains.scalar{i}(early) and Domains.scalar{i}(late)
        and yes == inner and early == outer and late == inner
        and original == outer and saved == outer and kept == outer"#
            )
        },
    );
}

#[test]
fn nested_scope_keeps_the_first_match_visible_to_the_second() {
    grouped_shadow(
        "Some(input) <- lookup(first, other)",
        "Ok(value) <- accept(second, input)",
        "value",
        "Err(reason) -> reason; _ -> input",
    );
}

#[test]
fn nested_scope_restores_the_original_after_a_fallback_pattern() {
    grouped_shadow(
        "Some(item) <- lookup(first, other)",
        "Ok(value) <- accept(second, item)",
        "value",
        "Err(input) -> input; _ -> input",
    );
}

#[test]
fn nested_scope_retains_the_original_after_the_last_match() {
    grouped_shadow(
        "Some(item) <- lookup(first, other)",
        "Ok(input) <- accept(second, item)",
        "input",
        "Err(reason) -> reason; _ -> input",
    );
}

#[test]
fn nested_invocation_in_a_conditional() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "if {flag -> callback(input); _ -> callback(input)}",
    );
}

#[test]
fn nested_invocation_in_a_suspending_argument() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "Forward.suspend(callback(input))",
    );
}

#[test]
fn nested_invocation_in_a_case_with_a_bound_input() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case input {value -> callback(value)}",
    );
}

#[test]
fn nested_invocation_in_a_tuple_pattern() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case {flag, input} {{_, value} -> callback(value)}",
    );
}

#[test]
fn nested_invocation_in_a_tuple_value() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let {_, value} = {flag, callback(input)}; value",
    );
}

#[test]
fn nested_invocation_in_a_branch_with_a_shadowed_sibling() {
    capture_argument("(item) -> apply(item)", "", "", "case flag {true -> let callback = ((v: Bool) -> v); if {callback(flag) -> input; _ -> b}; false -> callback(input)}");
}

#[test]
fn nested_invocation_in_a_list_value() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case [callback(input)] {[only] -> only; _ -> input}",
    );
}

#[test]
fn nested_scope_retains_a_parameter_after_try_destructuring() {
    suspended_parameter("try park({input, other}) {{_, input} -> park(input) catch _ -> input}");
}

#[test]
fn nested_scope_retains_a_parameter_after_try_result_is_forwarded() {
    suspended_parameter(
        "let saved = try park(other) {input -> input catch _ -> input}; park(saved)",
    );
}

#[test]
fn nested_invocation_in_a_protected_arm() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "try Forward.suspend(input) {value -> callback(value) catch _ -> input}",
    );
}

#[test]
fn nested_invocation_in_an_alias_inside_a_branch() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "if {flag -> let next = callback; next(input); _ -> input}",
    );
}

#[test]
fn nested_invocation_in_a_case_with_an_inner_shadow() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case flag {true -> let input = Forward.suspend(a); callback(input); false -> input}",
    );
}

#[test]
fn scoped_callback_protected_input() {
    capture_argument("(item) -> apply(item)", "", "", "let supplied = try Forward.suspend(input) {value -> value catch _ -> input}; callback(supplied)");
}

#[test]
fn scoped_callback_protected_result() {
    capture_argument("(item) -> apply(item)", "", "", "let item = try Forward.suspend(input) {value -> callback(value) catch _ -> input}; Forward.suspend(item)");
}

#[test]
fn scoped_callback_lambda_capture() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let use_saved = (() -> callback(input)); use_saved()",
    );
}

#[test]
fn scoped_callback_generator_capture() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case [callback(input) | index <- 1 .. 2] {[first, _] -> first; _ -> input}",
    );
}

#[test]
fn scoped_callback_generator_binding() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case [callback(value) | value <- [input]] {[first] -> first; _ -> input}",
    );
}

#[test]
fn scoped_callback_sibling_let() {
    capture_argument("(item) -> apply(item)", "", "", "let _ignore = (let input = flag; input); if {flag -> callback(input); _ -> callback(input)}");
}

#[test]
fn scoped_callback_list_pattern() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case [input] {[value] -> callback(value); _ -> input}",
    );
}

#[test]
fn scoped_callback_protected_tuple() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "try Forward.suspend({flag, input}) {{_, value} -> callback(value) catch _ -> input}",
    );
}

#[test]
fn catch_status_survives_specialization_and_suspension() {
    super::run_domains(
        r#"import std.vm.Process.
divide(d: Int): Int -> let _wait = Process.yield_now(); 84 div d.
copy_status[S](value: S): S -> value.
accepts(code: Int): Bool -> code > 0.
accepts(code: String): Bool -> false.
recover[T](divisor: Int, success: T, failure: T): T ->
    try divide(divisor) {
        quotient -> success
    catch
        code -> if { accepts(copy_status(code)) -> failure; _ -> success }
    }.
"#,
        |i| {
            format!(
                r#"let divisor = if {{ flag -> 0; _ -> 2 }};
    let actual = recover(divisor, a, b);
    let expected = if {{ flag -> b; _ -> a }};
    Domains.scalar{i}(actual) and actual == expected"#
            )
        },
    );
}

#[test]
fn catch_guard_and_bound_status_have_independent_result_types() {
    super::run_domains(
        r#"copy_status[S](value: S): S -> value.
"#,
        |i| {
            format!(
                r#"let divisor = if {{ flag -> 0; _ -> 2 }};
    let actual = try 84 div divisor {{
        quotient -> a
    catch
        status where status > 0 -> if {{ copy_status(status) != 0 -> b; _ -> a }};
        _ -> a
    }};
    let expected = if {{ flag -> b; _ -> a }};
    Domains.scalar{i}(actual) and actual == expected"#
            )
        },
    );
}

#[test]
fn catch_rejects_a_pattern_for_the_protected_result_type() {
    for (pattern, found) in [("true", "Bool"), (r#"Atom["error"]"#, "error")] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Invalid.terls"), format!(
            "import std.core.Unit.\nrecover(d: Int): Bool -> try d == 1 {{ value -> value catch {pattern} -> false }}.\nassert(recover(1));\nUnit.\n"
        )).unwrap();
        let error = run(root, &["check", "Invalid.terls"], false);
        assert!(error.contains("error[type_mismatch]"), "{error}");
        for (label, expected) in [("expected:", "Int"), ("found:", found)] {
            assert!(
                error.lines().any(|line| line
                    .split_once(label)
                    .is_some_and(|(_, value)| value.trim() == expected)),
                "{error}"
            );
        }
    }
}

#[test]
fn local_call_visibility_returns_after_nested_callback_scopes() {
    super::run_with_modules(
        &[(
            "Choices",
            r#"module provider.Choices.
import std.vm.Process.
select[T](value: T): T -> let _wait = Process.yield_now(); value.
pub choose[T](flag: Bool, a: T, b: T): T ->
    let chosen = case flag {
        true ->
            let select = ((value: T) -> b);
            let _inner = case a { select -> select };
            select(a);
        false -> select(a)
    };
    select(chosen).
"#,
        )],
        "import provider.Choices.\n",
        |i| {
            format!(
                r#"let result = Choices.choose(flag, a, b);
    Domains.scalar{i}(result) and result == (if {{flag -> b; _ -> a}})"#
            )
        },
    );
}

#[test]
fn nested_invocation_in_a_case_with_conditional_callbacks() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "case input {value -> if {flag -> callback(value); _ -> case callback(value) {answer -> answer}}}",
    );
}

#[test]
fn nested_invocation_across_suspending_case_inputs() {
    capture_argument(
        "(item) -> apply(item)",
        "",
        "",
        "let picked = case flag {true -> callback(input); false -> input};
         case (case flag {true -> picked; false -> callback(picked)}) {
             value -> if {flag or Forward.suspend(true) -> value; _ -> a}
         }",
    );
}
