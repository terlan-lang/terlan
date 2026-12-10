//! Bounded managed-value operations invoked by generated native code.

use std::{num::NonZeroUsize, sync::Arc};

use super::{
    ActorHeap, ManagedAggregate, ManagedAggregateDescriptor, ManagedFieldValue,
    ManagedLayoutRegistry, ManagedList, ManagedMap, ManagedMemoryError, ManagedStringKeySemantics,
    SemanticTypeId, TvmRef,
};

#[path = "operation_abi/binary_pattern.rs"]
mod binary_pattern;
#[path = "operation_abi/bitstring.rs"]
mod bitstring;
#[path = "operation_abi/bytes.rs"]
mod bytes;
#[path = "operation_abi/collections.rs"]
mod collections;
#[path = "operation_abi/equality.rs"]
mod equality;
#[path = "operation_abi/erased.rs"]
mod erased;
pub use erased::{
    encode_erased_value_box_operation, encode_erased_value_is_type_operation,
    encode_erased_value_unbox_operation,
};
#[path = "operation_abi/field.rs"]
mod field;
#[path = "operation_abi/float.rs"]
mod float;
mod immediate_union;
#[cfg(test)]
#[path = "operation_abi/http_test.rs"]
mod retired_http_test;
pub(crate) use immediate_union::{
    immediate_variant, immediate_variant_word, is_immediate_union_word,
};
#[path = "operation_abi/integer.rs"]
mod integer;
#[path = "operation_abi/memory.rs"]
mod memory;
#[path = "operation_abi/pattern.rs"]
mod pattern;
#[path = "operation_abi/projection.rs"]
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod projection;
#[cfg(test)]
#[path = "operation_abi/session_cookie_test.rs"]
mod retired_session_test;
#[path = "operation_abi/string.rs"]
mod string;
mod string_pattern;
#[path = "operation_abi/template.rs"]
mod template;
pub use binary_pattern::{
    encode_binary_pattern_extract_operation, encode_binary_pattern_matches_operation,
    ManagedBinaryPatternEndian, ManagedBinaryPatternField,
};
pub use bitstring::{encode_bitstring_operation, ManagedBitStringOperation};
pub use bytes::{
    encode_bytes_concat_operation, encode_bytes_contains_operation,
    encode_bytes_first_non_ascii_whitespace_operation, encode_bytes_from_list_operation,
    encode_bytes_from_utf8_operation, encode_bytes_length_operation,
    encode_bytes_read_int_be_operation, encode_bytes_read_int_le_operation,
    encode_bytes_read_uint_be_operation, encode_bytes_read_uint_le_operation,
    encode_bytes_slice_operation, encode_bytes_starts_with_operation,
    encode_bytes_to_list_operation,
};
pub use collections::{
    encode_iterator_next_operation, encode_list_append_operation, encode_list_clear_operation,
    encode_list_concat_operation, encode_list_first_operation, encode_list_first_option_operation,
    encode_list_from_elements_operation, encode_list_get_operation, encode_list_is_empty_operation,
    encode_list_length_operation, encode_list_prepend_operation, encode_list_rest_operation,
    encode_list_rest_option_operation, encode_list_subtract_operation, encode_map_clear_operation,
    encode_map_contains_operation, encode_map_empty_operation, encode_map_from_entries_operation,
    encode_map_from_entry_list_operation, encode_map_get_operation,
    encode_map_get_option_operation, encode_map_is_empty_operation, encode_map_iterator_operation,
    encode_map_length_operation, encode_map_put_operation, encode_map_remove_operation,
    encode_map_take_operation, encode_set_add_operation, encode_set_clear_operation,
    encode_set_contains_operation, encode_set_empty_operation, encode_set_from_list_operation,
    encode_set_is_empty_operation, encode_set_iterator_operation, encode_set_length_operation,
    encode_set_remove_operation,
};
pub use equality::encode_managed_value_equal_operation;
pub(crate) use field::field_word;
pub use float::{
    encode_float_acos_operation, encode_float_acosh_operation, encode_float_asin_operation,
    encode_float_asinh_operation, encode_float_atan2_operation, encode_float_atan_operation,
    encode_float_atanh_operation, encode_float_cbrt_operation, encode_float_cos_operation,
    encode_float_cosh_operation, encode_float_exp2_operation, encode_float_exp_operation,
    encode_float_expm1_operation, encode_float_from_string_operation, encode_float_hypot_operation,
    encode_float_log10_operation, encode_float_log1p_operation, encode_float_log2_operation,
    encode_float_log_operation, encode_float_pow_operation, encode_float_round_operation,
    encode_float_sin_operation, encode_float_sinh_operation, encode_float_sqrt_operation,
    encode_float_tan_operation, encode_float_tanh_operation, encode_float_to_int_exact_operation,
    encode_float_to_string_operation, encode_float_trunc_operation,
};
pub use integer::{
    encode_int_checked_mul_div_operation, encode_int_checked_mul_div_round_operation,
    encode_int_from_string_base_operation, encode_int_from_string_operation,
    encode_int_to_string_base_operation, encode_int_to_string_operation,
};
pub use memory::{encode_memory_retained_size_operation, encode_memory_shallow_size_operation};
pub use pattern::{encode_managed_type_is_operation, encode_managed_variant_is_operation};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use projection::{decode_aggregate_field_projection, scalar_string_projection_rewrite};
use string::{
    append_strings, concatenate_strings, join_string_list, prepend_string_literal, strings_equal,
    transform_string,
};
pub use string::{
    encode_atom_to_string_operation, encode_string_byte_size_operation,
    encode_string_characters_operation, encode_string_codepoints_operation,
    encode_string_compare_operation, encode_string_contains_operation,
    encode_string_ends_with_operation, encode_string_length_operation,
    encode_string_lowercase_operation, encode_string_replace_operation,
    encode_string_reverse_operation, encode_string_split_once_operation,
    encode_string_split_operation, encode_string_starts_with_operation,
    encode_string_trim_end_operation, encode_string_trim_operation,
    encode_string_trim_start_operation, encode_string_uppercase_operation,
    encode_string_utf8_byte_at_operation, encode_string_utf8_find_any_byte_operation,
    encode_string_utf8_slice_operation,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use string_pattern::{
    encode_string_pattern_extract_operation, encode_string_pattern_matches_operation,
    ManagedStringCaptureKind, ManagedStringPatternSegment,
};
pub use template::{encode_template_render_operation, ManagedTemplateValueKind};

const MAGIC: &[u8; 4] = b"TVMO";
const VERSION: u16 = 1;
const HEADER_BYTES: usize = 8;
const PROJECT: u8 = 1;
const STRING_MAP_GET_OPTION: u8 = 2;
const LIST_EMPTY: u8 = 3;
const AGGREGATE_REPLACE_FIELD: u8 = 4;
const AGGREGATE_APPEND_PAIR: u8 = 5;
const AGGREGATE_APPEND_VALUE: u8 = 6;
const STRING_EQUAL: u8 = 7;
const STRING_APPEND: u8 = 8;
const PROJECT_SCALAR: u8 = 9;
const STRING_LIST_JOIN: u8 = 10;
const STRING_ESCAPE_HTML_TEXT: u8 = 11;
const STRING_ESCAPE_HTML_ATTRIBUTE: u8 = 12;
const STRING_PREPEND_LITERAL: u8 = 13;
const STRING_PREPEND_PROJECTED_LITERAL: u8 = 14;
const STRING_CONCAT: u8 = 15;
const MEMORY_SHALLOW_SIZE: u8 = 16;
const MEMORY_RETAINED_SIZE: u8 = 17;
const SEMANTIC_BYTES: usize = 16;
const PROJECT_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES + 4;
const MAP_GET_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES * 2;
const LIST_EMPTY_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES;
const REPLACE_FIELD_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES + 4;
const APPEND_PAIR_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES * 3 + 4;
const APPEND_VALUE_BYTES: usize = HEADER_BYTES + SEMANTIC_BYTES * 2 + 4;

/// Authenticated managed-operation family selected from the four-byte ABI magic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ManagedOperationFamily {
    Generic,
    BinaryPattern,
    StringPattern,
    BitString,
    Bytes,
    Collections,
    Equality,
    Erased,
    Float,
    Integer,
    Pattern,
    String,
    Template,
}

