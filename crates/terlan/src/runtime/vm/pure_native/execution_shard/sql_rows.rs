//! Restore optional SQL cells using the admitted result layout on the owning shard.
use super::{NativeBoundaryReplyTerm, NativeBoundaryTerm as Term, TvmBoundaryType};
use crate::runtime::native_image::managed::{
    ManagedFieldType, ManagedLayoutRegistry, SemanticTypeId,
};

/// SQL NULL already arrives as None. A present cell arrives as a scalar even
/// when its declared field is optional. Preserve all other capability shapes.
pub(super) fn restore_options(
    layouts: &ManagedLayoutRegistry,
    result: &TvmBoundaryType,
    reply: &mut NativeBoundaryReplyTerm,
) {
    let (TvmBoundaryType::Managed(id), NativeBoundaryReplyTerm::Ok(term)) = (result, reply) else {
        return;
    };
    let Some((payload_type, payload)) =
        unwrap_variant(layouts, SemanticTypeId::from_bytes(*id), term, "Ok")
    else {
        return;
    };
    let (row_type, rows) = match payload {
        Term::List(rows) => {
            let Some(list) = layouts
                .collection(payload_type)
                .and_then(|c| c.list_descriptor())
            else {
                return;
            };
            let ManagedFieldType::Reference(row) = list.element_type() else {
                return;
            };
            (row, rows.as_mut_slice())
        }
        other => {
            let Some((row, value)) = unwrap_variant(layouts, payload_type, other, "Some") else {
                return;
            };
            (row, std::slice::from_mut(value))
        }
    };
    let [row] = layouts.layouts(row_type) else {
        return;
    };
    for (index, field) in row.fields().iter().enumerate() {
        let ManagedFieldType::Reference(id) = field.field_type() else {
            continue;
        };
        let variants = layouts.layouts(id);
        if !variants.iter().any(|v| v.variant_name() == Some("Some"))
            || !variants.iter().any(|v| v.variant_name() == Some("None"))
        {
            continue;
        }
        for value in rows.iter_mut() {
            let Term::Record { fields, .. } = value else {
                continue;
            };
            let Some((name, cell)) = fields.get_mut(index) else {
                continue;
            };
            if field.name() == Some(name.as_str()) && !matches!(cell, Term::Record { .. }) {
                let present = std::mem::replace(cell, Term::Unit);
                *cell = Term::Record {
                    name: "Some".into(),
                    fields: vec![("value".into(), present)],
                };
            }
        }
    }
}

/// Follow a single reference payload only when the reply and declared variant agree.
fn unwrap_variant<'a>(
    layouts: &ManagedLayoutRegistry,
    id: SemanticTypeId,
    term: &'a mut Term,
    variant: &str,
) -> Option<(SemanticTypeId, &'a mut Term)> {
    let Term::Record { name, fields } = term else {
        return None;
    };
    if name != variant {
        return None;
    }
    let layout = layouts
        .layouts(id)
        .iter()
        .find(|v| v.variant_name() == Some(variant))?;
    let ([field], [(_, value)]) = (layout.fields(), fields.as_mut_slice()) else {
        return None;
    };
    let ManagedFieldType::Reference(payload) = field.field_type() else {
        return None;
    };
    Some((payload, value))
}
