//! Evaluates TypeScript indexes and dependent projections on records.

use super::js_binding_registry::RecordKeys;

pub(crate) enum ProjectionType<'a, T> {
    LiteralKey(&'a str),
    String,
    Union(&'a [T]),
    Never,
    Undefined,
    Null,
    Unknown,
    NonNullish,
    Other,
}

pub(crate) enum ProjectionField<T> {
    Named { value: T, required: bool },
    Index(T),
    EmptyRecord,
    Missing,
}

impl<T> ProjectionField<T> {
    pub(crate) fn for_read(self) -> Self {
        match self {
            Self::Index(value) => Self::Named {
                value,
                required: false,
            },
            field => field,
        }
    }
}

pub(crate) fn indexed_types<T>(
    shape: &T,
    key: &T,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, Option<&str>) -> Option<ProjectionField<T>>,
) -> Option<Vec<(T, bool)>> {
    let keys = union_members(key, &kind);
    let mut entries = Vec::new();
    for shape in union_members(shape, &kind) {
        for key in &keys {
            let key = match kind(key) {
                ProjectionType::LiteralKey(key) => Some(key),
                ProjectionType::String => None,
                _ => return None,
            };
            entries.push(match lookup(shape, key)? {
                ProjectionField::Named { value, required } => (value, required),
                ProjectionField::Index(value) => (value, true),
                ProjectionField::EmptyRecord | ProjectionField::Missing => return None,
            });
        }
    }

    Some(entries)
}

pub(crate) fn indexed_write_type<T: PartialEq>(
    shape: &T,
    key: &T,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, Option<&str>) -> Option<ProjectionField<T>>,
    intersect: impl Fn(T, T) -> T,
) -> Option<T> {
    let mut distinct = Vec::new();
    for (value, _) in indexed_types(shape, key, kind, lookup)? {
        if !distinct.contains(&value) {
            distinct.push(value);
        }
    }
    distinct.into_iter().reduce(intersect)
}

/// Projects a known key of an intersection between a fixed record and a
/// generic record. A string index does not override a declared property.
pub(crate) fn overlapping_property_types<T: Clone + PartialEq>(
    shape: &T,
    property: &str,
    fixed: &T,
    undefined: &T,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, &str) -> Option<ProjectionField<T>>,
    intersect: impl Fn(&T, &T) -> T,
) -> Option<Vec<T>> {
    let fixed = union_members(fixed, &kind);
    let mut values = Vec::new();
    let mut has_overlap = false;
    for arm in union_members(shape, &kind) {
        let Some(ProjectionField::Named { value, required }) = lookup(arm, property) else {
            values.extend(fixed.iter().map(|value| (*value).clone()));
            continue;
        };
        has_overlap = true;
        let mut overrides = union_members(&value, &kind);
        if !required {
            overrides.push(undefined);
        }
        for left in &fixed {
            for right in &overrides {
                let value = match (kind(left), kind(right)) {
                    (ProjectionType::Unknown, _) => (*right).clone(),
                    (_, ProjectionType::Unknown) => (*left).clone(),
                    (ProjectionType::Null, ProjectionType::Null)
                    | (ProjectionType::Undefined, ProjectionType::Undefined) => (*left).clone(),
                    (left, right) if disjoint_nullish(&left, &right) => continue,
                    _ if *left == *right => (*left).clone(),
                    _ => intersect(left, right),
                };
                values.push(value);
            }
        }
    }
    has_overlap.then_some(values)
}

fn disjoint_nullish<T>(left: &ProjectionType<'_, T>, right: &ProjectionType<'_, T>) -> bool {
    use ProjectionType::{LiteralKey, NonNullish, Null, String, Undefined};
    matches!(
        (left, right),
        (Null, Undefined | NonNullish | LiteralKey(_) | String)
            | (Undefined, Null | NonNullish | LiteralKey(_) | String)
            | (NonNullish | LiteralKey(_) | String, Null | Undefined)
    )
}

pub(crate) fn has_named_property<T>(
    shape: &T,
    property: &str,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, &str) -> Option<ProjectionField<T>>,
) -> bool {
    union_members(shape, &kind)
        .into_iter()
        .any(|arm| matches!(lookup(arm, property), Some(ProjectionField::Named { .. })))
}

