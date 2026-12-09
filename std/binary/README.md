# std.binary

`std.binary` owns explicit descriptor types and checked protocol codecs for
binary and bitstring processing.

## Modules

- `std.binary.Binary`: segment descriptors such as `UInt[16]`,
  `IntBits[32]`, `Bytes[4]`, `Bits[3]`, and `Rest`, plus typed binary
  decode/construct errors, explicit `CountedLength` dependencies, and protocol
  shape metadata, and `BinaryCodec[T]` for explicit typed wire contracts.

## Current Scope

The library provides descriptor-directed protocol encoding and decoding.
The compiler also supports source-level binary patterns and construction through
`Binary[big]` and `Binary[little]`, including reusable `shape` patterns. Their
width descriptors are fixed; runtime lengths are handled by the explicit
protocol descriptors below or checked byte and bit slicing.

`decode_exact`, `decode_prefix`, and `construct` execute an explicit
`BinaryCodec[T]`. Their value type is independent of the wire representation:

| Operation | Input | Success |
| --- | --- | --- |
| `decode_exact(codec, bits)` | `BinaryCodec[T]`, `BitString` | `T`, after consuming all logical bits |
| `decode_prefix(codec, bits)` | `BinaryCodec[T]`, `BitString` | `{T, BitString}`, preserving the exact suffix |
| `construct(codec, value)` | `BinaryCodec[T]`, `T` | `BitString`, with no implicit byte padding |

Exact decoding rejects any suffix with `TrailingPayload`. Both decoding modes
propagate truncation, width, alignment, and explicit mapping errors as typed
`Result` failures. `InvalidValue` is available for user-domain validation.
`UnsupportedRuntime` and `UnsupportedTarget` remain error variants for custom
codec implementations with unavailable execution capabilities; the built-in
operations are executable.

The former descriptor receiver and same-input/output `T` signatures were
placeholders. Callers now select a typed codec explicitly. `make_uint`,
`make_int_bits`, `make_byte_span`, `make_bit_span`, and `make_rest` still describe
fields inside a `ProtocolShape`; the corresponding standalone factories are
`uint_codec`, `int_bits_codec`, `bytes_codec`, `bits_codec`, and `rest_codec`.
Integer codec factories require an explicit endian policy. Byte and bit codec
factories allow zero lengths; integer widths remain `1..63`.

Wire operations use `BitString` so partial-byte protocols retain their exact
logical lengths. Convert a byte frame explicitly with
`BitString.from_bytes(bytes, Bytes.length(bytes) * 8)`. Convert encoded bits to
bytes only after checking `is_byte_aligned()`.

Protocol shape metadata is executable today. `decode_fixed_header` validates a
shape and returns its encoded fixed header plus remaining VM-owned body bytes.
`ProtocolShapeSet` validates reusable direct layouts and exact aliases before
lookup. Aliases target direct shapes only; alias chains, missing targets,
duplicate names, and prefix-based matches are rejected deterministically.
`protocol_shape_set_decode`, `protocol_shape_set_encode_exact`, and
`protocol_shape_set_encode_prefix` resolve the selected direct or alias name
and delegate to the same checked descriptor codecs used without a registry.
`decode_prefixed_body` decodes signed and unsigned integer fields under the
shape's endian policy, slices fixed or counted byte fields, returns exact-length
VM-owned `BitString` values for raw `Bits` fields, and preserves the terminal body.
`encode_exact` validates and packs all fixed and counted fields plus a declared
terminal body. `encode_prefix` uses the same checked packing but emits only the
fixed header before the first counted or `Rest` field. Integer fields support
signed/unsigned big/little-endian widths through 63 bits; fixed byte fields
preserve immutable VM byte values. Raw `Bits`
fields accept exact-width `BitString` values of arbitrary length, pack adjacent
partial-byte fields without padding, and require the complete encoded result to
end on a byte boundary.

`split_header_body` validates an explicit byte boundary.
`split_protocol_header` calculates that boundary from fixed `UInt`, `IntBits`,
`Bits`, and `Bytes` descriptors, stops before the first counted or terminal
`Rest` field, and rejects non-byte-aligned or truncated frames with typed errors.

## Explicit counted segments

Declare the dependency and resource bound using `CountedLength(source, maximum)`:

```terlan
import std.binary.Binary.{BigEndian, CountedLength, ProtocolShape, make_counted_bytes, make_uint, protocol_field, protocol_shape}.
import std.collections.List.

pub frame_shape(): ProtocolShape ->
    protocol_shape(
        "frame",
        BigEndian,
        List(
            protocol_field("length", make_uint(16)),
            protocol_field("payload", make_counted_bytes(CountedLength("length", 4_096))),
            protocol_field("trailer", make_uint(8)),
        ),
        false,
    ).
```

