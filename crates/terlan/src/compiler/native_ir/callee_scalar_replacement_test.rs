use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{lower_syntax_module_output_to_core, type_check_syntax_module_output};

use super::callee_scalar_replacement::specialize_projection_callees;
use super::{NativeBinaryOperator, NativeExpr, NativeModule};

/// Produces checked CoreIR for one callee-specialization fixture.
fn checked_core(source: &str) -> crate::terlan_typeck::CoreModule {
    let syntax = parse_module_as_syntax_output(source).expect("callee-specialization source");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    lower_syntax_module_output_to_core(&syntax, &resolved)
}

/// Returns a module with one private projection helper and two call shapes.
fn projection_source() -> &'static str {
    "\
module callee_projection.\n\
\n\
pub struct Pair {\n\
    left: Int,\n\
    right: Int\n\
}.\n\
\n\
pub constructor Pair {\n\
    (left: Int, right: Int): Pair ->\n\
        Pair {left: left, right: right}\n\
}.\n\
\n\
sum_pair(pair: Pair): Int ->\n\
    pair.left + pair.right.\n\
\n\
pub direct(): Int ->\n\
    sum_pair(Pair(20, 22)).\n\
\n\
pub local(): Int ->\n\
    let pair = Pair(30, 12);\n\
    sum_pair(pair).\n"
}

/// Removes a projection-only private helper after rewriting all direct calls.
#[test]
fn private_projection_callee_is_removed_from_backend_core() {
    let mut cores = vec![checked_core(projection_source())];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");

    assert!(!cores[0]
        .functions
        .iter()
        .any(|function| function.name == "sum_pair"));
    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "direct"));
    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "local"));
}

/// Lowers constructor and local call arguments without managed allocation.
#[test]
fn private_projection_calls_lower_to_scalar_native_ir() {
    let core = checked_core(projection_source());
    let modules = NativeModule::lower_application(&[&core]).expect("native application");
    let direct = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "direct")
        .expect("direct native function");
    let local = modules
        .iter()
        .flat_map(|module| &module.functions)
        .find(|function| function.name == "local")
        .expect("local native function");

    for (function, left, right) in [(direct, 20, 22), (local, 30, 12)] {
        assert_eq!(
            function.body,
            NativeExpr::Binary {
                operator: NativeBinaryOperator::Add,
                operand_type: super::NativeType::Int,
                left: Box::new(NativeExpr::Int(left)),
                right: Box::new(NativeExpr::Int(right)),
            }
        );
        assert_eq!(function.params, Vec::new());
    }
}

/// Keeps public projection helpers on their declared managed ABI.
#[test]
fn public_projection_callee_is_not_specialized() {
    let source = projection_source().replace("sum_pair(pair: Pair)", "pub sum_pair(pair: Pair)");
    let mut cores = vec![checked_core(&source)];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");

    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "sum_pair" && function.public));
}

/// Keeps helpers that expose the complete aggregate identity.
#[test]
fn aggregate_identity_callee_is_not_specialized() {
    let mut cores = vec![checked_core(
        "\
module callee_identity.\n\
\n\
pub struct Pair { left: Int, right: Int }.\n\
pub constructor Pair {\n\
    (left: Int, right: Int): Pair -> Pair {left: left, right: right}\n\
}.\n\
identity(pair: Pair): Pair -> pair.\n\
pub direct(): Pair -> identity(Pair(20, 22)).\n",
    )];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");

    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "identity"));
}

/// Skips an unused candidate and still specializes a later callable helper.
#[test]
fn unused_projection_callee_does_not_block_later_candidate() {
    let source = projection_source().replace(
        "sum_pair(pair: Pair): Int ->",
        "unused(pair: Pair): Int -> pair.left.\n\nsum_pair(pair: Pair): Int ->",
    );
    let mut cores = vec![checked_core(&source)];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");

    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "unused"));
    assert!(!cores[0]
        .functions
        .iter()
        .any(|function| function.name == "sum_pair"));
}

/// Keeps a recursive projection helper when inlining leaves a recursive use.
#[test]
fn recursive_projection_callee_is_not_removed() {
    let mut cores = vec![checked_core(
        "\
module callee_recursive.\n\
\n\
pub struct Pair { left: Int, right: Int }.\n\
pub constructor Pair {\n\
    (left: Int, right: Int): Pair -> Pair {left: left, right: right}\n\
}.\n\
recursive(pair: Pair): Int -> pair.left + recursive(pair).\n\
pub direct(): Int -> recursive(Pair(20, 22)).\n",
    )];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");

    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "recursive"));
}

