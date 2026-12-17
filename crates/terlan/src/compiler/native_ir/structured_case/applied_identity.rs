//! Reconcile nominal references with their expanded records in generic arguments.

use super::CoreType;

/// A parameter and a successful constructor binding can describe the same
/// application at different expansion depths. Preserve its concrete arguments
/// without widening an invariant parameter to a union.
pub(super) fn merge_application(left: &CoreType, right: &CoreType) -> Option<CoreType> {
    let (
        CoreType::Apply { constructor, args },
        CoreType::Apply {
            constructor: other,
            args: actual,
        },
    ) = (left, right)
    else {
        return None;
    };
    if constructor != other || args.len() != actual.len() {
        return None;
    }
    let args = args
        .iter()
        .zip(actual)
        .map(|(a, b)| {
            if a == b {
                return Some(a.clone());
            }
            match (a, b) {
                (CoreType::Named(anchor), record @ CoreType::Struct { name, .. })
                | (record @ CoreType::Struct { name, .. }, CoreType::Named(anchor))
                    if names_record(anchor, name) =>
                {
                    Some(record.clone())
                }
                _ => merge_application(a, b),
            }
        })
        .collect::<Option<Vec<_>>>()?;
    Some(CoreType::Apply {
        constructor: constructor.clone(),
        args,
    })
}

fn names_record(anchor: &str, name: &str) -> bool {
    // Only a qualified name identifies the owner. A primary type can also
    // be written with the module name alone (e.g. model.State.State).
    let Some((_, leaf)) = anchor.rsplit_once('.') else {
        return false;
    };
    name == anchor || name.rsplit_once('.') == Some((anchor, leaf))
}

#[cfg(test)]
mod tests {
    use super::super::merge_control_types;
    use super::*;
    use crate::terlan_typeck::CoreStructTypeField;

    fn study(population: CoreType, state: CoreType) -> CoreType {
        CoreType::Apply {
            constructor: "sample.Study.Study".into(),
            args: vec![population, state],
        }
    }

    fn state() -> CoreType {
        CoreType::Struct {
            name: "model.State.State".into(),
            fields: std::sync::Arc::from([CoreStructTypeField {
                name: "step".into(),
                ty: CoreType::Int,
                is_private: false,
            }]),
        }
    }

    #[test]
    fn applied_elements_preserve_the_concrete_state_in_either_order() {
        let record = study(CoreType::Int, state());
        for anchor in ["model.State", "model.State.State"] {
            let reference = study(CoreType::Int, CoreType::Named(anchor.into()));
            for (first, second) in [(&record, &reference), (&reference, &record)] {
                assert_eq!(
                    merge_control_types(first.clone(), second.clone()),
                    Some(record.clone())
                );
            }
        }
    }

    #[test]
    fn applied_elements_do_not_erase_distinct_states_or_owners() {
        let record = study(CoreType::Int, state());
        for other in [
            study(CoreType::Int, CoreType::Named("foreign.State".into())),
            study(CoreType::Int, CoreType::Named("State".into())),
            study(CoreType::Bool, CoreType::Named("model.State".into())),
            CoreType::Apply {
                constructor: "foreign.Study.Study".into(),
                args: vec![CoreType::Int, CoreType::Named("model.State".into())],
            },
        ] {
            assert_eq!(merge_application(&record, &other), None);
            assert_eq!(merge_application(&other, &record), None);
        }
    }
}
