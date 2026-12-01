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
