//! Pattern bindings used to select overloads inside a branch.

use super::{CorePattern, CoreTupleTypeElem, CoreType, HashMap};

/// Binds variables introduced by a pattern to the retained structural type.
pub(super) fn bind_pattern_type(
    pattern: &CorePattern,
    ty: &CoreType,
    environment: &mut HashMap<String, CoreType>,
) {
    match pattern {
        CorePattern::Var(name) => {
            environment.insert(name.clone(), ty.clone());
        }
        CorePattern::Alias { alias, pattern } => {
            environment.insert(alias.clone(), ty.clone());
            bind_pattern_type(pattern, ty, environment);
        }
        CorePattern::Tuple(patterns) => {
            if let Some((payload_pattern, payload_type)) = tagged_pattern_payload(patterns, ty) {
                bind_pattern_type(payload_pattern, payload_type, environment);
                return;
            }
            if let CoreType::Tuple(elements) = ty {
                for (pattern, element) in patterns.iter().zip(elements) {
                    let element = match element {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => ty,
                    };
                    bind_pattern_type(pattern, element, environment);
                }
            }
        }
        CorePattern::List(patterns) => {
            if let CoreType::List(item) = ty {
                for pattern in patterns {
                    bind_pattern_type(pattern, item, environment);
                }
            }
        }
        CorePattern::ListCons { head, tail } => {
            if let CoreType::List(item) = ty {
                bind_pattern_type(head, item, environment);
                bind_pattern_type(tail, ty, environment);
            }
        }
        CorePattern::Constructor { name, args, .. } => {
            if let Some(payload_type) = constructor_pattern_payload(ty, name) {
                if let Some(payload_pattern) = args.first() {
                    bind_pattern_type(payload_pattern, payload_type, environment);
                }
            }
        }
        _ => {}
    }
}

/// Returns the payload carried by a standard unary constructor pattern.
fn constructor_pattern_payload<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    let constructor = name.rsplit('.').next()?;
    match ty {
        CoreType::Apply {
            constructor: applied,
            args,
        } if applied.rsplit('.').next() == Some("Result") && args.len() == 2 => match constructor {
            "Ok" => args.first(),
            "Err" => args.get(1),
            _ => None,
        },
        CoreType::Apply {
            constructor: applied,
            args,
        } if applied.rsplit('.').next() == Some("Option") && args.len() == 1 => {
            (constructor == "Some").then(|| &args[0])
        }
        _ => None,
    }
}

/// Recognizes the lowered tagged-tuple form of Result and Option patterns.
fn tagged_pattern_payload<'a>(
    patterns: &'a [CorePattern],
    ty: &'a CoreType,
) -> Option<(&'a CorePattern, &'a CoreType)> {
    let [CorePattern::Atom(tag), payload] = patterns else {
        return None;
    };
    let payload_type = match tag.as_str() {
        "ok" => constructor_pattern_payload(ty, "Ok"),
        "error" => constructor_pattern_payload(ty, "Err"),
        "some" => constructor_pattern_payload(ty, "Some"),
        _ => None,
    }?;
    Some((payload, payload_type))
}
