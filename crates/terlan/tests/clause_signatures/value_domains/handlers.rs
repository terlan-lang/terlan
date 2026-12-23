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
