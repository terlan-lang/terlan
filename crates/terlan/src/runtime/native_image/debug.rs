//! Canonical source identities embedded in admitted TVM native images.

use super::{image_cause, image_error, ImageResult};
use object::{BinaryFormat, Object, ObjectSection};
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 8] = b"TVMDBG06";
const COFF_DEBUG_SECTION: &str = ".tdbg$D";
const PE_DEBUG_SECTION: &str = ".tdbg";

/// Derives the content-stable identity shared by native and manifest coverage.
pub(crate) fn tvm_coverage_callable_id(module: &str, function: &str, arity: usize) -> u64 {
    let mut digest = Sha256::new();
    digest.update(b"terlan-coverage-callable-v1\0");
    for component in [module.as_bytes(), function.as_bytes()] {
        digest.update((component.len() as u64).to_le_bytes());
        digest.update(component);
    }
    digest.update((arity as u64).to_le_bytes());
    let bytes = digest.finalize();
    u64::from_le_bytes(
        bytes[..8]
            .try_into()
            .expect("SHA-256 prefix is eight bytes"),
    )
}

/// Returns the canonical digest used to bind debug records to compiler input.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn tvm_debug_source_sha256(source: &[u8]) -> String {
    Sha256::digest(source)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One compiler source identity carried by a native function.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TvmNativeDebugRecord {
    /// Stable callable identity emitted at every native function entry.
    pub(crate) callable_id: u64,
    /// Source file used to compile the function.
    pub(crate) source_file: String,
    /// Fully qualified Terlan module name.
    pub(crate) module: String,
    /// Terlan function name.
    pub(crate) function: String,
    /// Number of function parameters.
    pub(crate) arity: usize,
    /// Inclusive UTF-8 byte offset where the declaration starts.
    pub(crate) span_start: usize,
    /// Exclusive UTF-8 byte offset where the declaration ends.
    pub(crate) span_end: usize,
    /// SHA-256 digest of the exact compiler input used by this record.
    pub(crate) source_sha256: String,
    /// Whether the record names direct source or a generated/template owner.
    pub(crate) source_origin: String,
    /// Compiler-generated continuation identities owned by this source declaration.
    pub(crate) continuation_ids: Vec<u64>,
    /// Exact source expressions retained for generated VM resume entries.
    pub(crate) continuation_spans: Vec<TvmNativeDebugContinuationRecord>,
    /// Checked CoreIR schema that produced the function.
    pub(crate) core_schema: String,
    /// Compiler proof-readiness classification for the function module.
    pub(crate) proof_readiness: String,
}

/// One generated VM continuation mapped to its exact source expression.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TvmNativeDebugContinuationRecord {
    pub(crate) id: u64,
    pub(crate) span_start: usize,
    pub(crate) span_end: usize,
    /// Source-level continuation captures in native value order.
    pub(crate) local_names: Vec<String>,
}

/// Encodes ordered native source records into the canonical debug section.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn encode_tvm_native_debug(records: &[TvmNativeDebugRecord]) -> ImageResult<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    push_u32(&mut bytes, records.len())?;
    for record in records {
        push_u64_value(&mut bytes, record.callable_id);
        push_string(&mut bytes, &record.source_file)?;
        push_string(&mut bytes, &record.module)?;
        push_string(&mut bytes, &record.function)?;
        push_u32(&mut bytes, record.arity)?;
        push_u64(&mut bytes, record.span_start)?;
        push_u64(&mut bytes, record.span_end)?;
        push_string(&mut bytes, &record.source_sha256)?;
        push_string(&mut bytes, &record.source_origin)?;
        push_u32(&mut bytes, record.continuation_ids.len())?;
        for continuation_id in &record.continuation_ids {
            push_u64_value(&mut bytes, *continuation_id);
        }
        push_u32(&mut bytes, record.continuation_spans.len())?;
        for continuation in &record.continuation_spans {
            push_u64_value(&mut bytes, continuation.id);
            push_u64(&mut bytes, continuation.span_start)?;
            push_u64(&mut bytes, continuation.span_end)?;
            push_u32(&mut bytes, continuation.local_names.len())?;
            for name in &continuation.local_names {
                push_string(&mut bytes, name)?;
            }
        }
        push_string(&mut bytes, &record.core_schema)?;
        push_string(&mut bytes, &record.proof_readiness)?;
    }
    decode_tvm_native_debug(&bytes)?;
    Ok(bytes)
}

