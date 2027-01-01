use super::{CoreExpr, CoreType};
use crate::terlan_syntax::span::Span;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Backend-neutral effect labels for a Core expression.
///
/// Inputs: effect names discovered during lowering. Output: effect set.
/// Transformation: stores effects as labels for deterministic validation and
/// target capability checks.
pub struct CoreEffectSet {
    pub effects: Vec<String>,
}

impl CoreEffectSet {
    /// Renders a Core effect set as deterministic contract text.
    ///
    /// Inputs:
    /// - `self`: effect labels attached to a Core expression.
    ///
    /// Output:
    /// - Stable `Effects(...)` text for CoreIR contract snapshots.
    ///
    /// Transformation:
    /// - Sorts effect labels so semantically identical effect sets produce the
    ///   same contract text regardless of construction order.
    pub(crate) fn contract_text(&self) -> String {
        let mut effects = self.effects.clone();
        effects.sort();
        format!("Effects({})", effects.join(","))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
/// Compiler-owned primitive intrinsic identity.
///
/// Inputs: resolved intrinsic operation. Output: closed primitive enum.
/// Transformation: replaces target module calls with backend-neutral intrinsic
/// identities.
pub enum CorePrimitiveIntrinsic {
    TypeOf,
    IsType,
    MemoryLayoutSize,
    MemoryLayoutAlignment,
    MemoryLayoutStorage,
    BoolToString,
    BoolFromString,
    AtomToString,
    ValueToString,
    IntToString,
    IntFromString,
    IntToStringBase,
    IntFromStringBase,
    IntCheckedMulDiv,
    IntCheckedMulDivRound,
    FloatToString,
    FloatFromString,
    FloatToIntExact,
    FloatFloor,
    FloatCeil,
    FloatLog,
    FloatAtan,
    FloatSqrt,
    FloatRound,
    FloatTrunc,
    FloatExp,
    FloatLog2,
    FloatLog10,
    FloatCbrt,
    FloatSin,
    FloatCos,
    FloatTan,
    FloatAsin,
    FloatAcos,
    FloatSinh,
    FloatCosh,
    FloatTanh,
    FloatAsinh,
    FloatAcosh,
    FloatAtanh,
    FloatExp2,
    FloatExpm1,
    FloatLog1p,
    FloatPow,
    FloatAtan2,
    FloatHypot,
    /// Language-level string ordering, independent of any library method.
    StringCompare,
    StringConcat,
    StringContains,
    StringStartsWith,
    StringEndsWith,
    StringLength,
    StringByteSize,
    StringLowercase,
    StringUppercase,
    StringReverse,
    StringCharacters,
    StringCodepoints,
    StringUtf8ByteAt,
    StringUtf8FindAnyByte,
    StringUtf8Slice,
    StringTrim,
    StringTrimStart,
    StringTrimEnd,
    StringReplace,
    StringSplit,
    StringSplitOnce,
    ListNew,
    ListIsEmpty,
    ListLength,
    ListGet,
    ListFirst,
    ListRest,
    ListConcat,
    ListIterator,
    ListPush,
    IteratorNext,
    MapNew,
    MapFromEntries,
    MapIsEmpty,
    MapSize,
    MapGet,
    MapTake,
    MapContainsKey,
    MapIterator,
    MapPut,
    MapRemove,
    SetNew,
    SetFromList,
    SetIsEmpty,
    SetSize,
    SetContains,
    SetIterator,
    SetAdd,
    SetRemove,
    TaskDone,
    TaskFailed,
    TaskResult,
    VmEffectRun,
    VmDebuggerBreak,
    VmProcessYield,
    VmProcessSendInt,
    VmProcessReceiveInt,
    VmProcessSendString,
    VmProcessReceiveString,
    VmProcessSendBytes,
    VmProcessReceiveBytes,
    VmProcessSleep,
    VmProcessFail,
    VmBytesFromUtf8,
    VmBytesUtf8Prefix,
    VmBytesFromList,
    VmBytesToList,
    VmBytesLength,
    VmBytesStartsWith,
    VmBytesContains,
    VmBytesFirstNonAsciiWhitespace,
    VmBytesConcat,
    VmBytesSlice,
    VmBytesReadUintBe,
    VmBytesReadIntBe,
    VmBytesReadUintLe,
    VmBytesReadIntLe,
    VmBitStringFromBytes,
    VmBitStringFromAllBytes,
    VmBitStringFromExactBytes,
    VmBitStringRequireExactBits,
    VmBitStringFromUintBe,
    VmBitStringFromIntBe,
    VmBitStringFromUintLe,
    VmBitStringFromIntLe,
    VmBitStringUtf8Scalar,
    VmBitStringToUtf8Scalar,
    VmBitStringUtf16BeScalar,
    VmBitStringUtf16LeScalar,
    VmBitStringToUtf16BeScalar,
    VmBitStringToUtf16LeScalar,
    VmBitStringUtf32BeScalar,
    VmBitStringUtf32LeScalar,
    VmBitStringToUtf32BeScalar,
    VmBitStringToUtf32LeScalar,
    VmBitStringBitLength,
    VmBitStringByteLength,
    VmBitStringIsByteAligned,
    VmBitStringSlice,
    VmBitStringConcat,
    VmBitStringToBytes,
    VmBitStringToUintBe,
    VmBitStringToIntBe,
    VmBitStringToUintLe,
    VmBitStringToIntLe,
    VmTcpLocalPort,
    VmTcpListen,
    VmTcpListenWithBacklog,
    VmTcpAccept,
    VmTcpConnect,
    VmTcpSend,
    VmTcpReceive,
    VmTcpClose,
    VmTcpCloseListener,
}

impl CorePrimitiveIntrinsic {
    /// Byte-indexed string operations can fail inside a synchronous native
    /// expression, independently of any preceding suspension.
    pub(crate) fn uses_string_byte_offset(&self) -> bool {
        matches!(
            self,
            Self::StringUtf8Slice | Self::StringUtf8ByteAt | Self::StringUtf8FindAnyByte
        )
    }

    /// Persistent collection commands return the replacement for the lexical
    /// receiver. Resource operations such as close consume a handle and return
    /// their ordinary result instead.
    pub(crate) fn requires_receiver_writeback(&self) -> bool {
        matches!(
            self,
            Self::ListPush | Self::MapPut | Self::MapRemove | Self::SetAdd | Self::SetRemove
        )
    }

    /// Returns the stable registry key for a primitive intrinsic.
    ///
    /// Inputs:
    /// - `self`: compiler-owned primitive intrinsic identity.
    ///
    /// Output:
    /// - Stable `core.<primitive>.<operation>` key from the CoreIR primitive
    ///   intrinsic registry.
    ///
    /// Transformation:
    /// - Maps the closed Rust enum variant to the backend-neutral serialized
    ///   intrinsic key used by contract text and backend lowering.
    pub fn registry_key(&self) -> &'static str {
        match self {
            Self::TypeOf => "core.type.type_of",
            Self::IsType => "core.type.is_type",
            Self::MemoryLayoutSize => "core.memory.layout.size",
            Self::MemoryLayoutAlignment => "core.memory.layout.alignment",
            Self::MemoryLayoutStorage => "core.memory.layout.storage",
            Self::BoolToString => "core.bool.to_string",
            Self::BoolFromString => "core.bool.from_string",
            Self::AtomToString => "core.atom.to_string",
            Self::ValueToString => "core.value.to_string",
            Self::IntToString => "core.int.to_string",
            Self::IntFromString => "core.int.from_string",
            Self::IntToStringBase => "core.int.to_string_base",
            Self::IntFromStringBase => "core.int.from_string_base",
            Self::IntCheckedMulDiv => "core.int.checked_mul_div",
            Self::IntCheckedMulDivRound => "core.int.checked_mul_div_round",
            Self::FloatToString => "core.float.to_string",
            Self::FloatFromString => "core.float.from_string",
            Self::FloatToIntExact => "core.float.to_int_exact",
            Self::FloatFloor => "core.float.floor",
            Self::FloatCeil => "core.float.ceil",
            Self::FloatLog => "core.float.log",
            Self::FloatAtan => "core.float.atan",
            Self::FloatSqrt => "core.float.sqrt",
            Self::FloatRound => "core.float.round",
            Self::FloatTrunc => "core.float.trunc",
            Self::FloatExp => "core.float.exp",
            Self::FloatLog2 => "core.float.log2",
            Self::FloatLog10 => "core.float.log10",
            Self::FloatCbrt => "core.float.cbrt",
            Self::FloatSin => "core.float.sin",
            Self::FloatCos => "core.float.cos",
            Self::FloatTan => "core.float.tan",
            Self::FloatAsin => "core.float.asin",
            Self::FloatAcos => "core.float.acos",
            Self::FloatSinh => "core.float.sinh",
            Self::FloatCosh => "core.float.cosh",
            Self::FloatTanh => "core.float.tanh",
            Self::FloatAsinh => "core.float.asinh",
            Self::FloatAcosh => "core.float.acosh",
            Self::FloatAtanh => "core.float.atanh",
            Self::FloatExp2 => "core.float.exp2",
            Self::FloatExpm1 => "core.float.expm1",
            Self::FloatLog1p => "core.float.log1p",
            Self::FloatPow => "core.float.pow",
            Self::FloatAtan2 => "core.float.atan2",
            Self::FloatHypot => "core.float.hypot",
            Self::StringCompare => "core.string.compare",
            Self::StringConcat => "core.string.concat",
            Self::StringContains => "core.string.contains",
            Self::StringStartsWith => "core.string.starts_with",
            Self::StringEndsWith => "core.string.ends_with",
            Self::StringLength => "core.string.length",
            Self::StringByteSize => "core.string.byte_size",
            Self::StringLowercase => "core.string.lowercase",
            Self::StringUppercase => "core.string.uppercase",
            Self::StringReverse => "core.string.reverse",
            Self::StringCharacters => "core.string.characters",
            Self::StringCodepoints => "core.string.codepoints",
            Self::StringUtf8ByteAt => "core.string.utf8_byte_at",
            Self::StringUtf8FindAnyByte => "core.string.utf8_find_any_byte",
            Self::StringUtf8Slice => "core.string.utf8_slice",
            Self::StringTrim => "core.string.trim",
            Self::StringTrimStart => "core.string.trim_start",
            Self::StringTrimEnd => "core.string.trim_end",
            Self::StringReplace => "core.string.replace",
            Self::StringSplit => "core.string.split",
            Self::StringSplitOnce => "core.string.split_once",
            Self::ListNew => "core.list.new",
            Self::ListIsEmpty => "core.list.is_empty",
            Self::ListLength => "core.list.length",
            Self::ListGet => "core.list.get",
            Self::ListFirst => "core.list.first",
            Self::ListRest => "core.list.rest",
            Self::ListConcat => "core.list.concat",
            Self::ListIterator => "core.list.iterator",
            Self::ListPush => "core.list.push",
            Self::IteratorNext => "core.iterator.next",
            Self::MapNew => "core.map.new",
            Self::MapFromEntries => "core.map.from_entries",
            Self::MapIsEmpty => "core.map.is_empty",
            Self::MapSize => "core.map.size",
            Self::MapGet => "core.map.get",
            Self::MapTake => "core.map.take",
            Self::MapContainsKey => "core.map.contains_key",
            Self::MapIterator => "core.map.iterator",
            Self::MapPut => "core.map.put",
            Self::MapRemove => "core.map.remove",
            Self::SetNew => "core.set.new",
            Self::SetFromList => "core.set.from_list",
            Self::SetIsEmpty => "core.set.is_empty",
            Self::SetSize => "core.set.size",
            Self::SetContains => "core.set.contains",
            Self::SetIterator => "core.set.iterator",
            Self::SetAdd => "core.set.add",
            Self::SetRemove => "core.set.remove",
            Self::TaskDone => "core.task.done",
            Self::TaskFailed => "core.task.failed",
            Self::TaskResult => "core.task.result",
            Self::VmEffectRun => "vm.effect.run",
            Self::VmDebuggerBreak => "vm.debugger.break",
            Self::VmProcessYield => "vm.process.yield_now",
            Self::VmProcessSendInt => "vm.process.send_int",
            Self::VmProcessReceiveInt => "vm.process.receive_int",
            Self::VmProcessSendString => "vm.process.send_string",
            Self::VmProcessReceiveString => "vm.process.receive_string",
            Self::VmProcessSendBytes => "vm.process.send_bytes",
            Self::VmProcessReceiveBytes => "vm.process.receive_bytes",
            Self::VmProcessSleep => "vm.process.sleep",
            Self::VmProcessFail => "vm.process.fail",
            Self::VmBytesUtf8Prefix => "vm.bytes.utf8_prefix",
            Self::VmBytesFromUtf8 => "vm.bytes.from_utf8",
            Self::VmBytesFromList => "vm.bytes.from_list",
            Self::VmBytesToList => "vm.bytes.to_list",
            Self::VmBytesLength => "vm.bytes.length",
            Self::VmBytesStartsWith => "vm.bytes.starts_with",
            Self::VmBytesContains => "vm.bytes.contains",
            Self::VmBytesFirstNonAsciiWhitespace => "vm.bytes.first_non_ascii_whitespace",
            Self::VmBytesConcat => "vm.bytes.concat",
            Self::VmBytesSlice => "vm.bytes.slice",
            Self::VmBytesReadUintBe => "vm.bytes.read_uint_be",
            Self::VmBytesReadIntBe => "vm.bytes.read_int_be",
            Self::VmBytesReadUintLe => "vm.bytes.read_uint_le",
            Self::VmBytesReadIntLe => "vm.bytes.read_int_le",
            Self::VmBitStringFromBytes => "vm.bitstring.from_bytes",
            Self::VmBitStringFromAllBytes => "vm.bitstring.from_all_bytes",
            Self::VmBitStringFromExactBytes => "vm.bitstring.from_exact_bytes",
            Self::VmBitStringRequireExactBits => "vm.bitstring.require_exact_bits",
            Self::VmBitStringFromUintBe => "vm.bitstring.from_uint_be",
            Self::VmBitStringFromIntBe => "vm.bitstring.from_int_be",
            Self::VmBitStringFromUintLe => "vm.bitstring.from_uint_le",
            Self::VmBitStringFromIntLe => "vm.bitstring.from_int_le",
            Self::VmBitStringUtf8Scalar => "vm.bitstring.utf8_scalar",
            Self::VmBitStringToUtf8Scalar => "vm.bitstring.to_utf8_scalar",
            Self::VmBitStringUtf16BeScalar => "vm.bitstring.utf16_be_scalar",
            Self::VmBitStringUtf16LeScalar => "vm.bitstring.utf16_le_scalar",
            Self::VmBitStringToUtf16BeScalar => "vm.bitstring.to_utf16_be_scalar",
            Self::VmBitStringToUtf16LeScalar => "vm.bitstring.to_utf16_le_scalar",
            Self::VmBitStringUtf32BeScalar => "vm.bitstring.utf32_be_scalar",
            Self::VmBitStringUtf32LeScalar => "vm.bitstring.utf32_le_scalar",
            Self::VmBitStringToUtf32BeScalar => "vm.bitstring.to_utf32_be_scalar",
            Self::VmBitStringToUtf32LeScalar => "vm.bitstring.to_utf32_le_scalar",
            Self::VmBitStringBitLength => "vm.bitstring.bit_length",
            Self::VmBitStringByteLength => "vm.bitstring.byte_length",
            Self::VmBitStringIsByteAligned => "vm.bitstring.is_byte_aligned",
            Self::VmBitStringSlice => "vm.bitstring.slice",
            Self::VmBitStringConcat => "vm.bitstring.concat",
            Self::VmBitStringToBytes => "vm.bitstring.to_bytes",
            Self::VmBitStringToUintBe => "vm.bitstring.to_uint_be",
            Self::VmBitStringToIntBe => "vm.bitstring.to_int_be",
            Self::VmBitStringToUintLe => "vm.bitstring.to_uint_le",
            Self::VmBitStringToIntLe => "vm.bitstring.to_int_le",
            Self::VmTcpLocalPort => "vm.tcp.local_port",
            Self::VmTcpListen => "vm.tcp.listen",
            Self::VmTcpListenWithBacklog => "vm.tcp.listen_with_backlog",
            Self::VmTcpAccept => "vm.tcp.accept",
            Self::VmTcpConnect => "vm.tcp.connect",
            Self::VmTcpSend => "vm.tcp.send",
            Self::VmTcpReceive => "vm.tcp.receive",
            Self::VmTcpClose => "vm.tcp.close",
            Self::VmTcpCloseListener => "vm.tcp.close_listener",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Closed identity for a compiler-owned operation.
pub enum CoreIntrinsicId {
    Primitive(CorePrimitiveIntrinsic),
    /// Compiler-owned checked query of an existential's concrete native type.
    ErasedValueIs(CoreType),
    /// Terminates the current VM actor with a checked, boxed error value.
    VmEffectFail,
    /// Type-directed physical layout inspection retained through specialization.
    MemoryLayoutOf(CoreType),
    /// Type-directed direct memory accounting for one value.
    MemoryShallowSize(CoreType),
    /// Type-directed transitive memory accounting for one value.
    MemoryRetainedSize(CoreType),
    /// Manifest-declared package operation executed through VM-owned
    /// capability RPC rather than linked into generated code.
    NativeOperation {
        operation: String,
        parameter_types: Vec<CoreType>,
    },
    /// Typed public process send retaining its concrete message payload type.
    VmProcessSendMessage(CoreType),
    /// Typed public process receive retaining its concrete message payload type.
    VmProcessReceiveMessage(CoreType),
    /// Typed process spawn retaining the child mailbox payload type.
    VmProcessSpawn(CoreType),
    VmProcessSpawnDetached(CoreType),
    /// Typed image-local spawn entry retaining its child mailbox payload type.
    VmProcessEntry(CoreType),
    /// Typed handle for the currently executing process.
    VmProcessCurrent(CoreType),
    /// Typed process link retaining the peer mailbox payload type.
    VmProcessLink(CoreType),
    /// Typed process unlink retaining the peer mailbox payload type.
    VmProcessUnlink(CoreType),
    /// Typed process monitor retaining the target mailbox payload type.
    VmProcessMonitor(CoreType),
    /// Typed monitor cancellation retaining the target mailbox payload type.
    VmProcessDemonitor(CoreType),
    /// Typed process cancellation retaining the target mailbox payload type.
    VmProcessCancel(CoreType),
}

impl CoreIntrinsicId {
    /// Returns the stable registry key for a Core intrinsic identity.
    ///
    /// Inputs:
    /// - `self`: closed Core intrinsic identity.
    ///
    /// Output:
    /// - Stable registry key for deterministic CoreIR contract text.
    ///
    /// Transformation:
    /// - Delegates to the namespace-specific intrinsic identity while keeping
    ///   backend-specific names out of CoreIR.
    pub(crate) fn registry_key(&self) -> String {
        match self {
            Self::Primitive(intrinsic) => intrinsic.registry_key().to_string(),
            Self::ErasedValueIs(value_type) => {
                format!("core.erased.is[{}]", value_type.contract_text())
            }
            Self::VmEffectFail => "vm.effect.fail".to_string(),
            Self::MemoryLayoutOf(value_type) => {
                format!("core.memory.layout_of[{}]", value_type.contract_text())
            }
            Self::MemoryShallowSize(value_type) => {
                format!("core.memory.shallow_size[{}]", value_type.contract_text())
            }
            Self::MemoryRetainedSize(value_type) => {
                format!("core.memory.retained_size[{}]", value_type.contract_text())
            }
            Self::NativeOperation {
                operation,
                parameter_types,
            } => format!(
                "runtime.native_package.{operation}[{}]",
                parameter_types
                    .iter()
                    .map(CoreType::contract_text)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::VmProcessSendMessage(value_type) => {
                format!("vm.process.send[{}]", value_type.contract_text())
            }
            Self::VmProcessReceiveMessage(value_type) => {
                format!("vm.process.receive[{}]", value_type.contract_text())
            }
            Self::VmProcessSpawn(value_type) => {
                format!("vm.process.spawn[{}]", value_type.contract_text())
            }
            Self::VmProcessSpawnDetached(value_type) => {
                format!("vm.process.spawn_detached[{}]", value_type.contract_text())
            }
            Self::VmProcessEntry(value_type) => {
                format!("vm.process.entry[{}]", value_type.contract_text())
            }
            Self::VmProcessCurrent(value_type) => {
                format!("vm.process.current[{}]", value_type.contract_text())
            }
            Self::VmProcessLink(value_type) => {
                format!("vm.process.link[{}]", value_type.contract_text())
            }
            Self::VmProcessUnlink(value_type) => {
                format!("vm.process.unlink[{}]", value_type.contract_text())
            }
            Self::VmProcessMonitor(value_type) => {
                format!("vm.process.monitor[{}]", value_type.contract_text())
            }
            Self::VmProcessDemonitor(value_type) => {
                format!("vm.process.demonitor[{}]", value_type.contract_text())
            }
            Self::VmProcessCancel(value_type) => {
                format!("vm.process.cancel[{}]", value_type.contract_text())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Core intrinsic call expression payload.
///
/// Inputs: intrinsic identity, typed args, return type, effects, and span.
/// Output: backend-neutral intrinsic call. Transformation: carries enough data
/// for target lowering and proof contracts without exposing source call syntax.
pub struct CoreIntrinsicCall {
    pub id: CoreIntrinsicId,
    pub args: Vec<CoreExpr>,
    pub return_type: CoreType,
    pub effects: CoreEffectSet,
    pub span: Span,
}

impl CoreIntrinsicCall {
    /// Renders a Core intrinsic call as deterministic contract text.
    ///
    /// Inputs:
    /// - `self`: typed intrinsic call payload.
    ///
    /// Output:
    /// - Stable `Intrinsic(...)` text for CoreIR contract snapshots.
    ///
    /// Transformation:
    /// - Serializes the backend-neutral intrinsic key, typed arguments,
    ///   return type, effects, and source span without exposing backend module
    ///   calls.
    pub(crate) fn contract_text(&self) -> String {
        let args = self
            .args
            .iter()
            .map(CoreExpr::contract_text)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "Intrinsic({};args={};return={};effects={};span={}:{}))",
            self.id.registry_key(),
            args,
            self.return_type.contract_text(),
            self.effects.contract_text(),
            self.span.start,
            self.span.end
        )
    }
}
