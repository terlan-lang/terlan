//! Conservative disjointness proofs for structured pattern alternatives.

use crate::terlan_typeck::{CorePattern, CoreType};

use super::type_support::tuple_element_type;

/// Shared grouped-let fallbacks span different closed unions and scalar guards.
/// Disjoint arms must not project fields or lower unreachable bindings. Unknown
/// and nominal types stay conservative: a missing layout is not disjointness.
pub(in crate::compiler::native_ir) fn type_excludes_pattern(
    pattern: &CorePattern,
    core_type: Option<&CoreType>,
) -> bool {
    if let CorePattern::Alias { pattern, .. } = pattern {
        return type_excludes_pattern(pattern, core_type);
    }
    match (pattern, core_type) {
        (_, Some(CoreType::Union(variants))) => variants
            .iter()
            .all(|ty| type_excludes_pattern(pattern, Some(ty))),
        // Checked modules can retain standard constructors before union expansion.
        // Require the resolved pattern identity so custom constructors stay live.
        (
            CorePattern::Constructor {
                constructor_identity: Some(identity),
                ..
            },
            Some(CoreType::Apply { constructor, args }),
        ) => matches!(
            (identity.as_str(), constructor.as_str(), args.len()),
            (
                "std.core.Result.Err" | "std.core.Result.Ok",
                "Option" | "std.core.Option" | "std.core.Option.Option",
                1
            ) | (
                "std.core.Option.Some" | "std.core.Option.None",
                "Result" | "std.core.Result" | "std.core.Result.Result",
                2
            )
        ),
        (CorePattern::Atom(expected), Some(CoreType::AtomLiteral(actual))) => expected != actual,
        (CorePattern::Atom(_), Some(CoreType::Tuple(_))) => true,
        // A shared when fallback can match Error in one Result but see
        // JsonError in another. Included fields do not change record identity.
        // Keep unresolved names and retained generic layout keys conservative.
        (CorePattern::Record { name, .. }, Some(CoreType::Struct { name: actual, .. })) => {
            name.contains('.')
                && actual.contains('.')
                && !actual.starts_with("Apply(")
                && name != actual
        }
        (CorePattern::Tuple(patterns), Some(CoreType::Tuple(elements))) => {
            patterns.len() != elements.len()
                || patterns.iter().zip(elements).any(|(pattern, element)| {
                    type_excludes_pattern(pattern, Some(tuple_element_type(element)))
                })
        }
        (
            CorePattern::Tuple(_),
            Some(
                CoreType::Bool
                | CoreType::Int
                | CoreType::Float
                | CoreType::Number
                | CoreType::String
                | CoreType::Binary
                | CoreType::Atom
                | CoreType::AtomLiteral(_)
                | CoreType::List(_)
                | CoreType::Struct { .. }
                | CoreType::Map(_)
                | CoreType::Arrow { .. }
                | CoreType::Never,
            ),
        ) => true,
        _ => false,
    }
}
