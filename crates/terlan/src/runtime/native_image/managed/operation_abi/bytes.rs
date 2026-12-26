//! Generated-code operations for actor-owned immutable byte sequences.

use super::super::{
    managed_string_semantic_id, ActorHeap, ManagedBytes, ManagedFieldValue, ManagedLayoutRegistry,
    ManagedList, ManagedMemoryError, ManagedString, SemanticTypeId, TvmRef,
};
use super::reference_word;

const MAGIC: &[u8; 4] = b"TVMB";
const VERSION: u16 = 1;
const HEADER_BYTES: usize = 8;
const SEMANTIC_BYTES: usize = 16;
const OPERATION_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES;
const FROM_LIST: u8 = 1;
const TO_LIST: u8 = 2;
const LENGTH: u8 = 3;
const CONCAT: u8 = 4;
const SLICE: u8 = 5;
const READ_UINT_BE: u8 = 6;
const READ_INT_BE: u8 = 7;
const READ_UINT_LE: u8 = 8;
const READ_INT_LE: u8 = 9;
const STARTS_WITH: u8 = 10;
const CONTAINS: u8 = 11;
const FIRST_NON_ASCII_WHITESPACE: u8 = 12;
const FROM_UTF8: u8 = 13;
const UTF8_PREFIX: u8 = 14;

/// Encodes a checked prefix and whether any trailing bytes can still be completed.
pub fn encode_bytes_utf8_prefix_operation(pair: SemanticTypeId) -> Vec<u8> {
    operation(UTF8_PREFIX, pair, true)
}

/// Encodes conversion from the identified managed byte list into immutable bytes.
pub fn encode_bytes_from_list_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(FROM_LIST, list_semantic, true)
}

/// Encodes an exact UTF-8 string-to-bytes conversion.
pub fn encode_bytes_from_utf8_operation() -> Vec<u8> {
    operation(FROM_UTF8, managed_string_semantic_id(), true)
}

/// Encodes conversion from immutable bytes into the identified managed byte list.
pub fn encode_bytes_to_list_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(TO_LIST, list_semantic, true)
}

/// Encodes a scalar byte-length query.
pub fn encode_bytes_length_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(LENGTH, list_semantic, false)
}

/// Encodes exact byte-prefix membership without list materialization.
pub fn encode_bytes_starts_with_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(STARTS_WITH, list_semantic, false)
}

/// Encodes exact byte-subsequence membership without list materialization.
pub fn encode_bytes_contains_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(CONTAINS, list_semantic, false)
}

/// Encodes the first non-ASCII-whitespace byte index, or `-1`.
pub fn encode_bytes_first_non_ascii_whitespace_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(FIRST_NON_ASCII_WHITESPACE, list_semantic, false)
}

/// Encodes allocation of the concatenation of two immutable byte values.
pub fn encode_bytes_concat_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(CONCAT, list_semantic, true)
}

/// Encodes a bounds-checked immutable byte slice.
pub fn encode_bytes_slice_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(SLICE, list_semantic, true)
}

/// Encodes a bounded big-endian unsigned bit-field read.
pub fn encode_bytes_read_uint_be_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(READ_UINT_BE, list_semantic, false)
}

/// Encodes a bounded big-endian signed bit-field read.
pub fn encode_bytes_read_int_be_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(READ_INT_BE, list_semantic, false)
}

/// Encodes a bounded little-endian unsigned bit-field read.
pub fn encode_bytes_read_uint_le_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(READ_UINT_LE, list_semantic, false)
}

/// Encodes a bounded little-endian signed bit-field read.
pub fn encode_bytes_read_int_le_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    operation(READ_INT_LE, list_semantic, false)
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(super) fn bytes_operation_result_is_reference(encoded: &[u8]) -> bool {
    encoded.get(7) == Some(&1)
}