#[test]
fn projection_callee_survives_a_stored_function_reference() {
    let source = format!(
        "{}pub callback(): (Pair) -> Int -> sum_pair.",
        projection_source()
    );
    let mut cores = vec![checked_core(&source)];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");
    assert!(cores[0]
        .functions
        .iter()
        .any(|function| function.name == "sum_pair"));
}

#[test]
fn shadowed_projection_name_does_not_keep_the_helper_alive() {
    let source = format!(
        "{}pub shadow(sum_pair: Int): Int -> sum_pair.",
        projection_source()
    );
    let mut cores = vec![checked_core(&source)];
    specialize_projection_callees(&mut cores).expect("specialize projection callee");
    assert!(!cores[0]
        .functions
        .iter()
        .any(|function| function.name == "sum_pair"));
}

/// A private call must keep its originating declaration across inlining.
#[test]
fn provider_calls_keep_their_authority_in_specialized_projection_bodies() {
    use crate::terlan_typeck::CoreExpr;

    for (same_origin, calls_provider, retained) in [
        (false, true, true),
        (true, true, false),
        (false, false, false),
    ] {
        let mut core = checked_core(projection_source());
        for function in &mut core.functions {
            let helper = function.name == "sum_pair";
            if helper || same_origin {
                function.source = Some(function.source_declaration("app.Provider"));
                function.source.as_mut().unwrap().module = "app.Provider".into();
            }
            if helper && calls_provider {
                let body = &mut function.clauses[0].body.core_expr;
                let argument = body.take().unwrap();
                *body = Some(CoreExpr::Call {
                    type_args: vec![],
                    function: "app.Provider.hidden".into(),
                    args: vec![argument],
                });
            }
        }
        specialize_projection_callees(std::slice::from_mut(&mut core)).unwrap();
        assert_eq!(
            core.functions
                .iter()
                .any(|function| function.name == "sum_pair"),
            retained,
            "same origin {same_origin}, provider call {calls_provider}"
        );
    }
}

#[test]
fn a_local_projection_rewrite_keeps_external_specializations_linked() {
    use crate::terlan_typeck::CoreExpr;
    let provider = checked_core(projection_source());
    let mut caller = checked_core("module app.Caller. pub run(): Int -> 42.");
    let clone = &mut caller.functions[0];
    clone.source = Some(provider.functions[1].source_declaration(&provider.module));
    let mut call = provider
        .functions
        .iter()
        .find(|f| f.name == "direct")
        .unwrap()
        .clauses[0]
        .body
        .core_expr
        .clone()
        .unwrap();
    let CoreExpr::Call { function, .. } = &mut call else {
        panic!("direct helper call")
    };
    *function = format!("{}.sum_pair", provider.module);
    clone.clauses[0].body.core_expr = Some(call);
    let mut modules = vec![provider, caller];
    specialize_projection_callees(&mut modules).unwrap();
    assert!(modules[0]
        .functions
        .iter()
        .any(|f| f.name == "sum_pair" && !f.public));
}

#[test]
fn projection_rewrites_refresh_callers_in_either_declaration_order() {
    let helper = "through(pair: Pair): Int -> sum_pair(Pair(pair.left, pair.right)).\n";
    let entry = "pub via(): Int -> through(Pair(20, 22)).\n";
    for before in [true, false] {
        let source = if before {
            projection_source().replace("sum_pair(pair:", &format!("{helper}sum_pair(pair:"))
        } else {
            format!("{}{helper}", projection_source())
        };
        let mut core = checked_core(&(source + entry));
        specialize_projection_callees(std::slice::from_mut(&mut core)).unwrap();
        assert!(!core
            .functions
            .iter()
            .any(|f| matches!(f.name.as_str(), "through" | "sum_pair")));
        let via = core.functions.iter().find(|f| f.name == "via").unwrap();
        let body = via.clauses[0].body.core_expr.as_ref().unwrap();
        assert!(!super::application_calls::any_expression(
            body,
            &mut |expr| {
                matches!(expr, crate::terlan_typeck::CoreExpr::Call { function, .. }
                if matches!(function.as_str(), "through" | "sum_pair"))
            }
        ));
    }
}