/// Coordinates identify an intrinsic within one declaration, independently
/// of byte positions in the source text.
pub(crate) type OperationLocations = std::collections::BTreeMap<(u64, u64), String>;
const LOCATED_MAGIC: &[u8; 8] = b"TVMDBG07";

/// Add the optional operation index ahead of the unchanged function table.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) fn with_operation_locations(
    records: Vec<u8>,
    locations: OperationLocations,
) -> ImageResult<Vec<u8>> {
    if locations.is_empty() {
        return Ok(records);
    }
    let mut bytes = LOCATED_MAGIC.to_vec();
    push_u32(&mut bytes, locations.len())?;
    for ((owner, site), text) in locations {
        push_u64_value(&mut bytes, owner);
        push_u64_value(&mut bytes, site);
        push_string(&mut bytes, &text)?;
    }
    bytes.extend_from_slice(&records[MAGIC.len()..]);
    Ok(bytes)
}

fn read_locations(input: &mut &[u8]) -> ImageResult<OperationLocations> {
    let mut locations = OperationLocations::new();
    let magic = take(input, MAGIC.len())?;
    if magic == MAGIC {
        return Ok(locations);
    }
    if magic != LOCATED_MAGIC {
        return Err(image_error(
            "tvm.debug.magic",
            "invalid native debug section",
        ));
    }
    let count = read_count(input, 20)?;
    for _ in 0..count {
        let key = (read_u64(input)?, read_u64(input)?);
        let location = read_string(input)?;
        if key.0 >= key.1
            || location.is_empty()
            || location.chars().any(char::is_control)
            || locations.insert(key, location).is_some()
        {
            return Err(image_error(
                "tvm.debug.location",
                "invalid operation location",
            ));
        }
    }
    Ok(locations)
}

/// Optional diagnostic metadata from the bytes admitted for execution.
/// A stripped image remains executable. This data never grants authority
/// to load code, resolve names or open the source paths it describes.
#[derive(Default)]
pub(crate) struct ImageLocations {
    pub(crate) operations: OperationLocations,
    // Only consulted on failure. Share the declaration across all its
    // resumes without retaining source hashes or debugger capture tables.
    continuations: Vec<(Vec<u64>, String)>,
}

impl ImageLocations {
    pub(crate) fn from_image(image: &[u8]) -> Self {
        let Ok(mut section) = debug_section(image) else {
            return Self::default();
        };
        let Ok(operations) = read_locations(&mut section) else {
            return Self::default();
        };
        let continuations = read_records(section)
            .unwrap_or_default()
            .into_iter()
            .filter(|record| !record.continuation_ids.is_empty())
            .filter_map(|record| {
                let owner = record.source_origin.strip_prefix("generated:").map_or_else(
                    || format!("{}.{}/{}", record.module, record.function, record.arity),
                    str::to_owned,
                );
                let text = format!(
                    "{owner} ({} bytes {}..{})",
                    record.source_file, record.span_start, record.span_end
                );
                (!text.chars().any(char::is_control)).then_some((record.continuation_ids, text))
            })
            .collect();
        Self {
            operations,
            continuations,
        }
    }

    pub(crate) fn continuation(&self, id: u64) -> Option<&str> {
        self.continuations
            .iter()
            .find_map(|(ids, location)| ids.contains(&id).then_some(location.as_str()))
    }
}

/// Decodes and validates one canonical native debug section.
pub(crate) fn decode_tvm_native_debug(bytes: &[u8]) -> ImageResult<Vec<TvmNativeDebugRecord>> {
    let mut input = bytes;
    read_locations(&mut input)?;
    read_records(input)
}

