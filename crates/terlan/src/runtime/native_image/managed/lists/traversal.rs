//! Bounded leaf-wise traversal of immutable regular, relaxed, and sliced lists.

use std::ops::Range;

use super::*;

/// Traverses one RRB node using regular arithmetic or relaxed cumulative sizes.
pub(super) fn node_get(
    heap: &ActorHeap,
    descriptor: &ManagedListDescriptor,
    node: &NodeView<'_>,
    index: usize,
) -> Result<ManagedFieldValue, ManagedMemoryError> {
    if index >= node.total {
        return Err(ManagedMemoryError::CollectionIndexOutOfBounds);
    }
    if node.kind == NODE_LEAF {
        let offset = packed_slot_offset(descriptor.element_type, NODE_HEADER_BYTES, index)?;
        return decode_list_slot(
            heap,
            descriptor,
            node.reference.erase(),
            node.payload,
            offset,
        );
    }
    let (child_index, child_start) = if node.kind == NODE_REGULAR {
        let first: TvmRef<RrbNode> = heap
            .reference_field(node.reference, NODE_HEADER_BYTES)?
            .cast();
        let first = read_node(heap, descriptor, first)?;
        if index < first.total {
            return node_get(heap, descriptor, &first, index);
        }
        let child_index = index / first.total;
        (child_index, child_index * first.total)
    } else if node.kind == NODE_RELAXED {
        let sizes_offset = NODE_HEADER_BYTES + node.count * 8;
        let mut prior = 0;
        let mut selected = None;
        for child in 0..node.count {
            let cumulative = read_u64(node.payload, sizes_offset + child * 8)?;
            if index < cumulative {
                selected = Some((child, prior));
                break;
            }
            prior = cumulative;
        }
        selected.ok_or(ManagedMemoryError::CorruptedCollection)?
    } else {
        return Err(ManagedMemoryError::CorruptedCollection);
    };
    if child_index >= node.count {
        return Err(ManagedMemoryError::CorruptedCollection);
    }
    let child = heap
        .reference_field(node.reference, NODE_HEADER_BYTES + child_index * 8)?
        .cast();
    let child = read_node(heap, descriptor, child)?;
    node_get(heap, descriptor, &child, index - child_start)
}

pub(super) fn visit(
    heap: &ActorHeap,
    descriptor: &ManagedListDescriptor,
    list: TvmRef<ManagedList>,
    start: usize,
    visitor: &mut impl FnMut(ManagedFieldValue) -> Result<(), ManagedMemoryError>,
) -> Result<(), ManagedMemoryError> {
    let (header, payload) = read_root(heap, descriptor, list)?;
    validate_element_count(header.length)?;
    if start > header.length {
        return Err(ManagedMemoryError::CollectionIndexOutOfBounds);
    }
    if start == header.length {
        return Ok(());
    }
    match header.form {
        FORM_INLINE if header.length <= INLINE_LIMIT => visit_slots(
            heap,
            descriptor,
            list.erase(),
            payload,
            ROOT_HEADER_BYTES,
            start..header.length,
            visitor,
        ),
        FORM_TREE => {
            let end = header
                .start
                .checked_add(header.length)
                .ok_or(ManagedMemoryError::CorruptedCollection)?;
            let start = header
                .start
                .checked_add(start)
                .ok_or(ManagedMemoryError::CorruptedCollection)?;
            let tree = heap.reference_field(list, TREE_REFERENCE_OFFSET)?.cast();
            let tree = read_node(heap, descriptor, tree)?;
            visit_node(heap, descriptor, &tree, start..end, visitor)
        }
        _ => Err(ManagedMemoryError::CorruptedCollection),
    }
}

fn visit_node(
    heap: &ActorHeap,
    descriptor: &ManagedListDescriptor,
    node: &NodeView<'_>,
    range: Range<usize>,
    visitor: &mut impl FnMut(ManagedFieldValue) -> Result<(), ManagedMemoryError>,
) -> Result<(), ManagedMemoryError> {
    if range.start > range.end || range.end > node.total {
        return Err(ManagedMemoryError::CorruptedCollection);
    }
    if node.kind == NODE_LEAF {
        if node.total != node.count {
            return Err(ManagedMemoryError::CorruptedCollection);
        }
        return visit_slots(
            heap,
            descriptor,
            node.reference.erase(),
            node.payload,
            NODE_HEADER_BYTES,
            range,
            visitor,
        );
    }
    let mut prior = 0usize;
    for index in 0..node.count {
        let child = heap
            .reference_field(node.reference, NODE_HEADER_BYTES + index * 8)?
            .cast();
        let child_view = read_node(heap, descriptor, child)?;
        if child_view.height.checked_add(1) != Some(node.height) {
            return Err(ManagedMemoryError::CorruptedCollection);
        }
        let end = prior
            .checked_add(child_view.total)
            .ok_or(ManagedMemoryError::CorruptedCollection)?;
        if node.kind == NODE_RELAXED
            && read_u64(node.payload, NODE_HEADER_BYTES + node.count * 8 + index * 8)? != end
        {
            return Err(ManagedMemoryError::CorruptedCollection);
        }
        if range.start < end && range.end > prior {
            visit_node(
                heap,
                descriptor,
                &child_view,
                range.start.saturating_sub(prior)..range.end.min(end) - prior,
                visitor,
            )?;
        }
        prior = end;
    }
    if prior != node.total {
        return Err(ManagedMemoryError::CorruptedCollection);
    }
    Ok(())
}

/// Bounds are proved once per leaf; typed slots retain owner and value validation.
fn visit_slots(
    heap: &ActorHeap,
    descriptor: &ManagedListDescriptor,
    object: TvmRef<()>,
    payload: &[u8],
    base: usize,
    range: Range<usize>,
    visitor: &mut impl FnMut(ManagedFieldValue) -> Result<(), ManagedMemoryError>,
) -> Result<(), ManagedMemoryError> {
    let (end, stride) = packed_slot_layout(descriptor.element_type, base, range.end)?;
    if end > payload.len() {
        return Err(ManagedMemoryError::CorruptedCollection);
    }
    let mut offset = packed_slot_offset(descriptor.element_type, base, range.start)?;
    for _ in range {
        visitor(decode_list_slot(heap, descriptor, object, payload, offset)?)?;
        offset += stride;
    }
    Ok(())
}
