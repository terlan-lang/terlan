//! Structural compatibility scoring for static overload selection.

use super::{core_type_contract_text, AliasBodies, CoreTupleTypeElem, CoreType};
use crate::compiler::native_ir::collection_intrinsic_specialization::named_field_type;
use crate::compiler::native_ir::generic_specialization::{accepts_literal, unify};

const MAX_ALIAS_DEPTH: usize = 16;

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

/// Compare contextual inputs using only transparent alias expansions.
/// Never expose an opaque representation or unfold a recursive alias
/// without a bound. Walk only the side carrying the declared spelling.
pub(super) fn same_checked_input(
    checked: &CoreType,
    declared: &CoreType,
    aliases: &AliasBodies,
) -> bool {
    use super::callback_inputs::checked_shape;
    fn expand(ty: &CoreType, aliases: &AliasBodies, budget: &mut usize) -> CoreType {
        if *budget > 0 {
            if let Some(body) = expand_alias(ty, aliases) {
                *budget -= 1;
                return expand(&body, aliases, budget);
            }
        }
        ty.map_children(|child| expand(child, aliases, budget))
    }
    let expected = checked_shape(checked);
    if expected == checked_shape(declared) {
        return true;
    }
    let mut budget = MAX_ALIAS_DEPTH;
    let expanded = expand(declared, aliases, &mut budget);
    budget < MAX_ALIAS_DEPTH && expected == checked_shape(&expanded)
}

/// Match the checker's sequence inference. Only direct integer elements
/// widen. Tuple fields and conditional alternatives retain their refinements.
fn sequence_element(ty: CoreType) -> CoreType {
    match ty {
        CoreType::IntLiteral(_) => CoreType::Int,
        other => other,
    }
}

pub(super) fn list_type(items: impl IntoIterator<Item = Option<CoreType>>) -> Option<CoreType> {
    let elements = items.into_iter().map(|ty| ty.map(sequence_element));
    alternatives(elements).map(|element| CoreType::List(Box::new(element)))
}

/// Arrays widen literal atoms as well. Lists keep nullary variants distinct.
pub(super) fn array_element_type(items: Vec<Option<CoreType>>) -> Option<CoreType> {
    alternatives(items.into_iter().map(|ty| {
        ty.map(|value| match value {
            CoreType::AtomLiteral(name) if name != "unit" => CoreType::Atom,
            other => sequence_element(other),
        })
    }))
}

/// Join alternatives before choosing a storage layout. A missing type is
/// unknown evidence, while Never contributes no values to the union.
pub(super) fn alternatives(
    branches: impl IntoIterator<Item = Option<CoreType>>,
) -> Option<CoreType> {
    let mut members = Vec::new();
    for branch in branches {
        match branch? {
            CoreType::Never => {}
            CoreType::Union(variants) => members.extend(variants),
            CoreType::Named(name) if CoreType::is_unit_name(&name) => {
                members.push(CoreType::unit())
            }
            CoreType::AtomLiteral(atom) if atom == "unit" => members.push(CoreType::unit()),
            ty => members.push(ty),
        }
    }
    if members.len() > 1 {
        let mut seen = std::collections::HashSet::new();
        members.retain(|member| seen.insert(member.clone()));
        // An empty list can enter any list branch. Its element type has no
        // values and cannot compete with a sibling's concrete witness.
        if members
            .iter()
            .any(|ty| matches!(ty, CoreType::List(element) if **element != CoreType::Never))
        {
            members.retain(|ty| !crate::compiler::native_ir::empty_list_values::is_bottom_list(ty));
        }
    }
    match members.len() {
        0 => Some(CoreType::Never),
        1 => members.pop(),
        _ => Some(CoreType::Union(members)),
    }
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
    if depth < MAX_ALIAS_DEPTH {
        if let Some(body) = expand_alias(expected, aliases) {
            if body.contains_deferred() {
                return None;
            }
            return type_match_score_at(&body, actual, aliases, depth + 1)
                .map(|score| score.saturating_sub(1));
        }
        if let Some(body) = expand_alias(actual, aliases) {
            if body.contains_deferred() {
                return None;
            }
            return type_match_score_at(expected, &body, aliases, depth + 1)
                .map(|score| score.saturating_sub(1));
        }
    }
    // A checked callback may use the qualified standard List while its
    // consumer uses the intrinsic spelling, including under another type.
    use crate::compiler::native_ir::standard_abi::list_element;
    if let (Some(left), Some(right)) = (list_element(expected), list_element(actual)) {
        if left == right {
            return Some(8);
        }
        // An empty literal contributes no element preference to a list overload.
        if right == &CoreType::Never {
            return Some(4);
        }
        return type_match_score_at(left, right, aliases, depth).map(|score| score + 4);
    }
    match (expected, actual) {
        // A declared Unit may already have expanded to its singleton in a
        // nested parameter while its checked producer retains the owner.
        (CoreType::Named(owner), CoreType::AtomLiteral(atom))
        | (CoreType::AtomLiteral(atom), CoreType::Named(owner))
            if CoreType::is_unit_name(owner) && atom == "unit" =>
        {
            Some(8)
        }
        (CoreType::Named(a), CoreType::Named(b))
            if CoreType::is_unit_name(a) && CoreType::is_unit_name(b) =>
        {
            Some(8)
        }
        // Only the parameter can admit arbitrary values. Letting a Dynamic
        // argument satisfy a concrete parameter would allow unrelated exact
        // arguments to overturn the only overload accepted by type checking.
        (CoreType::Dynamic | CoreType::Term, _) => Some(1),
        _ if accepts_literal(expected, actual) => Some(4),
        (
            CoreType::Number,
            CoreType::Int | CoreType::IntLiteral(_) | CoreType::Float | CoreType::Number,
        ) => Some(2),
        // A single candidate must accept every possible argument. Neither
        // union length nor branch count is a measure of specificity.
        (_, CoreType::Union(variants)) if !variants.is_empty() => {
            variants.iter().try_fold(8, |score, variant| {
                type_match_score_at(expected, variant, aliases, depth + 1)
                    .map(|found| score.min(found))
            })
        }
        (CoreType::Union(variants), actual) => variants
            .iter()
            .filter_map(|variant| type_match_score_at(variant, actual, aliases, depth + 1))
            .max()
            .map(|score| score + 2),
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
            // Field access has already been checked in its declaring scope.
            let expanded = instantiate_body(base, aliases, true)?;
            nominal_field_type(&expanded, field, aliases, depth + 1)
        }
        _ => named_field_type(base, field).cloned(),
    }
}

