//! Compatibility helpers for focused NativeIR lowering tests.

use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::{CoreFunction, CoreTupleTypeElem, CoreType};

use super::{
    lower_native_function_with_callables, NativeConstructorLayouts, NativeContinuation,
    NativeFunction, NativeFunctionLoweringEnvironment, NativeFunctionLoweringOutputs,
};

/// Lowers one function without application-level escaping-callable metadata.
pub(super) fn lower_native_function(
    module: &str,
    function: &CoreFunction,
    constructors: &NativeConstructorLayouts,
    stable_ids: &mut HashSet<u64>,
) -> Result<(NativeFunction, Vec<NativeContinuation>), String> {
    lower_native_function_with_callables(
        module,
        function,
        NativeFunctionLoweringEnvironment {
            identities: &HashMap::new(),
            function_types: &HashMap::new(),
            function_core_types: &HashMap::new(),
            callable_shapes: &HashMap::new(),
            constructors,
            suspending_functions: &HashSet::new(),
            call_profiles: &HashMap::new(),
            dynamic_call_profiles: &HashMap::new(),
        },
        NativeFunctionLoweringOutputs {
            lifted_functions: &mut Vec::new(),
            stable_ids,
        },
    )
}

/// Scalar, structural, nominal and callable witnesses for lowering tests.
pub(super) fn signature_payloads() -> [CoreType; 20] {
    let process = |payload| CoreType::Apply {
        constructor: "std.vm.Process.Process".into(),
        args: vec![payload],
    };
    let flags = |representation| CoreType::ValuedUnion {
        owner: "app.Flags".into(),
        representation: Box::new(representation),
    };
    [
        CoreType::Int,
        CoreType::Float,
        CoreType::Number,
        CoreType::Bool,
        CoreType::String,
        CoreType::Binary,
        CoreType::Atom,
        CoreType::Never,
        CoreType::unit(),
        CoreType::Named("std.vm.Bytes.Bytes".into()),
        CoreType::Named("app.Entry".into()),
        CoreType::AtomLiteral("done".into()),
        CoreType::IntLiteral(42),
        flags(CoreType::Int),
        process(CoreType::String),
        CoreType::List(Box::new(CoreType::Bool)),
        CoreType::Tuple(vec![CoreTupleTypeElem::Type(CoreType::Float)]),
        CoreType::Union(vec![
            CoreType::AtomLiteral("a".into()),
            CoreType::AtomLiteral("b".into()),
        ]),
        CoreType::Apply {
            constructor: "app.Wrapper".into(),
            args: vec![CoreType::Bool],
        },
        CoreType::Arrow {
            params: vec![CoreType::String],
            return_type: Box::new(CoreType::Float),
        },
    ]
}