/// Selects one managed-operation family without repeatedly scanning the payload.
fn managed_operation_family(encoded: &[u8]) -> Option<ManagedOperationFamily> {
    match encoded.get(..4)? {
        [b'T', b'V', b'M', b'O'] => Some(ManagedOperationFamily::Generic),
        [b'T', b'V', b'P', b'B'] => Some(ManagedOperationFamily::BinaryPattern),
        [b'T', b'V', b'P', b'S'] => Some(ManagedOperationFamily::StringPattern),
        [b'T', b'V', b'B', b'S'] => Some(ManagedOperationFamily::BitString),
        [b'T', b'V', b'M', b'B'] => Some(ManagedOperationFamily::Bytes),
        [b'T', b'V', b'M', b'C'] => Some(ManagedOperationFamily::Collections),
        [b'T', b'V', b'M', b'E'] => Some(ManagedOperationFamily::Equality),
        [b'T', b'V', b'M', b'X'] => Some(ManagedOperationFamily::Erased),
        [b'T', b'V', b'M', b'F'] => Some(ManagedOperationFamily::Float),
        [b'T', b'V', b'M', b'I'] => Some(ManagedOperationFamily::Integer),
        [b'T', b'V', b'M', b'P'] => Some(ManagedOperationFamily::Pattern),
        [b'T', b'V', b'M', b'U'] => Some(ManagedOperationFamily::String),
        [b'T', b'V', b'M', b'T'] => Some(ManagedOperationFamily::Template),
        _ => None,
    }
}

