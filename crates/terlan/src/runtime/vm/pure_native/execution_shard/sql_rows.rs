//! Align SQL cells and restore options using the admitted result layout.
use super::{NativeBoundaryReplyTerm, NativeBoundaryTerm as Term, TvmBoundaryType};
use crate::runtime::native_image::managed::{
    ManagedAggregateKind, ManagedFieldType, ManagedLayoutRegistry, SemanticTypeId,
};

/// SQL NULL already arrives as None. A present cell arrives as a scalar or resource even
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
    // SQL projection order may differ from declaration order. Align names
    // before wrapping optional cells. Leave missing, extra or duplicate keys
    // for the normal strict layout check. Tuple cells follow SELECT order.
    for value in rows.iter_mut() {
        let Term::Record { name, fields } = value else {
            continue;
        };
        if fields.len() != row.fields().len() {
            continue;
        }
        if row.kind() == ManagedAggregateKind::Tuple {
            *value = Term::Tuple(
                std::mem::take(fields)
                    .into_iter()
                    .map(|(_, cell)| cell)
                    .collect(),
            );
            continue;
        }
        // The driver receives the SQL annotation's spelling. A type alias
        // or generic application can differ from the admitted nominal name.
        // Use the VM's resolved identity and still check every named field.
        if row.kind() == ManagedAggregateKind::Record {
            let canonical = row.canonical_type();
            let nominal = canonical
                .strip_prefix("Named(")
                .and_then(|ty| ty.strip_suffix(')'))
                .unwrap_or(canonical);
            if name != nominal {
                nominal.clone_into(name);
            }
        }
        for (index, field) in row.fields().iter().enumerate() {
            let Some(name) = field.name() else { break };
            if fields[index].0 != name {
                let Some(offset) = fields[index + 1..].iter().position(|(key, _)| key == name)
                else {
                    break;
                };
                fields.swap(index, index + 1 + offset);
            }
        }
    }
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
            let cell = match value {
                Term::Record { fields, .. } => fields
                    .get_mut(index)
                    .filter(|(name, _)| field.name() == Some(name.as_str()))
                    .map(|(_, cell)| cell),
                Term::Tuple(cells) if row.kind() == ManagedAggregateKind::Tuple => {
                    cells.get_mut(index)
                }
                _ => None,
            };
            let Some(cell) = cell else { continue };
            if !matches!(cell, Term::Record { name, .. } if name == "None" || name == "Some") {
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
