//! Structural compatibility scoring for static overload selection.

use super::{core_type_contract_text, AliasBodies, CoreTupleTypeElem, CoreType};
use crate::compiler::native_ir::collection_intrinsic_specialization::named_field_type;
use crate::compiler::native_ir::generic_specialization::unify;

/// Dispatch can identify a receiver before its declaration parameters have
/// been solved. Keep a more precise result from this expression only when
/// it refines the same nominal receiver and agrees with its known arguments.
pub(super) fn refine_receiver(
    type_args: &mut Vec<CoreType>,
    arguments: &mut [Option<CoreType>],
    aliases: &AliasBodies,
) {
    let Some(witness) = super::take_receiver_type_evidence(type_args) else {
        return;
    };
    let Some(first) = arguments.first_mut() else {
        return;
    };
    if let Some(actual @ CoreType::Apply { constructor, args }) = first.as_ref() {
        if let Some(decl) = aliases.get(constructor) {
            if args.len() == decl.params.len() {
                match &witness {
                    CoreType::Named(name) if name == constructor => return,
                    CoreType::Apply {
                        constructor: name, ..
                    } if name == constructor => {
                        let mut bindings = std::collections::HashMap::new();
                        if unify(&witness, actual, &decl.params, &mut bindings).is_ok()
                            && !bindings.is_empty()
                        {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    *first = Some(witness);
}

/// Infer a nominal application in declaration order from named fields.
/// Missing or conflicting evidence cannot select a concrete overload.
pub(super) fn record_application(
    name: &str,
    declaration: &super::AliasBody,
    actuals: &[(&str, Option<CoreType>)],
) -> Option<CoreType> {
    let CoreType::Struct { fields, .. } = &declaration.body else {
        return None;
    };
    let mut bindings = std::collections::HashMap::new();
    for (key, actual) in actuals {
        let field = fields.iter().find(|field| field.name == *key)?;
        if let Some(ty) = actual {
            unify(&field.ty, ty, &declaration.params, &mut bindings).ok()?;
        }
    }
    Some(CoreType::Apply {
        constructor: name.to_owned(),
        args: declaration
            .params
            .iter()
            .map(|param| bindings.remove(param))
            .collect::<Option<_>>()?,
    })
}

/// Scores structural compatibility, preferring exact nested type matches.
pub(super) fn type_match_score(
    expected: &CoreType,
    actual: &CoreType,
    aliases: &AliasBodies,
) -> Option<usize> {
    if expected.contains_deferred() || actual.contains_deferred() {
        return None;
    }
    type_match_score_at(expected, actual, aliases, 0)
}

/// Scores structural compatibility while resolving bounded transparent aliases.
fn type_match_score_at(
    expected: &CoreType,
    actual: &CoreType,
    aliases: &AliasBodies,
    depth: usize,
) -> Option<usize> {
    if expected == actual {
        return Some(8);
    }
    if depth < 16 {
        if let Some(body) = expand_alias(expected, aliases) {
            return type_match_score_at(&body, actual, aliases, depth + 1)
                .map(|score| score.saturating_sub(1));
        }
        if let Some(body) = expand_alias(actual, aliases) {
            return type_match_score_at(expected, &body, aliases, depth + 1)
                .map(|score| score.saturating_sub(1));
        }
    }
    match (expected, actual) {
        // An empty literal contributes no element preference to a list overload.
        (CoreType::List(_), CoreType::List(element)) if **element == CoreType::Never => Some(4),
        (CoreType::Dynamic | CoreType::Term, _) | (_, CoreType::Dynamic) => Some(1),
        (CoreType::Number, CoreType::Int | CoreType::Float | CoreType::Number) => Some(2),
        (CoreType::Atom, CoreType::AtomLiteral(_)) => Some(4),
        (CoreType::Union(expected), CoreType::Union(actual)) if expected.len() == actual.len() => {
            let mut score = 4;
            for actual_variant in actual {
                score += expected
                    .iter()
                    .filter_map(|expected_variant| {
                        type_match_score_at(expected_variant, actual_variant, aliases, depth + 1)
                    })
                    .max()?;
            }
            Some(score)
        }
        (CoreType::Union(variants), actual) => variants
            .iter()
            .filter_map(|variant| type_match_score_at(variant, actual, aliases, depth + 1))
            .max()
            .map(|score| score + 2),
        (CoreType::List(expected), CoreType::List(actual)) => {
            type_match_score_at(expected, actual, aliases, depth).map(|score| score + 4)
        }
        (CoreType::Map(expected), CoreType::Map(actual)) if expected.len() == actual.len() => {
            // A matching permutation scores like an exact record. A weak
            // field match must not outrank a concrete record of the same shape.
            let mut score = 8;
            for field in expected {
                let found = actual.iter().find(|other| other.key == field.key)?;
                if field.operator != found.operator || field.readonly != found.readonly {
                    return None;
                }
                score = score.min(type_match_score_at(
                    &field.value,
                    &found.value,
                    aliases,
                    depth + 1,
                )?);
            }
            Some(score)
        }
        (CoreType::Tuple(expected), CoreType::Tuple(actual)) if expected.len() == actual.len() => {
            let mut score = 4;
            for (expected, actual) in expected.iter().zip(actual) {
                let expected = match expected {
                    crate::terlan_typeck::CoreTupleTypeElem::Type(ty)
                    | crate::terlan_typeck::CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                let actual = match actual {
                    crate::terlan_typeck::CoreTupleTypeElem::Type(ty)
                    | crate::terlan_typeck::CoreTupleTypeElem::Field { ty, .. } => ty,
                };
                score += type_match_score_at(expected, actual, aliases, depth + 1)?;
            }
            Some(score)
        }
        (
            CoreType::Apply {
                constructor: expected_constructor,
                args: expected_args,
            },
            CoreType::Apply {
                constructor: actual_constructor,
                args: actual_args,
            },
        ) if expected_constructor == actual_constructor
            && expected_args.len() == actual_args.len() =>
        {
            let mut score = 4;
            for (expected, actual) in expected_args.iter().zip(actual_args) {
                score += type_match_score_at(expected, actual, aliases, depth)?;
            }
            Some(score)
        }
        _ => None,
    }
}

/// Recovers one checked field type from a nominal or structural receiver.
pub(super) fn nominal_field_type(
    base: &CoreType,
    field: &str,
    aliases: &AliasBodies,
    depth: usize,
) -> Option<CoreType> {
    match base {
        CoreType::Named(_) | CoreType::Apply { .. } if depth < 16 => {
            let expanded = expand_alias(base, aliases)?;
            nominal_field_type(&expanded, field, aliases, depth + 1)
        }
        _ => named_field_type(base, field).cloned(),
    }
}

/// A tagged constructor carries the payload types of its declaration. Retain
/// that application so union scoring can compare each arm with the payload.
pub(super) fn tagged_constructor(
    identity: &str,
    explicit: &[CoreType],
    arguments: &[Option<CoreType>],
    aliases: &AliasBodies,
) -> Option<CoreType> {
    let declaration = aliases.get(identity)?;
    let CoreType::Tuple(fields) = &declaration.body else {
        return None;
    };
    let (CoreTupleTypeElem::Type(CoreType::AtomLiteral(_)), payload) = fields.split_first()? else {
        return None;
    };
    let params = &declaration.params;
    if params.is_empty() || payload.len() != arguments.len() || explicit.len() > params.len() {
        return None;
    }
    let mut values = params
        .iter()
        .cloned()
        .zip(explicit.iter().cloned())
        .collect();
    for (field, argument) in payload.iter().zip(arguments) {
        if let Some(actual) = argument {
            let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = field;
            unify(ty, actual, params, &mut values).ok()?;
        }
    }
    Some(CoreType::Apply {
        constructor: identity.to_owned(),
        args: params
            .iter()
            .map(|param| values.remove(param))
            .collect::<Option<_>>()?,
    })
}

/// Expands one transparent alias application with its concrete arguments.
pub(super) fn expand_alias(ty: &CoreType, aliases: &AliasBodies) -> Option<CoreType> {
    let (name, args) = match ty {
        CoreType::Named(name) => (name, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    let alias = aliases
        .get(name)
        .or_else(|| aliases.get(name.rsplit('.').next().unwrap_or(name)))?;
    (alias.params.len() == args.len()).then(|| {
        let values = alias
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        crate::compiler::native_ir::generic_specialization::substitute(
            &alias.body,
            &alias.params,
            &values,
        )
    })
}

/// Renders inferred call arguments while preserving unknown positions.
pub(super) fn argument_contract(arguments: &[Option<CoreType>]) -> String {
    arguments
        .iter()
        .map(|argument| core_type_contract_text(argument.as_ref()))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::native_ir::source_constructor_test::check_sources;

    #[test]
    fn deferred_payload_is_not_dispatch_or_storage_evidence() {
        let open = CoreType::List(Box::new(CoreType::Deferred));
        let aliases = AliasBodies::new();
        for other in [&open, &CoreType::Dynamic, &CoreType::Term] {
            assert_eq!(type_match_score(other, &open, &aliases), None);
            assert_eq!(type_match_score(&open, other, &aliases), None);
        }
        let mut bindings = std::collections::HashMap::new();
        assert!(unify(
            &CoreType::Named("T".into()),
            &open,
            &["T".into()],
            &mut bindings
        )
        .is_err());
        assert!(bindings.is_empty());
        assert!(crate::compiler::native_ir::expression::native_type(Some(&open), "Int").is_none());
    }

    #[test]
    fn overloaded_receivers_keep_generic_variant_payloads() {
        check_sources(&[r#"
module sample.Updates.
pub type Cleared.
pub type Assigned[T] = {Atom["assigned"], value: T}.
pub type Setting[T] = Cleared | Assigned[T].
pub struct Draft { name: Setting[String] }.
pub struct Patch { name: Setting[String] }.
pub (draft: Draft) rename(value: Setting[String]): Draft -> Draft { name: value }.
pub (patch: Patch) rename(value: Setting[String]): Patch -> Patch { name: value }.
pub check(): Bool ->
    let draft = Draft { name: Cleared };
    let patch = Patch { name: Cleared };
    let a = draft.rename(Assigned("first"));
    let b = patch.rename(Assigned("second"));
    a.name == Assigned("first") and b.name == Assigned("second")
        and a.rename(Cleared).name == Cleared and b.rename(Cleared).name == Cleared.
"#]);
    }

    #[test]
    fn generic_tagged_payloads_respect_identity_and_argument_types() {
        let alias = super::super::AliasBody {
            params: vec!["T".into()],
            body: CoreType::Tuple(vec![
                CoreTupleTypeElem::Type(CoreType::AtomLiteral("pair".into())),
                CoreTupleTypeElem::Type(CoreType::Named("T".into())),
                CoreTupleTypeElem::Type(CoreType::Named("T".into())),
            ]),
        };
        let aliases = AliasBodies::from([("app.Pair".into(), alias)]);
        let args = [Some(CoreType::String), Some(CoreType::String)];
        let actual = tagged_constructor("app.Pair", &[], &args, &aliases).unwrap();
        let expected = CoreType::Apply {
            constructor: "app.Pair".into(),
            args: vec![CoreType::Int],
        };
        assert_eq!(type_match_score(&expected, &actual, &aliases), None);
        assert_eq!(tagged_constructor("other.Pair", &[], &args, &aliases), None);
        assert_eq!(
            tagged_constructor(
                "app.Pair",
                &[],
                &[Some(CoreType::String), Some(CoreType::Int)],
                &aliases
            ),
            None
        );
        assert_eq!(
            tagged_constructor("app.Pair", &[], &[None, None], &aliases),
            None
        );
    }

    #[test]
    fn overloaded_receivers_retain_record_keys_in_lists() {
        check_sources(&[r#"
module sample.Keys.
import std.collections.List.
pub type Key = {tenant: String, depot: String}.
pub struct Store { offset: Int }.
pub struct Query { offset: Int }.
pub (store: Store) fetch(keys: List[Key], matching: List[Int] = []): Int ->
    store.offset + keys.length() + matching.length().
pub (query: Query) fetch(keys: List[Key]): Int ->
    query.offset + keys.length().
pub check(): Bool ->
    let store = Store {offset: 10};
    let query = Query {offset: 20};
    let first = {tenant: "alpha", depot: "main"};
    let second = {depot: "west", tenant: "beta"};
    let keys = [first, second];
    store.fetch([]) == 10 and query.fetch([]) == 20
        and store.fetch(keys) == 12 and query.fetch(keys) == 22
        and store.fetch([first], [1]) == 12 and query.fetch([second]) == 21
        and query.fetch([{depot: "west", tenant: "alpha"}]) == 21.
"#]);
    }

    #[test]
    fn record_scoring_checks_names_types_and_presence() {
        let field = |name: &str, value| crate::terlan_typeck::CoreMapTypeField {
            key: name.into(),
            operator: ":".into(),
            readonly: false,
            value,
        };
        let id = field("id", CoreType::Int);
        let label = field("label", CoreType::String);
        let expected = CoreType::Map(vec![id.clone(), label.clone()]);
        let score =
            |fields| type_match_score(&expected, &CoreType::Map(fields), &AliasBodies::new());
        assert_eq!(score(vec![label.clone(), id.clone()]), Some(8));
        assert_eq!(
            score(vec![id.clone(), field("other", CoreType::String)]),
            None
        );
        assert_eq!(score(vec![id.clone(), field("label", CoreType::Int)]), None);
        assert_eq!(score(vec![id.clone()]), None);
        assert_eq!(
            score(vec![id.clone(), field("label", CoreType::Dynamic)]),
            Some(1)
        );
        let mut optional = label;
        optional.operator = "?:".into();
        assert_eq!(score(vec![id, optional]), None);
    }
}
