//! Reconstruct an existing closed sum at a wider checked union boundary.

use super::{is_boxed, CoreType, NativeConstructorLayouts, NativeExpr, NativeType};
use crate::compiler::native_ir::{constructors::NativeConstructorLayout, structured_case::project};
use crate::runtime::native_image::managed::encode_managed_variant_is_operation;
use std::collections::HashMap;

/// Check the complete source domain before mapping any physical variant.
/// Boxed sums select by payload ABI, tagged sums by the exact checked member.
pub(in crate::compiler::native_ir) fn lower_widening(
    source: NativeType,
    target: &CoreType,
    target_native: NativeType,
    params: &HashMap<String, usize>,
    constructors: &NativeConstructorLayouts,
    lower: impl FnOnce() -> Result<NativeExpr, String>,
) -> Result<Option<NativeExpr>, String> {
    let (NativeType::ManagedRef(semantic), CoreType::Union(to)) = (source, target) else {
        return Ok(None);
    };
    let mut origins = Vec::new();
    let mut destinations = Vec::new();
    for layout in constructors.for_result(source) {
        if matches!(layout.result_core_type, Some(CoreType::Union(_))) {
            origins.push(layout.as_ref());
        }
    }
    if source != target_native {
        for layout in constructors.for_result(target_native) {
            if layout.result_core_type.as_ref() == Some(target) {
                destinations.push(layout.as_ref());
            }
        }
    }
    let Some(original @ CoreType::Union(from)) = origins
        .first()
        .copied()
        .and_then(|l| l.result_core_type.as_ref())
    else {
        return Ok(None);
    };
    let boxed = is_boxed(original);
    if boxed != is_boxed(target) || !from.iter().all(|member| to.contains(member)) {
        return Ok(None);
    }
    let local;
    if destinations.is_empty() {
        local = constructors.local_union_layouts(target)?;
        destinations.extend(
            local
                .values()
                .filter(|layout| {
                    layout.result == target_native
                        && layout.result_core_type.as_ref() == Some(target)
                })
                .map(AsRef::as_ref),
        );
    }
    origins.sort_by_key(|l| l.descriptor.discriminant());
    origins.dedup();
    let count = origins.len();
    let slot = params.values().max().map_or(0, |i| i + 1);
    let mut clauses = Vec::with_capacity(count);
    for (index, origin) in origins.into_iter().enumerate() {
        let descriptor = &origin.descriptor;
        if descriptor.discriminant() != Some(index as u32)
            || descriptor.variant_count() != Some(count as u32)
            || origin.result_core_type.as_ref() != Some(original)
        {
            return Ok(None);
        }
        let matches = |out: &&NativeConstructorLayout| {
            origin.parameters == out.parameters
                && (boxed
                    || out.descriptor.discriminant().is_some_and(|i| {
                        from.get(index)
                            .is_some_and(|member| to.get(i as usize) == Some(member))
                    }))
        };
        let Some(out) = destinations.iter().copied().find(matches) else {
            return Ok(None);
        };
        let fields = origin
            .parameters
            .iter()
            .enumerate()
            .map(|(position, ty)| project(NativeExpr::Param(slot), semantic, position, *ty))
            .collect::<Result<Vec<_>, _>>()?;
        let predicate = if index + 1 == count {
            NativeExpr::Bool(true)
        } else {
            NativeExpr::ManagedOperation {
                encoded: encode_managed_variant_is_operation(semantic, index as u32).into(),
                args: vec![NativeExpr::Param(slot)],
            }
        };
        clauses.push((
            predicate,
            NativeExpr::Construct {
                descriptor: out.descriptor.clone(),
                encoded_layout: out.encoded_layout.clone(),
                fields,
            },
        ));
    }
    // Effects and allocations in the source expression must happen exactly once.
    Ok(Some(NativeExpr::Let {
        bindings: vec![lower()?],
        body: Box::new(NativeExpr::If { clauses }),
    }))
}
