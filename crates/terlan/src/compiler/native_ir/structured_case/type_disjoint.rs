//! Conservative disjointness proofs for structured pattern alternatives.

use crate::terlan_typeck::{CorePattern, CoreType};

use super::type_support::tuple_element_type;

/// Shared fallbacks and specialized open inputs can have distinct shapes.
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
        // A record at a union boundary selects a declared variant. Keep
        // the selection for record_variant to validate its qualified name
        // and reject missing or ambiguous identities before projection.
        (CorePattern::Record { .. }, Some(CoreType::Union(variants)))
            if variants
                .iter()
                .any(|ty| matches!(ty, CoreType::Struct { .. } | CoreType::Apply { .. })) =>
        {
            false
        }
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
        // A structural record has a fixed set of fields. Collection
        // maps check their keys at runtime.
        (CorePattern::Map(patterns), Some(CoreType::Map(fields))) => {
            patterns.iter().any(|pattern| {
                fields
                    .iter()
                    .find(|field| field.key == pattern.key)
                    .map_or(pattern.required, |field| {
                        type_excludes_pattern(&pattern.value, Some(&field.value))
                    })
            })
        }
        // Specializing an open input can expose a scalar or a different
        // aggregate. Only discard projections disproved by a known layout.
        (
            CorePattern::Tuple(_)
            | CorePattern::List(_)
            | CorePattern::ListCons { .. }
            | CorePattern::Map(_)
            | CorePattern::Record { .. },
            Some(ty),
        ) => match ty {
            CoreType::Tuple(_) => !matches!(pattern, CorePattern::Tuple(_)),
            CoreType::List(_) => {
                !matches!(pattern, CorePattern::List(_) | CorePattern::ListCons { .. })
            }
            CoreType::Map(_) => !matches!(pattern, CorePattern::Map(_)),
            CoreType::Struct { .. } => !matches!(pattern, CorePattern::Record { .. }),
            CoreType::Bool
            | CoreType::Int
            | CoreType::IntLiteral(_)
            | CoreType::Float
            | CoreType::Number
            | CoreType::String
            | CoreType::Binary
            | CoreType::Atom
            | CoreType::AtomLiteral(_)
            | CoreType::Arrow { .. }
            | CoreType::Never => true,
            _ => false,
        },
        _ => false,
    }
}