For wire bytes `[0, 2, 170, 187, 7, 99]`, `decode_prefixed_body` returns
`length = 2`, `payload = [170, 187]`, `trailer = 7`, and the unconsumed suffix
`[99]`. A counted segment consumes exactly its declared length, so another
structured field or counted segment may follow it. A terminal `Rest` keeps its
existing suffix behavior. Without `Rest`, `encode_exact` encodes the declared
fields; callers retain the separately returned suffix when parsing a stream.

`make_counted_bits` uses the same contract with lengths measured in bits and
permits unaligned bit fields. Byte segments require a byte-aligned start; the
completed protocol frame and returned suffix must also be byte-aligned.

Shape validation requires each count source to be a preceding signed or unsigned
integer field in the same shape. Missing, forward, self, and non-integer
references return `UnknownDescriptor`. Counts can be zero, including with a
zero maximum. Negative counts, negative bounds, counts above the bound, or
unrepresentable byte-to-bit bounds return `InvalidWidth`. Truncated fields
return `TruncatedPayload`, and invalid byte boundaries return `InvalidAlignment`.
Bounds and ranges are checked before slicing or packing.

Encoding requires the caller to supply both the integer count and the byte or
bit value. Their lengths must agree exactly and satisfy the bound; the encoder
does not infer or rewrite the count. The dependency is explicit metadata, with
no automatic field discovery or generated user-type implementations.

## Explicit typed composition

`pair_codec(first, second)` combines two codecs in wire order and returns a
codec for `{A, B}`. `mapped_codec(wire, decode, encode)` uses caller-supplied
checked mappings to connect that representation to a user-defined type:

```terlan
import std.binary.Binary.{BigEndian, BinaryCodec, BinaryConstructError, BinaryDecodeError, int_bits_codec, mapped_codec, pair_codec, uint_codec}.
import std.core.Result.{Ok, Result}.

pub struct Reading {
    id: Int,
    value: Int,
}.

pub reading_from_wire(wire: {Int, Int}): Result[Reading, BinaryDecodeError] ->
    case wire {
        {id, value} -> Ok(Reading {id: id, value: value})
    }.

pub reading_to_wire(reading: Reading): Result[{Int, Int}, BinaryConstructError] ->
    Ok({reading.id, reading.value}).

pub reading_codec(): BinaryCodec[Reading] ->
    mapped_codec(
        pair_codec(uint_codec(8, BigEndian), int_bits_codec(16, BigEndian)),
        reading_from_wire,
        reading_to_wire,
    ).
```

A codec can also be constructed directly with
`BinaryCodec(decoder, encoder)`. Both functions are explicit, typed operations;
there is no field discovery, automatic implementation, or implicit conversion
from a descriptor or record.

`dependent_codec(first, next)` selects the second codec from the decoded first
value. Construction uses the same explicit first value, so count/data
mismatches are rejected rather than repaired. For example,
`dependent_codec(uint_codec(16, BigEndian), (count: Int) -> bounded_bytes_codec(count, 4_096))`
represents `{Int, Bytes}` with an explicit length prefix and maximum body size.

`repeated_codec(item, count, maximum)` supports counted lists of typed records.
It checks the count and maximum before traversal and validates the list length
on construction. A zero count preserves the entire input as the suffix.
Nested and repeated codecs compose through the same typed operations.

`protocol_codec(shape)` wraps an existing checked `ProtocolShape` as
`BinaryCodec[DecodedProtocol]`, ready for explicit `mapped_codec` conversion.
It requires byte-aligned input. Without terminal `Rest`, the unconsumed bytes
are returned as the codec suffix and the decoded value has an empty body;
construction rejects a nonempty undeclared body with `InvalidValue`. With
terminal `Rest`, the complete body belongs to the decoded value and is consumed.

## Checks

- `make binary-descriptor-check`: runs the descriptor std tests.
- `make binary-error-taxonomy-check`: runs the typed binary error surface tests.
- `make binary-protocol-helper-check`: runs protocol shape and staged helper
  tests.
- `make binary-protocol-benchmark-check`: executes correctness-checked fixed
  header and composed variable-body workloads and writes the explicitly scoped
  end-to-end benchmark report.
- `terlc test std/binary`: runs the descriptor, counted segment, and property
  suites, including malformed references, bounds, truncation, endian handling,
  zero lengths, and fields after counted segments.
- `make binary-bitstring-processing-check`: umbrella gate for descriptors,
  syntax, error taxonomy, protocol helpers, benchmarks, and TCP framing.
