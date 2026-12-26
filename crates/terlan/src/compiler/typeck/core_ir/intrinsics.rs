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
    ListSubtract,
    ListIterator,
    ListPush,
    ListClear,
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
    MapClear,
    SetNew,
    SetFromList,
    SetIsEmpty,
    SetSize,
    SetContains,
    SetIterator,
    SetAdd,
    SetRemove,
    SetClear,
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
    VmProcessSendBinary,
    VmProcessReceiveBinary,
    VmProcessSendAtom,
    VmProcessReceiveAtom,
    VmProcessSleep,
    VmProcessFail,
    VmProcessSchedule,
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
    VmPortOpen,
    VmPortWrite,
    VmPortRead,
    VmPortClose,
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
            Self::ListPush
                | Self::ListClear
                | Self::MapPut
                | Self::MapRemove
                | Self::MapClear
                | Self::SetAdd
                | Self::SetRemove
                | Self::SetClear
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
            Self::ListSubtract => "core.list.subtract",
            Self::ListIterator => "core.list.iterator",
            Self::ListPush => "core.list.push",
            Self::ListClear => "core.list.clear",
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
            Self::MapClear => "core.map.clear",
            Self::SetNew => "core.set.new",
            Self::SetFromList => "core.set.from_list",
            Self::SetIsEmpty => "core.set.is_empty",
            Self::SetSize => "core.set.size",
            Self::SetContains => "core.set.contains",
            Self::SetIterator => "core.set.iterator",
            Self::SetAdd => "core.set.add",
            Self::SetRemove => "core.set.remove",
            Self::SetClear => "core.set.clear",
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
            Self::VmProcessSendBinary => "vm.process.send_binary",
            Self::VmProcessReceiveBinary => "vm.process.receive_binary",
            Self::VmProcessSendAtom => "vm.process.send_atom",
            Self::VmProcessReceiveAtom => "vm.process.receive_atom",
            Self::VmProcessSleep => "vm.process.sleep",
            Self::VmProcessFail => "vm.process.fail",
            Self::VmProcessSchedule => "vm.process.schedule",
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
            Self::VmPortOpen => "vm.port.open",
            Self::VmPortWrite => "vm.port.write",
            Self::VmPortRead => "vm.port.read",
            Self::VmPortClose => "vm.port.close",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Runtime capability intrinsic identity.
///
/// Inputs: resolved runtime operation. Output: closed capability enum.
/// Transformation: records portable runtime requirements without selecting a
/// backend implementation.
pub enum CoreRuntimeCapability {
    ConsolePrintln,
    ConsoleEprintln,
    ConsoleReadLine,
    FileExists,
    FileReadText,
    FileReadTextBounded,
    FileReadBytes,
    FileReadBytesBounded,
    FileWriteBytes,
    FileWriteBytesMany,
    FileSize,
    FileTimestamps,
    FileSetTimestamps,
    FileIsExecutable,
    FileSetExecutable,
    FileCopy,
    FileCopyMany,
    FileReadTextMany,
    FileReadTextDirectory,
    FileReadTextTreeExcluding,
    FileReadTextTreeMatching,
    FileWriteText,
    FileWriteTextMany,
    FileAppendText,
    FileDelete,
    SystemArgumentsCount,
    SystemArgumentsGet,
    SystemEnvironmentContains,
    SystemEnvironmentGet,
    SystemEnvironmentCurrentDirectory,
    SystemPlatformCurrentMetrics,
    SystemProcessLimits,
    SystemProcessRun,
    SystemProcessRunMany,
    SystemProcessRunLengthFramed,
    SystemProcessOpenStream,
    SystemProcessStreamStep,
    DirectoryEntries,
    DirectoryFilesRecursive,
    DirectoryFilesRecursiveExcluding,
    DirectoryFindNamedRecursiveExcluding,
    DirectoryTreeUsage,
    DirectoryCopyTreeExcluding,
    DirectoryCreateSymbolicLink,
    DirectoryCreateAll,
    DirectoryCreateTemporary,
    DirectoryRemoveAll,
    ArchiveCreate,
    ArchiveExtract,
    HashSha256File,
    HashVerifySha256Manifest,
    HashSha256Tree,
    HashSha256SelectedFiles,
    HashSha256LabeledFileDigests,
    HashSha256LabeledFileContents,
    HashAuditLabeledFiles,
    HashAuditLabeledFilePatterns,
    GitSourceTreeIdentity,
}