pub(crate) fn common_keys<T>(
    shape: &T,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    keys: impl Fn(&T) -> Option<RecordKeys>,
) -> Option<RecordKeys> {
    let alternatives = union_members(shape, &kind);
    let (first, rest) = alternatives.split_first()?;
    let mut shared = keys(first)?;
    for arm in rest {
        shared.intersect(keys(arm)?);
    }
    Some(shared)
}

pub(crate) fn required_property_types<T>(
    shape: &T,
    property: &str,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, Option<&str>) -> Option<ProjectionField<T>>,
) -> Option<Vec<T>> {
    let mut values = Vec::new();
    for arm in union_members(shape, &kind) {
        if matches!(kind(arm), ProjectionType::Undefined) {
            return Some(Vec::new());
        }
        match lookup(arm, Some(property))? {
            ProjectionField::Named {
                value,
                required: true,
            } => values.push(value),
            _ => return Some(Vec::new()),
        }
    }
    Some(values)
}

/// Applies a non-distributive required-property guard to the whole shape.
/// An empty result selects the fallback. None means a field is unresolved.
pub(crate) fn conditional_property_types<T: Clone>(
    shape: &T,
    property: &str,
    required: &[&str],
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, &str) -> Option<ProjectionField<T>>,
) -> Option<Vec<T>> {
    let mut values = Vec::new();
    let mut resolved = true;
    for arm in union_members_including_never(shape, &kind) {
        if matches!(kind(arm), ProjectionType::Never) {
            values.push(arm.clone());
            continue;
        }
        for key in std::iter::once(property).chain(required.iter().copied()) {
            match lookup(arm, key) {
                Some(ProjectionField::Named {
                    value,
                    required: true,
                }) => {
                    if key == property {
                        values.push(value);
                    }
                }
                Some(_) => return Some(Vec::new()),
                None => resolved = false,
            }
        }
    }
    resolved.then_some(values)
}

/// Returns inferred property types, or an empty vector for the conditional's fallback.
/// An unresolved type returns None so specialization can retry after substitution.
pub(crate) fn infer_property<T: Clone + PartialEq>(
    shape: &T,
    key: &T,
    property: &str,
    kind: impl Fn(&T) -> ProjectionType<'_, T>,
    lookup: impl Fn(&T, Option<&str>) -> Option<ProjectionField<T>>,
) -> Option<Vec<T>> {
    let entries = indexed_types(shape, key, &kind, &lookup)?;
    let mut inferred = Vec::new();
    for (entry, required) in &entries {
        if !required {
            return Some(Vec::new());
        }
        for entry in union_members(entry, &kind) {
            if matches!(kind(entry), ProjectionType::Undefined) {
                return Some(Vec::new());
            }
            // The indexed access conditional checks the entire union together.
            match lookup(entry, Some(property))? {
                ProjectionField::Named { value, .. } => {
                    for arm in union_members_including_never(&value, &kind) {
                        if !matches!(kind(arm), ProjectionType::Undefined)
                            && !inferred.contains(arm)
                        {
                            inferred.push(arm.clone());
                        }
                    }
                }
                ProjectionField::EmptyRecord | ProjectionField::Index(_) => {}
                ProjectionField::Missing => return Some(Vec::new()),
            }
        }
    }
    if inferred
        .iter()
        .any(|ty| !matches!(kind(ty), ProjectionType::Never))
    {
        inferred.retain(|ty| !matches!(kind(ty), ProjectionType::Never));
    }
    Some(inferred)
}

fn union_members_including_never<'a, T>(
    ty: &'a T,
    kind: &impl Fn(&T) -> ProjectionType<'_, T>,
) -> Vec<&'a T> {
    let mut pending = vec![ty];
    let mut members = Vec::new();
    while let Some(ty) = pending.pop() {
        match kind(ty) {
            ProjectionType::Union(arms) => pending.extend(arms.iter().rev()),
            _ => members.push(ty),
        }
    }
    members
}

fn union_members<'a, T>(ty: &'a T, kind: &impl Fn(&T) -> ProjectionType<'_, T>) -> Vec<&'a T> {
    let mut members = union_members_including_never(ty, kind);
    members.retain(|ty| !matches!(kind(ty), ProjectionType::Never));
    members
}
