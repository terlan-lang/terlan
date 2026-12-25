//! Generator selection and continuation scheduling in comprehension lowering.

use super::*;
use crate::compiler::native_ir::{
    generic_specialization::{application_callable_templates, binding_chains},
    source_constructor_test::checked_source_cores,
};

#[test]
fn generator_plans_distinguish_runtime_ranges_and_user_iterables() {
    for name in ["Range", "std.range.Range", RANGE_TYPE] {
        assert!(matches!(
            generator_type(&CoreType::Named(name.into())),
            Some((GeneratorKind::Range, CoreType::Int))
        ));
    }
    for name in [
        "example.Range",
        "example.List",
        "example.Set",
        "example.Iterator",
        "example.Map",
    ] {
        assert!(generator_type(&CoreType::Named(name.into())).is_none());
        for args in [
            vec![],
            vec![CoreType::String],
            vec![CoreType::String, CoreType::Bool],
        ] {
            assert!(generator_type(&CoreType::Apply {
                constructor: name.into(),
                args
            })
            .is_none());
        }
    }
    let map = CoreType::Apply {
        constructor: "std.collections.Map.Map".into(),
        args: vec![CoreType::String, CoreType::Bool],
    };
    let Some((GeneratorKind::Collection(CorePrimitiveIntrinsic::MapIterator), item)) =
        generator_type(&map)
    else {
        panic!("expected a typed map iterator");
    };
    assert_eq!(
        item,
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::String),
            CoreTupleTypeElem::Type(CoreType::Bool)
        ])
    );
}

#[test]
fn comprehension_work_follows_generated_continuations() {
    let chain = "when {true <- flag} else {_ -> false};\n".repeat(19);
    let source = format!(
        "module staged.\n\
         pub scalar(flag: Bool): Bool -> let value = flag; value.\n\
         pub compare(flag: Bool): Bool -> {chain}\
         let items = [x | x <- [flag]]; items == [flag].\n\
         pub collect(flag: Bool): Bool -> {chain}\
         let items = [x | x <- [flag]];\
         when {{[true] <- items}} else {{_ -> false}}; true."
    );
    let mut cores = checked_source_cores(&[&source]);
    let templates = application_callable_templates(&cores);
    let core = &mut cores[0];
    let original = core.functions.len();
    let work = binding_chains::prepare(core, &templates, Work::observe);
    assert_eq!(work.len(), core.functions.len());
    let scalar = core
        .functions
        .iter()
        .position(|f| f.name == "scalar")
        .unwrap();
    assert!(!work[scalar].comprehension && !work[scalar].completed_effect);
    // A comparison may still need the collector's type. The literal
    // success/failure results allow a split before list expansion.
    let compare = core
        .functions
        .iter()
        .position(|f| f.name == "compare")
        .unwrap();
    assert!(work[compare].comprehension);
    assert!(work[original..].iter().any(|item| item.comprehension));
}