/// A short name in another module must never disclose a private layout.
fn owner_representation<'a>(
    name: &str,
    module: &str,
    aliases: &'a AliasBodies,
) -> Option<&'a super::AliasBody> {
    let decl = match name.rsplit_once('.') {
        Some((owner, _)) if owner == module => aliases.get(name),
        Some(_) => None,
        None => aliases.get(&format!("{module}.{name}")),
    }?;
    decl.opaque.then_some(decl)
}

pub(super) fn pattern_representation(
    ty: &CoreType,
    module: &str,
    aliases: &AliasBodies,
) -> Option<CoreType> {
    let (name, args) = match ty {
        CoreType::Named(name) => (name, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    // A provider can return an unqualified transparent union. Local names
    // take precedence and foreign opaque representations remain private.
    let decl = match name.rsplit_once('.') {
        Some((owner, _)) => aliases.get(name).filter(|d| !d.opaque || owner == module),
        None => aliases.get(&format!("{module}.{name}")).or_else(|| {
            aliases
                .get(name)
                .filter(|d| !d.opaque && !matches!(d.body, CoreType::Struct { .. }))
        }),
    }?;
    instantiate(decl, args)
}

/// The checker normalizes text in inferred opaque constructor arguments.
/// Recover the declared domain from the owner's actual representation only
/// if all parameters unify and the checked application has the same shape.
pub(super) fn refine_representation(
    target: &mut CoreType,
    actual: Option<CoreType>,
    module: &str,
    aliases: &AliasBodies,
) {
    let (CoreType::Apply { constructor, args }, Some(actual)) = (&*target, actual) else {
        return;
    };
    let Some(decl) =
        owner_representation(constructor, module, aliases).filter(|d| d.params.len() == args.len())
    else {
        return;
    };
    let mut bindings = std::collections::HashMap::new();
    if unify(&decl.body, &actual, &decl.params, &mut bindings).is_err() {
        return;
    }
    let Some(inferred) = decl
        .params
        .iter()
        .map(|p| bindings.remove(p))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let refined = CoreType::Apply {
        constructor: constructor.clone(),
        args: inferred,
    };
    if *target != refined
        && super::callback_inputs::checked_shape(target)
            == super::callback_inputs::checked_shape(&refined)
    {
        *target = refined;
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
    let (CoreTupleTypeElem::Type(tag), payload) = fields.split_first()? else {
        return None;
    };
    let params = &declaration.params;
    if params.is_empty() || payload.len() != arguments.len() || explicit.len() > params.len() {
        return None;
    }
    if matches!(tag, CoreType::Named(name) if params.contains(name))
        || !crate::compiler::native_ir::generic_specialization::literal_tag(tag, &|ty| {
            expand_alias(ty, aliases)
        })
    {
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
            infer_argument(ty, actual, params, &mut values, aliases).ok()?;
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

/// Use the same transparent declarations and expansion bound as scoring.
pub(super) fn infer_argument(
    parameter: &CoreType,
    actual: &CoreType,
    params: &[String],
    bindings: &mut std::collections::HashMap<String, CoreType>,
    aliases: &AliasBodies,
) -> Result<(), String> {
    crate::compiler::native_ir::generic_specialization::unify_with_aliases(
        parameter,
        actual,
        params,
        bindings,
        &|ty| expand_alias(ty, aliases),
        MAX_ALIAS_DEPTH,
    )
}

/// Expands one transparent alias application with its concrete arguments.
pub(super) fn expand_alias(ty: &CoreType, aliases: &AliasBodies) -> Option<CoreType> {
    instantiate_body(ty, aliases, false)
}

fn instantiate_body(ty: &CoreType, aliases: &AliasBodies, field_access: bool) -> Option<CoreType> {
    let (name, args) = match ty {
        CoreType::Named(name) => (name, &[][..]),
        CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
        _ => return None,
    };
    // A qualified owner never falls back to another module's short name.
    // Records and opaque types are nominal. Their fields and underlying
    // storage are only relevant to projection, never overload identity.
    let alias = aliases.get(name)?;
    if !field_access && (alias.opaque || matches!(alias.body, CoreType::Struct { .. })) {
        return None;
    }
    instantiate(alias, args)
}

fn instantiate(alias: &super::AliasBody, args: &[CoreType]) -> Option<CoreType> {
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
            opaque: false,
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
            None
        );
        let mut optional = label;
        optional.operator = "?:".into();
        assert_eq!(score(vec![id, optional]), None);
    }
}