/// Reports whether bytes identify the managed-operation ABI family.
pub fn is_managed_operation(encoded: &[u8]) -> bool {
    managed_operation_family(encoded).is_some()
}

/// Reports whether one admitted managed ABI payload returns an opaque reference.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn managed_abi_result_is_reference(encoded: &[u8]) -> bool {
    if super::is_closure_allocation(encoded) {
        return true;
    }
    match managed_operation_family(encoded) {
        Some(ManagedOperationFamily::Generic) => !matches!(
            decode_operation(encoded),
            Ok(ManagedOperation::ProjectScalar { .. }
                | ManagedOperation::StringEqual
                | ManagedOperation::MemoryShallowSize
                | ManagedOperation::MemoryRetainedSize)
        ),
        Some(ManagedOperationFamily::BinaryPattern) => {
            binary_pattern::binary_pattern_result_is_reference(encoded)
        }
        Some(ManagedOperationFamily::StringPattern) => {
            string_pattern::string_pattern_result_is_reference(encoded)
        }
        Some(ManagedOperationFamily::BitString) => {
            bitstring::bitstring_result_is_reference(encoded)
        }
        Some(ManagedOperationFamily::Bytes) => bytes::bytes_operation_result_is_reference(encoded),
        Some(ManagedOperationFamily::Collections) => {
            collections::collection_operation_result_is_reference(encoded)
        }
        Some(ManagedOperationFamily::Equality | ManagedOperationFamily::Pattern) => false,
        Some(ManagedOperationFamily::Erased) => erased::result_is_reference(encoded),
        Some(ManagedOperationFamily::Float) => float::float_operation_result_is_reference(encoded),
        Some(ManagedOperationFamily::Integer) => true,
        Some(ManagedOperationFamily::String) => {
            string::string_operation_result_is_reference(encoded)
        }
        Some(ManagedOperationFamily::Template) | None => true,
    }
}

