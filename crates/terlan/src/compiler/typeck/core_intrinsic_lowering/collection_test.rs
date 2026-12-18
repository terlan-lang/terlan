//! Explicit collection type arguments must survive intrinsic lowering.

use super::*;
use crate::terlan_hir::{
    checked_in_std_interfaces_for_module, resolve_syntax_module_output_with_interfaces,
};
use crate::terlan_syntax::parse_module_as_syntax_output;

#[test]
fn typed_collection_constructors_preserve_all_type_arguments() {
    let syntax = parse_module_as_syntax_output(
        "module typed_collection_constructors.\n\
         import std.collections.{List, Map, Set}.\n\
         import std.core.Object.\n\
         pub list(): List[Int] -> List[Int]().\n\
         pub map(): Map[String, Int] -> Map[String, Int]().\n\
         pub object(): Object[Int] -> Object[Int]().\n\
         pub set(): Set[String] -> Set[String]().\n",
    )
    .expect("typed constructor source");
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    for (name, identity, expected) in [
        ("list", "std.collections.List.List", vec![CoreType::Int]),
        (
            "map",
            "std.collections.Map.Map",
            vec![CoreType::String, CoreType::Int],
        ),
        ("object", "std.core.Object.Object", vec![CoreType::Int]),
        ("set", "std.collections.Set.Set", vec![CoreType::String]),
    ] {
        let function = core
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect(name);
        let Some(CoreExpr::ConstructorCall {
            constructor_identity,
            type_args,
            args,
            ..
        }) = &function.clauses[0].body.core_expr
        else {
            panic!(
                "{name}: expected typed constructor: {:?}",
                function.clauses[0].body.core_expr
            );
        };
        assert_eq!(constructor_identity.as_deref(), Some(identity));
        assert_eq!(type_args, &expected);
        assert!(args.is_empty());
    }
}

/// The VM can reconstruct a missing result from the operand. Check the same
/// source here before specialization, including root calls in proof summaries.
#[test]
fn checked_intrinsics_keep_generic_and_nominal_results_in_core() {
    use CorePrimitiveIntrinsic as P;
    let syntax = parse_module_as_syntax_output(include_str!(
        "../../../../../../tests/types/IntrinsicResultTest.terl"
    ))
    .unwrap();
    let interfaces = checked_in_std_interfaces_for_module(&syntax);
    let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
    let (diagnostics, inputs) = crate::terlan_typeck::checked_lowering::capture(|| {
        type_check_syntax_module_output(&syntax, &resolved)
    });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let core = inputs.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved));
    let result = |name: &str, id| {
        let function = core.functions.iter().find(|f| f.name == name).unwrap();
        let Some(CoreExpr::Intrinsic(call)) = &function.clauses[0].body.core_expr else {
            panic!("expected a primitive result in {name}")
        };
        assert_eq!(call.id, CoreIntrinsicId::Primitive(id));
        assert!(
            !call.return_type.contains_dynamic() && !call.return_type.contains_deferred(),
            "{name}: {:?}",
            call.return_type
        );
        call.return_type.clone()
    };
    let mut generic = result("first", P::ListFirst);
    let lookup = result("lookup", P::MapGet);
    assert_ne!(generic, lookup);
    let empty = result("empty_direct", P::ListFirst);
    assert_ne!(empty, lookup);
    assert_ne!(result("empty_rest", P::ListRest), empty);
    generic.visit_names_mut(&mut |name| {
        if name == "T" {
            *name = "Mode".into();
        }
    });
    assert_eq!(generic, lookup);
    assert_eq!(result("converted", P::MapGet), lookup);
    assert_eq!(
        result("step", P::IteratorNext),
        result("next", P::IteratorNext)
    );
    let CoreType::Tuple(fields) = result("take", P::MapTake) else {
        panic!("take must return the optional value and remaining map")
    };
    assert_eq!(fields[0], CoreTupleTypeElem::Type(lookup));
}

/// Both forms are empty, so executing the None branch alone cannot tell
/// whether the compiler preserved the explicit element contract.
#[test]
fn explicit_dynamic_is_distinct_from_an_unsolved_result() {
    let result = |constructor: &str| {
        let source = format!(
            r#"
module probe.OpenTest.
import std.collections.List.
import std.core.Option.{{None, Some}}.
pub unconstrained_empty(): Bool ->
    case {constructor}.first() {{ None -> true; Some(_) -> false }}.
"#
        );
        let syntax = parse_module_as_syntax_output(&source).unwrap();
        let interfaces = checked_in_std_interfaces_for_module(&syntax);
        let resolved = resolve_syntax_module_output_with_interfaces(&syntax, &interfaces).module;
        let (diagnostics, inputs) = crate::terlan_typeck::checked_lowering::capture(|| {
            type_check_syntax_module_output(&syntax, &resolved)
        });
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let core = inputs.lower(|| lower_syntax_module_output_to_core(&syntax, &resolved));
        let function = core
            .functions
            .iter()
            .find(|f| f.name == "unconstrained_empty")
            .unwrap();
        let Some(CoreExpr::Case { scrutinee, .. }) = &function.clauses[0].body.core_expr else {
            panic!("expected case");
        };
        let CoreExpr::Intrinsic(call) = scrutinee.as_ref() else {
            panic!("expected list intrinsic")
        };
        assert_eq!(
            call.id,
            CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::ListFirst)
        );
        call.return_type.clone()
    };
    let open = result("List()");
    assert!(
        open.contains_deferred() && !open.contains_dynamic(),
        "{open:?}"
    );
    let dynamic = result("List[Dynamic]()");
    assert!(
        dynamic.contains_dynamic() && !dynamic.contains_deferred(),
        "{dynamic:?}"
    );
}