fn read_records(mut input: &[u8]) -> ImageResult<Vec<TvmNativeDebugRecord>> {
    // Each record has three u64 fields, arity, seven string lengths and
    // two continuation counts. Each continuation has three u64s and a count.
    const MIN_RECORD_BYTES: usize = 3 * 8 + (1 + 7 + 2) * 4;
    const MIN_CONTINUATION_BYTES: usize = 3 * 8 + 4;
    let count = read_count(&mut input, MIN_RECORD_BYTES)?;
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        records.push(TvmNativeDebugRecord {
            callable_id: read_u64(&mut input)?,
            source_file: read_string(&mut input)?,
            module: read_string(&mut input)?,
            function: read_string(&mut input)?,
            arity: read_u32(&mut input)? as usize,
            span_start: read_u64(&mut input)? as usize,
            span_end: read_u64(&mut input)? as usize,
            source_sha256: read_string(&mut input)?,
            source_origin: read_string(&mut input)?,
            continuation_ids: {
                let count = read_count(&mut input, 8)?;
                (0..count)
                    .map(|_| read_u64(&mut input))
                    .collect::<Result<Vec<_>, _>>()?
            },
            continuation_spans: {
                let count = read_count(&mut input, MIN_CONTINUATION_BYTES)?;
                (0..count)
                    .map(|_| {
                        Ok(TvmNativeDebugContinuationRecord {
                            id: read_u64(&mut input)?,
                            span_start: read_u64(&mut input)? as usize,
                            span_end: read_u64(&mut input)? as usize,
                            local_names: {
                                let count = read_count(&mut input, 4)?;
                                (0..count)
                                    .map(|_| read_string(&mut input))
                                    .collect::<Result<Vec<_>, _>>()?
                            },
                        })
                    })
                    .collect::<ImageResult<Vec<_>>>()?
            },
            core_schema: read_string(&mut input)?,
            proof_readiness: read_string(&mut input)?,
        });
    }
    if !input.is_empty() {
        return Err(image_error(
            "tvm.debug.trailing",
            "trailing native debug bytes",
        ));
    }
    Ok(records)
}

/// Extracts and decodes the unique native debug section from an executable image.
pub(crate) fn inspect_tvm_native_debug(
    image_bytes: &[u8],
) -> ImageResult<Vec<TvmNativeDebugRecord>> {
    decode_tvm_native_debug(debug_section(image_bytes)?)
}

fn debug_section(image_bytes: &[u8]) -> ImageResult<&[u8]> {
    let image = object::File::parse(image_bytes)
        .map_err(|error| image_cause("tvm.debug.native_format", error))?;
    let section_name = match image.format() {
        BinaryFormat::Elf => ".debug_terlan",
        BinaryFormat::MachO => "__terlan",
        BinaryFormat::Coff => COFF_DEBUG_SECTION,
        BinaryFormat::Pe => PE_DEBUG_SECTION,
        format => {
            return Err(image_error(
                "tvm.debug.native_format",
                format_args!("unsupported native format {format:?}"),
            ));
        }
    };
    let sections = image
        .sections()
        .filter_map(|section| {
            section
                .name()
                .ok()
                .filter(|name| *name == section_name)
                .map(|_| section)
        })
        .collect::<Vec<_>>();
    let [section] = sections.as_slice() else {
        return Err(image_error(
            "tvm.debug.section",
            format_args!("expected exactly one `{section_name}` section"),
        ));
    };
    let bytes = section
        .data()
        .map_err(|error| image_cause("tvm.debug.section", error))?;
    Ok(bytes)
}

/// Appends one length-prefixed UTF-8 field.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn push_string(output: &mut Vec<u8>, value: &str) -> ImageResult<()> {
    push_u32(output, value.len())?;
    output.extend_from_slice(value.as_bytes());
    Ok(())
}

