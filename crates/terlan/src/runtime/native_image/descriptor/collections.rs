use super::super::image_cause;
use super::*;

/// Encodes the canonical ordered managed-collection schema table.
pub(super) fn encode_managed_collections(
    layouts: &[TvmManagedCollectionDescriptor],
) -> ImageResult<Vec<u8>> {
    let mut bytes = Vec::new();
    push_u16_count(&mut bytes, layouts.len())?;
    for layout in layouts {
        bytes.extend_from_slice(&layout.semantic_id);
        push_u32(
            &mut bytes,
            u32::try_from(layout.encoded_layout.len()).map_err(|error| {
                image_error(
                    "tvm.image.managed_collection_size",
                    "collection schema exceeds u32",
                )
                .with_source(error)
            })?,
        );
        bytes.extend_from_slice(&layout.encoded_layout);
    }
    Ok(bytes)
}

/// Decodes the bounded managed-collection schema table before validation.
pub(super) fn decode_managed_collections(
    bytes: &[u8],
) -> ImageResult<Vec<TvmManagedCollectionDescriptor>> {
    let mut reader = Reader::new(bytes);
    let count = reader.u16()? as usize;
    let mut layouts = Vec::with_capacity(count);
    for _ in 0..count {
        let semantic_id = reader.array()?;
        let length = reader.u32()? as usize;
        layouts.push(TvmManagedCollectionDescriptor {
            semantic_id,
            encoded_layout: reader.take(length)?.to_vec(),
        });
    }
    reader.finish()?;
    Ok(layouts)
}

/// Validates collection ordering, semantic ownership, and canonical bytes.
pub(super) fn validate_managed_collections(
    layouts: &[TvmManagedCollectionDescriptor],
) -> ImageResult<()> {
    for pair in layouts.windows(2) {
        let left = (&pair[0].semantic_id, pair[0].encoded_layout.as_slice());
        let right = (&pair[1].semantic_id, pair[1].encoded_layout.as_slice());
        if left >= right {
            return Err(image_error(
                "tvm.image.managed_collection_order",
                "collection schemas must be unique and ordered",
            ));
        }
    }
    for layout in layouts {
        let decoded = decode_collection_layout(&layout.encoded_layout).map_err(|error| {
            image_error(
                "tvm.image.managed_collection",
                format_args!(
                    "{error}; semantic={:?}; bytes={}; prefix={:02x?}",
                    layout.semantic_id,
                    layout.encoded_layout.len(),
                    &layout.encoded_layout[..layout.encoded_layout.len().min(24)],
                ),
            )
            .with_source(error)
        })?;
        if decoded.semantic_id().bytes() != layout.semantic_id {
            return Err(image_error(
                "tvm.image.managed_collection_identity",
                "collection semantic identity mismatch",
            ));
        }
        let canonical = encode_collection_layout(&decoded).map_err(|error| {
            image_error(
                "tvm.image.managed_collection",
                format_args!(
                    "{error}; canonical={}; kind={:?}; reference_variants={}",
                    decoded.canonical_type(),
                    decoded.kind(),
                    decoded
                        .list_descriptor()
                        .map(|list| list.reference_variants().len())
                        .unwrap_or(0),
                ),
            )
            .with_source(error)
        })?;
        if canonical != layout.encoded_layout {
            return Err(image_error(
                "tvm.image.managed_collection_canonical",
                "collection schema is not canonical",
            ));
        }
    }
    Ok(())
}

/// Encodes one canonical bounded list of UTF-8 identities.
pub(super) fn encode_text_list(values: &[String]) -> ImageResult<Vec<u8>> {
    let mut bytes = Vec::new();
    push_u16_count(&mut bytes, values.len())?;
    for value in values {
        push_text(&mut bytes, value)?;
    }
    Ok(bytes)
}

/// Decodes one bounded list of UTF-8 identities.
pub(super) fn decode_text_list(bytes: &[u8]) -> ImageResult<Vec<String>> {
    let mut reader = Reader::new(bytes);
    let count = reader.u16()? as usize;
    let values = (0..count)
        .map(|_| reader.text())
        .collect::<Result<Vec<_>, _>>()?;
    reader.finish()?;
    Ok(values)
}

/// Validates canonical ordering through the shared finite atom-table type.
pub(super) fn validate_atoms(atoms: &[String]) -> ImageResult<()> {
    let table = AtomTable::new(atoms.iter().cloned())
        .map_err(|error| image_cause("tvm.image.atoms", error))?;
    let canonical = table.identities().collect::<Vec<_>>();
    if canonical.len() != atoms.len()
        || canonical
            .iter()
            .zip(atoms)
            .any(|(canonical, actual)| *canonical != actual)
    {
        return Err(image_error(
            "tvm.image.atom_order",
            "atom identities must be unique and ordered",
        ));
    }
    Ok(())
}
