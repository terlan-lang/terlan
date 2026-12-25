//! Closed tagged-union constructor selection and payload pattern planning.

use super::{
    encode_managed_variant_is_operation, managed_semantic, merge, native_core_type, pattern_plan,
    project, tuple_element_type, Arc, CorePattern, CoreTupleTypeElem, CoreType,
    NativeConstructorLayouts, NativeExpr, PatternPlan, PatternSubject,
};

/// Closed-union constructor identity and checked payload fields.
pub(super) struct TaggedUnionPattern<'a> {
    /// Source constructor name used in arity diagnostics.
    pub(super) name: &'a str,
    /// Payload patterns in declaration order.
    pub(super) fields: &'a [CorePattern],
    /// Index in the checked union before grouping by native layout.
    pub(super) discriminant: u32,
    /// Checked types corresponding to each payload pattern.
    pub(super) field_types: &'a [CoreType],
}

/// Lowers a checked tagged-union pattern into a discriminant and field plan.
pub(super) fn tagged_union_constructor_plan(
    pattern: TaggedUnionPattern<'_>,
    subject: PatternSubject<'_>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> Result<PatternPlan, String> {
    let TaggedUnionPattern {
        name,
        fields: patterns,
        discriminant,
        field_types: fields,
    } = pattern;
    if patterns.len() != fields.len() {
        return Err(format!(
            "error[native_ir.union_pattern_arity]: `{name}` expects {} fields",
            fields.len()
        ));
    }
    let PatternSubject {
        value,
        native_type,
        core_type,
    } = subject;
    let semantic = managed_semantic(native_type)?;
    // Mixed unions store a whole tuple in field zero. Its physical tag is
    // chosen by native layout, which can coalesce several source alternatives.
    if let Some(union @ CoreType::Union(variants)) = core_type {
        if let Some(boxed) = super::super::union_values::BoxedUnion::resolve(union) {
            let variant = variants.get(discriminant as usize).ok_or_else(|| {
                format!("error[native_ir.union_pattern_arity]: missing variant for `{name}`")
            })?;
            let (tag, _) = tagged_union_variant(variant).ok_or_else(|| {
                format!("error[native_ir.union_pattern_arity]: `{name}` is not a tagged tuple")
            })?;
            let native = native_core_type(variant)?;
            let physical = boxed
                .layouts()?
                .into_iter()
                .find(|(kind, _)| *kind == native)
                .and_then(|(_, layout)| layout.discriminant())
                .ok_or_else(|| {
                    format!("error[native_ir.union_member]: missing layout for `{name}`")
                })?;
            let mut tuple = vec![CorePattern::Atom(tag.to_owned())];
            tuple.extend_from_slice(patterns);
            let member = super::tuple_plan(
                &tuple,
                project(value.clone(), semantic, 0, native)?,
                native,
                Some(variant),
                constructors,
                depth,
            )?;
            return merge(vec![variant_plan(value, semantic, physical), member]);
        }
    }
    let mut plans = vec![variant_plan(value.clone(), semantic, discriminant)];
    for (index, (pattern, field)) in patterns.iter().zip(fields).enumerate() {
        let field = constructors.payload_type(field);
        let field_type = native_core_type(field)?;
        plans.push(pattern_plan(
            pattern,
            project(value.clone(), semantic, index, field_type)?,
            field_type,
            Some(field),
            constructors,
            depth + 1,
        )?);
    }
    merge(plans)
}

fn variant_plan(
    value: NativeExpr,
    semantic: crate::runtime::native_image::managed::SemanticTypeId,
    discriminant: u32,
) -> PatternPlan {
    PatternPlan {
        predicate: NativeExpr::ManagedOperation {
            encoded: Arc::from(encode_managed_variant_is_operation(semantic, discriminant)),
            args: vec![value],
        },
        bindings: Vec::new(),
    }
}

/// Resolves a constructor's discriminant and payload in a closed union.
pub(super) fn tagged_union_constructor(
    name: &str,
    core_type: Option<&CoreType>,
) -> Option<(u32, u32, Vec<CoreType>)> {
    let CoreType::Union(variants) = core_type? else {
        return None;
    };
    let expected = match name.rsplit('.').next()? {
        "Err" => "error",
        other => return tagged_union_by_constructor_name(other, variants),
    };
    tagged_union_by_atom(expected, variants)
}