/// Encodes one checked aggregate field projection operation.
pub fn encode_aggregate_field_operation(
    semantic: SemanticTypeId,
    field: usize,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(PROJECT);
    encoded.extend_from_slice(&semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    Ok(encoded)
}

/// Encodes one checked aggregate field projection returning a scalar native word.
pub fn encode_aggregate_scalar_field_operation(
    semantic: SemanticTypeId,
    field: usize,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(PROJECT_SCALAR);
    encoded.extend_from_slice(&semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    Ok(encoded)
}

/// Encodes one managed string-map lookup returning `Option[String]`.
pub fn encode_string_map_get_option_operation(
    map_semantic: SemanticTypeId,
    option_semantic: SemanticTypeId,
) -> Vec<u8> {
    let mut encoded = header(STRING_MAP_GET_OPTION);
    encoded.extend_from_slice(&map_semantic.bytes());
    encoded.extend_from_slice(&option_semantic.bytes());
    encoded
}

/// Encodes allocation of one empty persistent managed list.
pub fn encode_list_empty_operation(list_semantic: SemanticTypeId) -> Vec<u8> {
    let mut encoded = header(LIST_EMPTY);
    encoded.extend_from_slice(&list_semantic.bytes());
    encoded
}

/// Encodes immutable replacement of one aggregate field.
pub fn encode_aggregate_replace_field_operation(
    aggregate_semantic: SemanticTypeId,
    field: usize,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(AGGREGATE_REPLACE_FIELD);
    encoded.extend_from_slice(&aggregate_semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    Ok(encoded)
}

/// Encodes persistent append of a two-field aggregate into an aggregate list field.
pub fn encode_aggregate_append_pair_operation(
    aggregate_semantic: SemanticTypeId,
    list_semantic: SemanticTypeId,
    pair_semantic: SemanticTypeId,
    field: usize,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(AGGREGATE_APPEND_PAIR);
    encoded.extend_from_slice(&aggregate_semantic.bytes());
    encoded.extend_from_slice(&list_semantic.bytes());
    encoded.extend_from_slice(&pair_semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    Ok(encoded)
}

/// Encodes persistent append of one value into an aggregate-owned list field.
pub fn encode_aggregate_append_value_operation(
    aggregate_semantic: SemanticTypeId,
    list_semantic: SemanticTypeId,
    field: usize,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(AGGREGATE_APPEND_VALUE);
    encoded.extend_from_slice(&aggregate_semantic.bytes());
    encoded.extend_from_slice(&list_semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    Ok(encoded)
}

/// Encodes checked value equality between two managed UTF-8 strings.
pub fn encode_string_equal_operation() -> Vec<u8> {
    header(STRING_EQUAL)
}

/// Encodes checked concatenation of two managed UTF-8 strings.
pub fn encode_string_append_operation() -> Vec<u8> {
    header(STRING_APPEND)
}

/// Encodes checked concatenation of two or more managed UTF-8 strings.
pub fn encode_string_concat_operation() -> Vec<u8> {
    header(STRING_CONCAT)
}

/// Encodes concatenation of one image-owned UTF-8 prefix and one managed string.
pub fn encode_string_prepend_literal_operation(
    literal: &str,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let length =
        u32::try_from(literal.len()).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(STRING_PREPEND_LITERAL);
    encoded.extend_from_slice(&length.to_le_bytes());
    encoded.extend_from_slice(literal.as_bytes());
    Ok(encoded)
}

/// Encodes projection and literal-prefix concatenation as one managed call.
pub fn encode_string_prepend_projected_literal_operation(
    semantic: SemanticTypeId,
    field: usize,
    literal: &str,
) -> Result<Vec<u8>, ManagedMemoryError> {
    let field = u32::try_from(field).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let length =
        u32::try_from(literal.len()).map_err(|_| ManagedMemoryError::InvalidAggregateAbi)?;
    let mut encoded = header(STRING_PREPEND_PROJECTED_LITERAL);
    encoded.extend_from_slice(&semantic.bytes());
    encoded.extend_from_slice(&field.to_le_bytes());
    encoded.extend_from_slice(&length.to_le_bytes());
    encoded.extend_from_slice(literal.as_bytes());
    Ok(encoded)
}

/// Encodes checked concatenation of one managed list of UTF-8 strings.
pub fn encode_string_list_join_operation() -> Vec<u8> {
    header(STRING_LIST_JOIN)
}

/// Encodes checked HTML text escaping of one managed UTF-8 string.
pub fn encode_string_escape_html_text_operation() -> Vec<u8> {
    header(STRING_ESCAPE_HTML_TEXT)
}

/// Encodes checked HTML attribute escaping of one managed UTF-8 string.
pub fn encode_string_escape_html_attribute_operation() -> Vec<u8> {
    header(STRING_ESCAPE_HTML_ATTRIBUTE)
}

/// Executes a checked managed-value operation without package services.
pub(crate) fn execute_managed_operation(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    encoded: &[u8],
    words: &[i64],
) -> Result<u64, ManagedMemoryError> {
    match managed_operation_family(encoded) {
        Some(ManagedOperationFamily::Generic) => {}
        Some(ManagedOperationFamily::BinaryPattern) => {
            return binary_pattern::execute_binary_pattern_operation(heap, encoded, words);
        }
        Some(ManagedOperationFamily::StringPattern) => {
            return string_pattern::execute_string_pattern_operation(heap, encoded, words);
        }
        Some(ManagedOperationFamily::BitString) => {
            return bitstring::execute_bitstring_operation(heap, encoded, words);
        }
        Some(ManagedOperationFamily::Bytes) => {
            return bytes::execute_bytes_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Collections) => {
            return collections::execute_collection_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Equality) => {
            return equality::execute_equality_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Erased) => {
            return erased::execute(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Float) => {
            return float::execute_float_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Integer) => {
            return integer::execute_integer_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Pattern) => {
            return pattern::execute_pattern_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::String) => {
            return string::execute_string_operation(heap, layouts, encoded, words);
        }
        Some(ManagedOperationFamily::Template) => {
            return template::execute_template_operation(heap, layouts, encoded, words);
        }
        None => return Err(ManagedMemoryError::InvalidAggregateAbi),
    }
    let operation = decode_operation(encoded)?;
    let reference = match operation {
        ManagedOperation::Project { semantic, field } => {
            let [aggregate] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            return project_field(heap, layouts, semantic, field, *aggregate);
        }
        ManagedOperation::ProjectScalar { semantic, field } => {
            let [aggregate] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            return project_field(heap, layouts, semantic, field, *aggregate);
        }
        ManagedOperation::StringMapGetOption {
            map_semantic,
            option_semantic,
        } => {
            let [map, key] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            lookup_string_map(heap, layouts, map_semantic, option_semantic, *map, *key)?.erase()
        }
        ManagedOperation::ListEmpty { list_semantic } => {
            let [] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            allocate_empty_list(heap, layouts, list_semantic)?
        }
        ManagedOperation::AggregateReplaceField { semantic, field } => {
            let [aggregate, replacement] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            replace_aggregate_field(heap, layouts, semantic, field, *aggregate, *replacement)?
        }
        ManagedOperation::AggregateAppendPair {
            aggregate_semantic,
            list_semantic,
            pair_semantic,
            field,
        } => {
            let [aggregate, first, second] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            append_pair_to_aggregate_list(
                heap,
                layouts,
                AggregateListTarget {
                    aggregate_semantic,
                    list_semantic,
                    pair_semantic,
                    field,
                    aggregate: *aggregate,
                },
                *first,
                *second,
            )?
        }
        ManagedOperation::AggregateAppendValue {
            aggregate_semantic,
            list_semantic,
            field,
        } => {
            let [aggregate, value] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            append_value_to_aggregate_list(
                heap,
                layouts,
                aggregate_semantic,
                list_semantic,
                field,
                *aggregate,
                *value,
            )?
        }
        ManagedOperation::StringEqual => {
            let [left, right] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            return strings_equal(heap, *left, *right).map(u64::from);
        }
        ManagedOperation::StringAppend => {
            let [left, right] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            append_strings(heap, *left, *right)?.erase()
        }
        ManagedOperation::StringConcat => {
            if words.len() < 2 {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            }
            concatenate_strings(heap, words)?.erase()
        }
        ManagedOperation::StringPrependLiteral(literal) => {
            let [right] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            prepend_string_literal(heap, literal, *right)?.erase()
        }
        ManagedOperation::StringPrependProjectedLiteral {
            semantic,
            field,
            literal,
        } => {
            let [aggregate] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let right = project_field(heap, layouts, semantic, field, *aggregate)?;
            prepend_string_literal(heap, literal, i64::from_ne_bytes(right.to_ne_bytes()))?.erase()
        }
        ManagedOperation::StringListJoin => {
            let [list] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            join_string_list(heap, layouts, *list)?.erase()
        }
        ManagedOperation::StringEscapeHtmlText => {
            let [value] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            transform_string(heap, *value, crate::terlan_html::escape_html_text)?.erase()
        }
        ManagedOperation::StringEscapeHtmlAttribute => {
            let [value] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            transform_string(heap, *value, crate::terlan_html::escape_html_attr)?.erase()
        }
        ManagedOperation::MemoryShallowSize => {
            let [value] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let reference = reference_word(*value)?;
            let size = heap.shallow_size(reference)?;
            return u64::try_from(size).map_err(|_| ManagedMemoryError::AllocationLimitExceeded);
        }
        ManagedOperation::MemoryRetainedSize => {
            let [value] = words else {
                return Err(ManagedMemoryError::InvalidAggregateArity);
            };
            let reference = reference_word(*value)?;
            let size = heap.retained_size(reference)?;
            return u64::try_from(size).map_err(|_| ManagedMemoryError::AllocationLimitExceeded);
        }
    };
    Ok(reference.encoded_abi_word())
}

#[path = "operation_abi/codec.rs"]
mod codec;
use codec::{decode_operation, header, ManagedOperation};

fn field_at(encoded: &[u8], offset: usize) -> Result<usize, ManagedMemoryError> {
    encoded
        .get(offset..offset + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(ManagedMemoryError::InvalidAggregateAbi)
}

/// Reads one exact trailing UTF-8 literal prefixed by its little-endian length.
fn literal_at(encoded: &[u8], offset: usize) -> Result<&str, ManagedMemoryError> {
    let length = encoded
        .get(offset..offset + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(ManagedMemoryError::InvalidAggregateAbi)?;
    let literal = encoded
        .get(offset + 4..)
        .filter(|literal| literal.len() == length)
        .ok_or(ManagedMemoryError::InvalidAggregateAbi)?;
    std::str::from_utf8(literal).map_err(|_| ManagedMemoryError::InvalidUtf8)
}

/// Reads one fixed-width semantic identity from encoded operation bytes.
fn semantic_at(encoded: &[u8], offset: usize) -> Result<SemanticTypeId, ManagedMemoryError> {
    encoded
        .get(offset..offset + SEMANTIC_BYTES)
        .and_then(|bytes| <[u8; SEMANTIC_BYTES]>::try_from(bytes).ok())
        .map(SemanticTypeId::from_bytes)
        .ok_or(ManagedMemoryError::InvalidAggregateAbi)
}

/// Projects one checked field into its fixed native word representation.
fn project_field(
    heap: &ActorHeap,
    layouts: &ManagedLayoutRegistry,
    semantic: SemanticTypeId,
    field: usize,
    aggregate: i64,
) -> Result<u64, ManagedMemoryError> {
    let reference = reference_word(aggregate)?;
    let descriptor = match layouts.layouts(semantic) {
        [descriptor] => descriptor.as_ref(),
        _ => layouts
            .layout_for_reference(heap, semantic, reference)
            .map_err(|_| ManagedMemoryError::ManagedTypeMismatch)?,
    };
    let value = heap
        .read_aggregate(reference.cast::<ManagedAggregate>(), descriptor)?
        .field(field)?;
    Ok(field_word(value))
}

/// Reports whether one exact immutable operation is a field projection.
pub(super) fn is_projection_operation(encoded: &[u8]) -> bool {
    encoded.len() == PROJECT_BYTES
        && encoded.get(..4) == Some(MAGIC)
        && encoded.get(4..6) == Some(&VERSION.to_le_bytes())
        && encoded
            .get(6)
            .is_some_and(|operation| matches!(*operation, PROJECT | PROJECT_SCALAR))
        && encoded.get(7) == Some(&0)
}

/// Executes one read-only projection without entering the allocation path.
pub(super) fn execute_projection_operation(
    heap: &ActorHeap,
    layouts: &ManagedLayoutRegistry,
    encoded: &[u8],
    words: &[i64],
) -> Result<u64, ManagedMemoryError> {
    let (semantic, field) = match decode_operation(encoded)? {
        ManagedOperation::Project { semantic, field }
        | ManagedOperation::ProjectScalar { semantic, field } => (semantic, field),
        _ => return Err(ManagedMemoryError::InvalidManagedOperation),
    };
    let [aggregate] = words else {
        return Err(ManagedMemoryError::InvalidAggregateArity);
    };
    project_field(heap, layouts, semantic, field, *aggregate)
}

/// Looks up one string map and wraps the result in its managed option union.
fn lookup_string_map(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    map_semantic: SemanticTypeId,
    option_semantic: SemanticTypeId,
    map: i64,
    key: i64,
) -> Result<TvmRef<ManagedAggregate>, ManagedMemoryError> {
    let map = reference_word(map)?;
    let key = reference_word(key)?;
    let collection = layouts
        .collection(map_semantic)
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    let descriptor = collection
        .map_descriptor()
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    let value = heap.map_get(
        descriptor,
        map.cast::<ManagedMap>(),
        ManagedFieldValue::Reference(key),
        &mut ManagedStringKeySemantics,
    )?;
    let (variant, fields) = match value {
        Some(ManagedFieldValue::Reference(value)) => {
            ("Some", vec![ManagedFieldValue::Reference(value)])
        }
        Some(_) => return Err(ManagedMemoryError::ManagedTypeMismatch),
        None => ("None", Vec::new()),
    };
    let option = option_layout(layouts, option_semantic, variant, fields.len())?;
    heap.allocate_aggregate_ref(option, &fields)
}

/// Allocates one empty list from its admitted collection descriptor.
fn allocate_empty_list(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    semantic: SemanticTypeId,
) -> Result<TvmRef<()>, ManagedMemoryError> {
    let descriptor = layouts
        .collection(semantic)
        .and_then(|collection| collection.list_descriptor())
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    heap.list_from_elements(descriptor, &[]).map(TvmRef::erase)
}

/// Rebuilds one aggregate after replacing a field with a checked native word.
fn replace_aggregate_field(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    semantic: SemanticTypeId,
    field: usize,
    aggregate: i64,
    replacement: i64,
) -> Result<TvmRef<()>, ManagedMemoryError> {
    let reference = reference_word(aggregate)?;
    let descriptor = layouts
        .layout_for_reference(heap, semantic, reference)
        .map_err(|_| ManagedMemoryError::ManagedTypeMismatch)?;
    let mut values = aggregate_fields(heap, descriptor, reference)?;
    let field_type = descriptor
        .fields()
        .get(field)
        .ok_or(ManagedMemoryError::InvalidAggregateField)?
        .field_type();
    values[field] = field_value(heap, layouts, replacement, field_type)?;
    heap.allocate_aggregate_ref(descriptor, &values)
        .map(TvmRef::erase)
}

/// Persistently appends one pair into an aggregate-owned list and rebuilds the owner.
pub(super) struct AggregateListTarget {
    pub(super) aggregate_semantic: SemanticTypeId,
    pub(super) list_semantic: SemanticTypeId,
    pub(super) pair_semantic: SemanticTypeId,
    pub(super) field: usize,
    pub(super) aggregate: i64,
}

fn append_pair_to_aggregate_list(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    target: AggregateListTarget,
    first: i64,
    second: i64,
) -> Result<TvmRef<()>, ManagedMemoryError> {
    let AggregateListTarget {
        aggregate_semantic,
        list_semantic,
        pair_semantic,
        field,
        aggregate,
    } = target;
    let aggregate = reference_word(aggregate)?;
    let aggregate_layout = layouts
        .layout_for_reference(heap, aggregate_semantic, aggregate)
        .map_err(|_| ManagedMemoryError::ManagedTypeMismatch)?;
    let mut aggregate_values = aggregate_fields(heap, aggregate_layout, aggregate)?;
    let list = match aggregate_values.get(field).copied() {
        Some(ManagedFieldValue::Reference(reference)) => reference.cast::<ManagedList>(),
        _ => return Err(ManagedMemoryError::InvalidAggregateField),
    };
    let list_descriptor = layouts
        .collection(list_semantic)
        .and_then(|collection| collection.list_descriptor())
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    let pair_layout = unique_layout(layouts, pair_semantic, 2)?;
    let pair_values = pair_layout
        .fields()
        .iter()
        .zip([first, second])
        .map(|(descriptor, word)| field_value(heap, layouts, word, descriptor.field_type()))
        .collect::<Result<Vec<_>, _>>()?;
    let pair = heap.allocate_aggregate_ref(pair_layout, &pair_values)?;
    let list = heap.list_append(
        list_descriptor,
        list,
        ManagedFieldValue::Reference(pair.erase()),
    )?;
    aggregate_values[field] = ManagedFieldValue::Reference(list.erase());
    heap.allocate_aggregate_ref(aggregate_layout, &aggregate_values)
        .map(TvmRef::erase)
}

/// Persistently appends one checked value into an aggregate-owned list.
fn append_value_to_aggregate_list(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    aggregate_semantic: SemanticTypeId,
    list_semantic: SemanticTypeId,
    field: usize,
    aggregate: i64,
    value: i64,
) -> Result<TvmRef<()>, ManagedMemoryError> {
    let aggregate = reference_word(aggregate)?;
    let aggregate_layout = layouts
        .layout_for_reference(heap, aggregate_semantic, aggregate)
        .map_err(|_| ManagedMemoryError::ManagedTypeMismatch)?;
    let mut aggregate_values = aggregate_fields(heap, aggregate_layout, aggregate)?;
    let list = match aggregate_values.get(field).copied() {
        Some(ManagedFieldValue::Reference(reference)) => reference.cast::<ManagedList>(),
        _ => return Err(ManagedMemoryError::InvalidAggregateField),
    };
    let list_descriptor = layouts
        .collection(list_semantic)
        .and_then(|collection| collection.list_descriptor())
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    let value = field_value(heap, layouts, value, list_descriptor.element_type())?;
    let list = heap.list_append(list_descriptor, list, value)?;
    aggregate_values[field] = ManagedFieldValue::Reference(list.erase());
    heap.allocate_aggregate_ref(aggregate_layout, &aggregate_values)
        .map(TvmRef::erase)
}

/// Reads every field before a persistent aggregate rebuild begins allocating.
pub(super) fn aggregate_fields(
    heap: &ActorHeap,
    descriptor: &ManagedAggregateDescriptor,
    reference: TvmRef<()>,
) -> Result<Vec<ManagedFieldValue>, ManagedMemoryError> {
    let view = heap.read_aggregate(reference.cast::<ManagedAggregate>(), descriptor)?;
    (0..descriptor.fields().len())
        .map(|index| view.field(index))
        .collect()
}

/// Selects the sole admitted fixed-arity layout for one helper aggregate.
pub(super) fn unique_layout(
    layouts: &ManagedLayoutRegistry,
    semantic: SemanticTypeId,
    arity: usize,
) -> Result<&ManagedAggregateDescriptor, ManagedMemoryError> {
    let mut matching = layouts
        .layouts(semantic)
        .iter()
        .filter(|layout| layout.fields().len() == arity);
    let layout = matching
        .next()
        .map(Arc::as_ref)
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)?;
    if matching.next().is_some() {
        return Err(ManagedMemoryError::ManagedTypeMismatch);
    }
    Ok(layout)
}

/// Converts one native word into the exact managed field category requested.
fn field_value(
    heap: &mut ActorHeap,
    layouts: &ManagedLayoutRegistry,
    word: i64,
    field_type: super::ManagedFieldType,
) -> Result<ManagedFieldValue, ManagedMemoryError> {
    match field_type {
        super::ManagedFieldType::Unit if word == 0 => Ok(ManagedFieldValue::Unit),
        super::ManagedFieldType::Int => Ok(ManagedFieldValue::Int(word)),
        super::ManagedFieldType::Bool => match word {
            0 => Ok(ManagedFieldValue::Bool(false)),
            1 => Ok(ManagedFieldValue::Bool(true)),
            _ => Err(ManagedMemoryError::InvalidManagedScalar),
        },
        super::ManagedFieldType::Reference(semantic) => {
            if is_immediate_union_word(word) {
                let variant = immediate_variant(layouts, semantic, word)?;
                return heap
                    .allocate_aggregate_ref(variant, &[])
                    .map(TvmRef::erase)
                    .map(ManagedFieldValue::Reference);
            }
            reference_word(word).map(ManagedFieldValue::Reference)
        }
        super::ManagedFieldType::Float => {
            let value = f64::from_bits(u64::from_ne_bytes(word.to_ne_bytes()));
            value
                .is_finite()
                .then_some(ManagedFieldValue::Float(value))
                .ok_or(ManagedMemoryError::InvalidManagedScalar)
        }
        super::ManagedFieldType::Atom => u32::try_from(word)
            .map(super::AtomIndex::from_runtime)
            .map(ManagedFieldValue::Atom)
            .map_err(|_| ManagedMemoryError::InvalidManagedScalar),
        _ => Err(ManagedMemoryError::InvalidAggregateField),
    }
}

/// Selects the exact admitted option variant used by one lookup result.
fn option_layout<'a>(
    layouts: &'a ManagedLayoutRegistry,
    semantic: SemanticTypeId,
    variant: &str,
    arity: usize,
) -> Result<&'a ManagedAggregateDescriptor, ManagedMemoryError> {
    layouts
        .layouts(semantic)
        .iter()
        .find(|layout| layout.variant_name() == Some(variant) && layout.fields().len() == arity)
        .map(Arc::as_ref)
        .ok_or(ManagedMemoryError::ManagedTypeMismatch)
}

/// Decodes one nonzero native reference word.
fn reference_word(word: i64) -> Result<TvmRef<()>, ManagedMemoryError> {
    usize::try_from(u64::from_ne_bytes(word.to_ne_bytes()))
        .ok()
        .and_then(NonZeroUsize::new)
        .map(TvmRef::from_encoded)
        .ok_or(ManagedMemoryError::InvalidAggregateField)
}

#[cfg(test)]
#[path = "operation_abi_test.rs"]
#[cfg(test)]
mod operation_abi_test;

#[cfg(test)]
#[path = "operation_abi/retired_json_test.rs"]
mod retired_json_test;
