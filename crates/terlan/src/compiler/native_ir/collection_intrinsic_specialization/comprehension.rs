//! Sequential type recovery for checked list-comprehension generators.

use std::collections::HashMap;

use crate::terlan_typeck::{
    CoreExpr, CoreListComprehensionGenerator, CorePattern, CoreTupleTypeElem, CoreType,
};

use super::{
    bind_pattern, list_element, map_elements, set_element, specialize_expr, FunctionTypes,
};

pub(super) fn specialize_comprehension(
    yielded: &mut CoreExpr,
    generators: &mut [CoreListComprehensionGenerator],
    guards: &mut [CoreExpr],
    lift: &Option<String>,
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let mut scoped = variables.clone();
    for generator in generators {
        let source_type = specialize_expr(&mut generator.source, &scoped, functions, module)?;
        bind_generator(&generator.pattern, Some(&source_type), &mut scoped)?;
        if !matches!(generator.source, CoreExpr::Cast { .. }) {
            generator.source = CoreExpr::Cast {
                expr: Box::new(generator.source.clone()),
                target_type: source_type,
            };
        }
    }
    for guard in guards {
        let ty = specialize_expr(guard, &scoped, functions, module).or_else(|| {
            // A terminal effect can leave its output parameter unconstrained.
            // Only a checked effect guard supplies the missing Bool witness.
            let signature = match guard {
                CoreExpr::Call { function, args, .. } if !scoped.contains_key(function) => {
                    super::function_signature(functions, module, function, args.len())?
                }
                CoreExpr::RemoteCall {
                    module,
                    function,
                    args,
                    ..
                } => functions.get(&(module.clone(), function.clone(), args.len()))?,
                _ => return None,
            };
            super::super::list_comprehension::effect_guard_type(lift.as_deref(), &signature.result)
        });
        if let Some(ty) = ty {
            if !matches!(guard, CoreExpr::Cast { .. }) {
                *guard = CoreExpr::Cast {
                    expr: Box::new(guard.clone()),
                    target_type: ty,
                };
            }
        }
    }
    let yielded_type = specialize_expr(yielded, &scoped, functions, module)?;
    if !matches!(yielded, CoreExpr::Cast { .. }) {
        *yielded = CoreExpr::Cast {
            expr: Box::new(yielded.clone()),
            target_type: yielded_type.clone(),
        };
    }
    let result = CoreType::List(Box::new(yielded_type));
    Some(match lift {
        Some(container) => CoreType::Apply {
            constructor: container.clone(),
            args: vec![result],
        },
        None => result,
    })
}

/// Bind only after visiting the source, which can read an outer variable of
/// the same name. An unknown element still shadows that outer variable.
pub(in crate::compiler::native_ir) fn bind_generator(
    pattern: &CorePattern,
    source: Option<&CoreType>,
    locals: &mut HashMap<String, CoreType>,
) -> Option<()> {
    for name in super::super::expression::free_variable_analysis::pattern_bound_names(pattern) {
        locals.remove(&name);
    }
    let element = comprehension_element_type(source?)?;
    bind_pattern(pattern, &element, locals);
    Some(())
}

fn comprehension_element_type(source: &CoreType) -> Option<CoreType> {
    if let Some(item) = super::super::list_comprehension::iterator_element(source) {
        return Some(item.clone());
    }
    if let Some(element) = list_element(source).or_else(|| set_element(source)) {
        return Some(element.clone());
    }
    if let Some((key, value)) = map_elements(source) {
        return Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(key.clone()),
            CoreTupleTypeElem::Type(value.clone()),
        ]));
    }
    match source {
        CoreType::Named(name)
        | CoreType::Struct { name, .. }
        | CoreType::Apply {
            constructor: name, ..
        } if name.rsplit('.').next() == Some("Range") => Some(CoreType::Int),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::FunctionSignature;
    use super::*;

    #[test]
    fn only_effect_guards_receive_a_contextual_bool_witness() {
        let container = "std.core.Effect.Effect".to_string();
        let effect = |value| CoreType::Apply {
            constructor: container.clone(),
            args: vec![value],
        };
        let signature = |result| FunctionSignature {
            generic_params: vec!["T".into()],
            params: vec![],
            result,
        };
        let t = CoreType::Named("T".into());
        let functions = FunctionTypes::from([
            (
                ("test".into(), "stop".into(), 0),
                signature(effect(t.clone())),
            ),
            (("test".into(), "unknown".into(), 0), signature(t)),
        ]);
        let local = |name: &str| CoreExpr::Call {
            function: name.into(),
            args: vec![],
            type_args: vec![],
        };
        let mut guards = [
            local("stop"),
            CoreExpr::RemoteCall {
                module: "test".into(),
                function: "stop".into(),
                args: vec![],
                type_args: vec![],
            },
            local("unknown"),
            CoreExpr::Var("ready".into()),
        ];
        specialize_comprehension(
            &mut CoreExpr::Int(1),
            &mut [],
            &mut guards,
            &Some(container.clone()),
            &HashMap::from([("ready".into(), CoreType::Bool)]),
            &functions,
            "test",
        )
        .unwrap();
        for guard in &guards[..2] {
            assert!(
                matches!(guard, CoreExpr::Cast { target_type, .. } if target_type == &effect(CoreType::Bool))
            );
        }
        assert!(matches!(guards[2], CoreExpr::Call { .. }));
        assert!(matches!(
            guards[3],
            CoreExpr::Cast {
                target_type: CoreType::Bool,
                ..
            }
        ));
    }
}