fn tagged_union_by_constructor_name(
    name: &str,
    variants: &[CoreType],
) -> Option<(u32, u32, Vec<CoreType>)> {
    let expected = crate::terlan_syntax::type_name_to_atom_payload(name);
    if let Some(exact) = tagged_union_by_atom(&expected, variants) {
        return Some(exact);
    }
    let mut prefixed = variants.iter().enumerate().filter_map(|(index, variant)| {
        let (atom, fields) = tagged_union_variant(variant)?;
        atom.strip_suffix(&expected)
            .is_some_and(|prefix| prefix.ends_with('_'))
            .then(|| tagged_union_match(index, variants.len(), fields))?
    });
    let selected = prefixed.next()?;
    prefixed.next().is_none().then_some(selected)
}

/// Finds a tuple-headed union variant by its structural atom identity.
pub(super) fn tagged_union_by_atom(
    expected: &str,
    variants: &[CoreType],
) -> Option<(u32, u32, Vec<CoreType>)> {
    variants.iter().enumerate().find_map(|(index, variant)| {
        let (atom, fields) = tagged_union_variant(variant)?;
        if atom != expected {
            return None;
        }
        tagged_union_match(index, variants.len(), fields)
    })
}

pub(in crate::compiler::native_ir) fn tagged_union_variant(
    variant: &CoreType,
) -> Option<(&str, &[CoreTupleTypeElem])> {
    let CoreType::Tuple(elements) = variant else {
        return None;
    };
    let (first, fields) = elements.split_first()?;
    let atom = match first {
        CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom))
        | CoreTupleTypeElem::Field {
            ty: CoreType::AtomLiteral(atom),
            ..
        } => atom,
        _ => return None,
    };
    Some((atom, fields))
}

fn tagged_union_match(
    index: usize,
    variant_count: usize,
    fields: &[CoreTupleTypeElem],
) -> Option<(u32, u32, Vec<CoreType>)> {
    Some((
        u32::try_from(index).ok()?,
        u32::try_from(variant_count).ok()?,
        fields.iter().map(tuple_element_type).cloned().collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(tag: &str, payload: CoreType) -> CoreType {
        CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral(tag.to_string())),
            CoreTupleTypeElem::Type(payload),
        ])
    }

    #[test]
    fn boxed_tuple_pattern_reads_the_payload_inside_the_member() {
        use super::super::encode_aggregate_field_operation;
        let member = variant("failed", CoreType::String);
        let native = native_core_type(&member).unwrap();
        let union = CoreType::Union(vec![CoreType::Int, member]);
        let outer = native_core_type(&union).unwrap();
        let pattern = CorePattern::Tuple(vec![
            CorePattern::Atom("failed".into()),
            CorePattern::Var("reason".into()),
        ]);
        let plan = pattern_plan(
            &pattern,
            NativeExpr::Param(0),
            outer,
            Some(&union),
            &NativeConstructorLayouts::new(),
            0,
        )
        .unwrap();
        let [binding] = plan.bindings.as_slice() else {
            panic!("missing tuple binding")
        };
        let NativeExpr::ManagedOperation { encoded, args } = &binding.value else {
            panic!("missing tuple projection")
        };
        let inner = managed_semantic(native).unwrap();
        assert_eq!(binding.ty, native_core_type(&CoreType::String).unwrap());
        let expected = encode_aggregate_field_operation(inner, 1).unwrap();
        assert_eq!(encoded.as_ref(), expected.as_slice());
        let [NativeExpr::ManagedOperation { encoded, args }] = args.as_slice() else {
            panic!("missing union projection")
        };
        assert_eq!(
            encoded.as_ref(),
            encode_aggregate_field_operation(managed_semantic(outer).unwrap(), 0)
                .unwrap()
                .as_slice()
        );
        assert!(matches!(args.as_slice(), [NativeExpr::Param(0)]));
    }

    #[test]
    fn constructor_name_prefers_exact_tag() {
        let variants = vec![
            variant("provider_failed", CoreType::String),
            variant("failed", CoreType::Int),
        ];

        let (_, _, fields) = tagged_union_by_constructor_name("Failed", &variants).unwrap();

        assert_eq!(fields, vec![CoreType::Int]);
    }

    #[test]
    fn constructor_name_accepts_unique_provider_prefix() {
        let variants = vec![
            variant("provider_failed", CoreType::String),
            variant("provider_ready", CoreType::Int),
        ];

        let (_, _, fields) = tagged_union_by_constructor_name("Failed", &variants).unwrap();

        assert_eq!(fields, vec![CoreType::String]);
    }

    #[test]
    fn constructor_name_rejects_ambiguous_provider_prefixes() {
        let variants = vec![
            variant("left_failed", CoreType::String),
            variant("right_failed", CoreType::Int),
        ];

        assert!(tagged_union_by_constructor_name("Failed", &variants).is_none());
    }
}