/// Appends one checked little-endian `u32` value.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn push_u32(output: &mut Vec<u8>, value: usize) -> ImageResult<()> {
    let value = u32::try_from(value).map_err(|error| {
        image_error("tvm.debug.size", "native debug value exceeds u32").with_source(error)
    })?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Appends one checked little-endian `u64` value.
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn push_u64(output: &mut Vec<u8>, value: usize) -> ImageResult<()> {
    let value = u64::try_from(value).map_err(|error| {
        image_error("tvm.debug.size", "native debug value exceeds u64").with_source(error)
    })?;
    output.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn push_u64_value(output: &mut Vec<u8>, value: u64) {
    output.extend_from_slice(&value.to_le_bytes());
}

/// Rejects impossible table sizes before reserving storage for decoded rows.
fn read_count(input: &mut &[u8], minimum_width: usize) -> ImageResult<usize> {
    let count = read_u32(input)? as usize;
    if count > input.len() / minimum_width {
        return Err(image_error(
            "tvm.debug.truncated",
            "truncated native debug section",
        ));
    }
    Ok(count)
}

/// Reads one length-prefixed UTF-8 field.
fn read_string(input: &mut &[u8]) -> ImageResult<String> {
    let length = read_u32(input)? as usize;
    std::str::from_utf8(take(input, length)?)
        .map(str::to_owned)
        .map_err(|error| {
            image_error("tvm.debug.utf8", "invalid native debug string").with_source(error)
        })
}

/// Reads one little-endian `u32` value.
fn read_u32(input: &mut &[u8]) -> ImageResult<u32> {
    Ok(u32::from_le_bytes(
        take(input, 4)?.try_into().expect("exact u32 bytes"),
    ))
}

/// Reads one little-endian `u64` value.
fn read_u64(input: &mut &[u8]) -> ImageResult<u64> {
    Ok(u64::from_le_bytes(
        take(input, 8)?.try_into().expect("exact u64 bytes"),
    ))
}

/// Removes an exact prefix from the remaining section bytes.
fn take<'a>(input: &mut &'a [u8], count: usize) -> ImageResult<&'a [u8]> {
    if input.len() < count {
        return Err(image_error(
            "tvm.debug.truncated",
            "truncated native debug section",
        ));
    }
    let (value, remaining) = input.split_at(count);
    *input = remaining;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_locations_are_optional_and_bounded_by_the_section() {
        let plain = encode_tvm_native_debug(&[]).unwrap();
        let mut section = plain.as_slice();
        assert!(read_locations(&mut section).unwrap().is_empty());
        let locations = OperationLocations::from([((3, 5), "example.Scan:2:9".into())]);
        let encoded = with_operation_locations(plain, locations.clone()).unwrap();
        let mut section = encoded.as_slice();
        assert_eq!(read_locations(&mut section).unwrap(), locations);
        assert!(decode_tvm_native_debug(&encoded).unwrap().is_empty());
        for len in 0..encoded.len() {
            assert!(decode_tvm_native_debug(&encoded[..len]).is_err());
        }
        let mut oversized = encoded;
        oversized[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            decode_tvm_native_debug(&oversized).unwrap_err().code(),
            "tvm.debug.truncated"
        );
    }

    #[test]
    fn debug_table_sizes_are_bounded_by_available_records() {
        let mut bytes = encode_tvm_native_debug(&[]).unwrap();
        bytes[MAGIC.len()..].copy_from_slice(&u32::MAX.to_le_bytes());
        let error = decode_tvm_native_debug(&bytes).unwrap_err();
        assert_eq!(error.code(), "tvm.debug.truncated");

        // A zero-initialized row with no strings or continuations is legal.
        bytes[MAGIC.len()..].copy_from_slice(&1u32.to_le_bytes());
        let row = bytes.len();
        bytes.resize(row + 64, 0);
        let decoded = decode_tvm_native_debug(&bytes).unwrap();
        assert_eq!(encode_tvm_native_debug(&decoded).unwrap(), bytes);
        for offset in [row + 48, row + 52] {
            let mut malformed = bytes.clone();
            malformed[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert_eq!(
                decode_tvm_native_debug(&malformed).unwrap_err().code(),
                "tvm.debug.truncated"
            );
        }
    }
}