impl CoreRuntimeCapability {
    /// Returns the stable registry key for a runtime capability.
    ///
    /// Inputs:
    /// - `self`: compiler-owned runtime capability identity.
    ///
    /// Output:
    /// - Stable `runtime.<domain>.<operation>` key used by CoreIR contract
    ///   text and backend lowering.
    ///
    /// Transformation:
    /// - Maps the closed runtime capability enum to the backend-neutral
    ///   serialized key without exposing target modules in CoreIR.
    pub fn registry_key(&self) -> &'static str {
        match self {
            Self::ConsolePrintln => "runtime.console.println",
            Self::ConsoleEprintln => "runtime.console.eprintln",
            Self::ConsoleReadLine => "runtime.console.read_line",
            Self::FileExists => "runtime.file.exists",
            Self::FileReadText => "runtime.file.read_text",
            Self::FileReadTextBounded => "runtime.file.read_text_bounded",
            Self::FileReadBytes => "runtime.file.read_bytes",
            Self::FileReadBytesBounded => "runtime.file.read_bytes_bounded",
            Self::FileWriteBytes => "runtime.file.write_bytes",
            Self::FileWriteBytesMany => "runtime.file.write_bytes_many",
            Self::FileSize => "runtime.file.size",
            Self::FileTimestamps => "runtime.file.timestamps",
            Self::FileSetTimestamps => "runtime.file.set_timestamps",
            Self::FileIsExecutable => "runtime.file.is_executable",
            Self::FileSetExecutable => "runtime.file.set_executable",
            Self::FileCopy => "runtime.file.copy",
            Self::FileCopyMany => "runtime.file.copy_many",
            Self::FileReadTextMany => "runtime.file.read_text_many",
            Self::FileReadTextDirectory => "runtime.file.read_text_directory",
            Self::FileReadTextTreeExcluding => "runtime.file.read_text_tree_excluding",
            Self::FileReadTextTreeMatching => "runtime.file.read_text_tree_matching",
            Self::FileWriteText => "runtime.file.write_text",
            Self::FileWriteTextMany => "runtime.file.write_text_many",
            Self::FileAppendText => "runtime.file.append_text",
            Self::FileDelete => "runtime.file.delete",
            Self::SystemArgumentsCount => "runtime.system.arguments.count",
            Self::SystemArgumentsGet => "runtime.system.arguments.get",
            Self::SystemEnvironmentContains => "runtime.system.environment.contains",
            Self::SystemEnvironmentGet => "runtime.system.environment.get",
            Self::SystemEnvironmentCurrentDirectory => {
                "runtime.system.environment.current_directory"
            }
            Self::SystemPlatformCurrentMetrics => "runtime.system.platform.current_metrics",
            Self::SystemProcessLimits => "runtime.system.process.limits",
            Self::SystemProcessRun => "runtime.system.process.run",
            Self::SystemProcessRunMany => "runtime.system.process.run_many",
            Self::SystemProcessRunLengthFramed => "runtime.system.process.run_length_framed",
            Self::SystemProcessOpenStream => "runtime.system.process.open_stream",
            Self::SystemProcessStreamStep => "runtime.system.process.stream_step",
            Self::DirectoryEntries => "runtime.directory.entries",
            Self::DirectoryFilesRecursive => "runtime.directory.files_recursive",
            Self::DirectoryFilesRecursiveExcluding => "runtime.directory.files_recursive_excluding",
            Self::DirectoryFindNamedRecursiveExcluding => {
                "runtime.directory.find_named_recursive_excluding"
            }
            Self::DirectoryTreeUsage => "runtime.directory.tree_usage",
            Self::DirectoryCopyTreeExcluding => "runtime.directory.copy_tree_excluding",
            Self::DirectoryCreateSymbolicLink => "runtime.directory.create_symbolic_link",
            Self::DirectoryCreateAll => "runtime.directory.create_all",
            Self::DirectoryCreateTemporary => "runtime.directory.create_temporary",
            Self::DirectoryRemoveAll => "runtime.directory.remove_all",
            Self::ArchiveCreate => "runtime.archive.create",
            Self::ArchiveExtract => "runtime.archive.extract",
            Self::HashSha256File => "runtime.hash.sha256_file",
            Self::HashVerifySha256Manifest => "runtime.hash.verify_sha256_manifest",
            Self::HashSha256Tree => "runtime.hash.sha256_tree",
            Self::HashSha256SelectedFiles => "runtime.hash.sha256_selected_files",
            Self::HashSha256LabeledFileDigests => "runtime.hash.sha256_labeled_file_digests",
            Self::HashSha256LabeledFileContents => "runtime.hash.sha256_labeled_file_contents",
            Self::HashAuditLabeledFiles => "runtime.hash.audit_labeled_files",
            Self::HashAuditLabeledFilePatterns => "runtime.hash.audit_labeled_file_patterns",
            Self::GitSourceTreeIdentity => "runtime.git.source_tree_identity",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
/// Closed Core intrinsic identity.
///
/// Inputs: primitive or runtime intrinsic classification. Output: namespaced
/// intrinsic identity. Transformation: keeps both intrinsic families behind one
/// expression node shape.
pub enum CoreIntrinsicId {
    Primitive(CorePrimitiveIntrinsic),
    Runtime(CoreRuntimeCapability),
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
    /// Typed resource acquisition retaining the resource family type.
    VmProcessAcquireResource(CoreType),
    /// Typed resource release retaining the resource family type.
    VmProcessReleaseResource(CoreType),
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
            Self::Runtime(capability) => capability.registry_key().to_string(),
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
            Self::VmProcessAcquireResource(value_type) => {
                format!("vm.process.acquire[{}]", value_type.contract_text())
            }
            Self::VmProcessReleaseResource(value_type) => {
                format!("vm.process.release[{}]", value_type.contract_text())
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
