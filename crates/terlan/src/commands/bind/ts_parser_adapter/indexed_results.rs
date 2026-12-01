//! Proves conditional results of keyed receiver calls for known host types.

use super::super::indexed_methods;
use super::{join, reference, substitute, terlan_type_name, ActiveAliases, Evaluator};
use super::{TsDeclaration, TsTypeRef};
use crate::support::js_binding_registry::{IndexedReceiverLookup, IndexedReceiverResult};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(
    declarations: &[TsDeclaration],
    evaluator: &Evaluator,
    include_programs: bool,
) -> Vec<IndexedReceiverLookup> {
    let parameters: BTreeMap<_, _> = declarations
        .iter()
        .filter_map(|declaration| {
            let (namespace, name, parameters, bounds) = match declaration {
                TsDeclaration::Interface(value) => (
                    &value.namespace,
                    &value.name,
                    &value.type_params,
                    &value.type_constraints,
                ),
                TsDeclaration::TypeAlias(value) => (
                    &value.namespace,
                    &value.name,
                    &value.type_params,
                    &value.type_constraints,
                ),
                _ => return None,
            };
            Some((
                join(namespace, &terlan_type_name(name)),
                (parameters, bounds),
            ))
        })
        .collect();
    indexed_methods::conditional_receiver_lookups(
        declarations,
        |name| {
            let alias = evaluator.aliases.get(name)?;
            let [parameter] = alias.type_params.as_slice() else {
                return None;
            };
            if alias.type_constraints.iter().any(Option::is_some) {
                return None;
            }
            let mut candidates = BTreeSet::new();
            let mut body = &alias.ty;
            let distributive = matches!(body, TsTypeRef::Conditional(condition)
            if condition.distribute_over.as_ref() == Some(parameter));
            while let TsTypeRef::Conditional(condition) = body {
                if condition.check != TsTypeRef::Named(parameter.clone()) {
                    return None;
                }
                if let TsTypeRef::Generic { name, args } = &condition.constraint {
                    if args
                        .iter()
                        .all(|arg| matches!(arg, TsTypeRef::Infer { bound: None, .. }))
                    {
                        candidates.insert(name);
                    }
                }
                body = &condition.else_type;
            }
            let cases = candidates
                .into_iter()
                .filter_map(|input| {
                    let (parameters, bounds) = parameters.get(input)?;
                    let symbols: Vec<_> = (0..parameters.len())
                        .map(|index| TsTypeRef::Named(format!("TIndexedSlot{index}")))
                        .collect();
                    let replacements = parameters
                        .iter()
                        .cloned()
                        .zip(symbols.iter().cloned())
                        .collect();
                    let mut active = ActiveAliases::default();
                    for (symbol, bound) in symbols.iter().zip(bounds.iter()) {
                        if let (TsTypeRef::Named(symbol), Some(mut bound)) = (symbol, bound.clone())
                        {
                            substitute(&mut bound, &replacements);
                            active.upper_bounds.insert(symbol.clone(), bound);
                        }
                    }
                    let application = TsTypeRef::Generic {
                        name: input.clone(),
                        args: symbols.clone(),
                    };
                    let mut selected = alias.ty.clone();
                    substitute(
                        &mut selected,
                        &BTreeMap::from([(parameter.clone(), application)]),
                    );
                    evaluator.normalize(&mut selected, &mut active);
                    let (output, arguments) = reference(&selected)?;
                    if !evaluator.interfaces.contains(output) {
                        return None;
                    }
                    Some(IndexedReceiverResult {
                        input: input.clone(),
                        input_arity: symbols.len(),
                        output: output.to_owned(),
                        output_arguments: arguments
                            .iter()
                            .map(|argument| symbols.iter().position(|symbol| symbol == argument))
                            .collect::<Option<_>>()?,
                    })
                })
                .collect();
            Some((cases, distributive))
        },
        include_programs,
    )
}