pub(super) fn execute_bytes_operation(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    encoded: &[u8],
    words: &[i64],
) -> Result<u64, ManagedMemoryError> {
    let (operation, list_semantic) = decode(encoded)?;
    match operation {
        UTF8_PREFIX => {
            let [input] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let bytes = heap.read_bytes(reference_word(*input)?.cast::<ManagedBytes>())?;
            let (prefix, valid) = match std::str::from_utf8(bytes) {
                Ok(text) => (text, true),
                Err(error) if error.error_len().is_none() => {
                    let prefix = std::str::from_utf8(&bytes[..error.valid_up_to()])
                        .map_err(|_| ManagedMemoryError::InvalidAggregateField)?;
                    (prefix, true)
                }
                Err(_) => ("", false),
            };
            let pair = super::unique_layout(layouts, list_semantic, 2)?;
            // End the borrow of the input before growing the same heap.
            let prefix = prefix.to_owned();
            let text = heap.allocate_string(&prefix)?;
            heap.allocate_aggregate_ref(
                pair,
                &[
                    ManagedFieldValue::Reference(text.erase()),
                    ManagedFieldValue::Bool(valid),
                ],
            )
            .map(TvmRef::encoded_abi_word)
        }
        FROM_UTF8 => {
            let [text] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let bytes = heap
                .read_string(reference_word(*text)?.cast::<ManagedString>())?
                .as_bytes()
                .to_vec();
            heap.allocate_bytes(&bytes).map(TvmRef::encoded_abi_word)
        }
        FROM_LIST => {
            let [list] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let descriptor = layouts
                .collection(list_semantic)
                .and_then(|collection| collection.list_descriptor())
                .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
            let values =
                heap.list_elements(descriptor, reference_word(*list)?.cast::<ManagedList>())?;
            let bytes = values
                .into_iter()
                .map(|value| match value {
                    ManagedFieldValue::Int(value) => {
                        u8::try_from(value).map_err(|_| ManagedMemoryError::InvalidAggregateField)
                    }
                    _ => Err(ManagedMemoryError::ManagedTypeMismatch),
                })
                .collect::<Result<Vec<_>, _>>()?;
            heap.allocate_bytes(&bytes).map(TvmRef::encoded_abi_word)
        }
        TO_LIST => {
            let [bytes] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let descriptor = layouts
                .collection(list_semantic)
                .and_then(|collection| collection.list_descriptor())
                .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
            let elements = heap
                .read_bytes(reference_word(*bytes)?.cast::<ManagedBytes>())?
                .iter()
                .map(|value| ManagedFieldValue::Int(i64::from(*value)))
                .collect::<Vec<_>>();
            heap.list_from_elements(descriptor, &elements)
                .map(TvmRef::encoded_abi_word)
        }
        LENGTH => {
            let [bytes] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let length = heap
                .read_bytes(reference_word(*bytes)?.cast::<ManagedBytes>())?
                .len();
            i64::try_from(length)
                .map(|length| u64::from_ne_bytes(length.to_ne_bytes()))
                .map_err(|_| ManagedMemoryError::InvalidSequenceLength)
        }
        STARTS_WITH | CONTAINS => {
            let [value, pattern] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let value = heap.read_bytes(reference_word(*value)?.cast::<ManagedBytes>())?;
            let pattern = heap.read_bytes(reference_word(*pattern)?.cast::<ManagedBytes>())?;
            let matches = if operation == STARTS_WITH {
                value.starts_with(pattern)
            } else if pattern.is_empty() {
                true
            } else {
                value.windows(pattern.len()).any(|window| window == pattern)
            };
            Ok(u64::from(matches))
        }
        FIRST_NON_ASCII_WHITESPACE => {
            let [bytes] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let index = heap
                .read_bytes(reference_word(*bytes)?.cast::<ManagedBytes>())?
                .iter()
                .position(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
                .map_or(-1_i64, |index| i64::try_from(index).unwrap_or(i64::MAX));
            Ok(u64::from_ne_bytes(index.to_ne_bytes()))
        }
        CONCAT => {
            let [left, right] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let left = heap
                .read_bytes(reference_word(*left)?.cast::<ManagedBytes>())?
                .to_vec();
            let right = heap.read_bytes(reference_word(*right)?.cast::<ManagedBytes>())?;
            let mut joined = Vec::with_capacity(
                left.len()
                    .checked_add(right.len())
                    .ok_or(ManagedMemoryError::InvalidSequenceLength)?,
            );
            joined.extend_from_slice(&left);
            joined.extend_from_slice(right);
            heap.allocate_bytes(&joined).map(TvmRef::encoded_abi_word)
        }
        SLICE => {
            let [bytes, start, length] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let start = nonnegative_usize(*start)?;
            let length = nonnegative_usize(*length)?;
            let end = start
                .checked_add(length)
                .ok_or(ManagedMemoryError::InvalidSequenceLength)?;
            let selected = heap
                .read_bytes(reference_word(*bytes)?.cast::<ManagedBytes>())?
                .get(start..end)
                .ok_or(ManagedMemoryError::InvalidBitRange)?
                .to_vec();
            heap.allocate_bytes(&selected).map(TvmRef::encoded_abi_word)
        }
        READ_UINT_BE | READ_INT_BE | READ_UINT_LE | READ_INT_LE => {
            let [bytes, offset, width] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let offset = nonnegative_usize(*offset)?;
            let width = nonnegative_usize(*width)?;
            if !(1..=63).contains(&width) {
                return Err(ManagedMemoryError::InvalidManagedScalar);
            }
            let bytes = heap.read_bytes(reference_word(*bytes)?.cast::<ManagedBytes>())?;
            let end = offset
                .checked_add(width)
                .ok_or(ManagedMemoryError::InvalidBitRange)?;
            if end > bytes.len().saturating_mul(8) {
                return Err(ManagedMemoryError::InvalidBitRange);
            }
            let little = matches!(operation, READ_UINT_LE | READ_INT_LE);
            let signed = matches!(operation, READ_INT_BE | READ_INT_LE);
            let raw = read_integer_bits(bytes, offset, width, little);
            let value = if signed && raw & (1_u64 << (width - 1)) != 0 {
                (raw | (!0_u64 << width)) as i64
            } else {
                raw as i64
            };
            Ok(u64::from_ne_bytes(value.to_ne_bytes()))
        }
        _ => Err(ManagedMemoryError::InvalidAggregateAbi),
    }
}

fn nonnegative_usize(value: i64) -> Result<usize, ManagedMemoryError> {
    usize::try_from(value).map_err(|_| ManagedMemoryError::InvalidSequenceLength)
}

fn read_integer_bits(bytes: &[u8], offset: usize, width: usize, little: bool) -> u64 {
    if !little {
        return (0..width).fold(0_u64, |value, index| {
            (value << 1) | u64::from(read_bit(bytes, offset + index))
        });
    }
    let mut value = 0_u64;
    let mut source = 0usize;
    let mut group_start = 0usize;
    while group_start < width {
        let group_width = (width - group_start).min(8);
        for group_bit in (0..group_width).rev() {
            if read_bit(bytes, offset + source) {
                value |= 1_u64 << (group_start + group_bit);
            }
            source += 1;
        }
        group_start += group_width;
    }
    value
}

fn read_bit(bytes: &[u8], index: usize) -> bool {
    bytes[index / 8] & (1_u8 << (7 - index % 8)) != 0
}

fn operation(operation: u8, list_semantic: SemanticTypeId, reference: bool) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(OPERATION_BYTES);
    encoded.extend_from_slice(MAGIC);
    encoded.extend_from_slice(&VERSION.to_le_bytes());
    encoded.push(operation);
    encoded.push(u8::from(reference));
    encoded.extend_from_slice(&list_semantic.bytes());
    encoded
}

fn decode(encoded: &[u8]) -> Result<(u8, SemanticTypeId), ManagedMemoryError> {
    if encoded.len() != OPERATION_BYTES
        || encoded.get(..4) != Some(MAGIC)
        || encoded.get(4..6) != Some(&VERSION.to_le_bytes())
        || !matches!(encoded[7], 0 | 1)
    {
        return Err(ManagedMemoryError::InvalidAggregateAbi);
    }
    let semantic = encoded
        .get(HEADER_BYTES..OPERATION_BYTES)
        .and_then(|bytes| <[u8; SEMANTIC_BYTES]>::try_from(bytes).ok())
        .map(SemanticTypeId::from_bytes)
        .ok_or(ManagedMemoryError::InvalidAggregateAbi)?;
    Ok((encoded[6], semantic))
}
