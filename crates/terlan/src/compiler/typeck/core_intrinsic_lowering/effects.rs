use super::{CoreEffectSet, CorePrimitiveIntrinsic};

/// Builds the canonical pure Core effect set.
///
/// Inputs:
/// - None.
///
/// Output:
/// - `CoreEffectSet` containing the stable `pure` label.
///
/// Transformation:
/// - Centralizes the effect payload used by primitive intrinsics that do not
///   perform observable side effects.
pub(crate) fn core_pure_effect_set() -> CoreEffectSet {
    CoreEffectSet {
        effects: vec!["pure".to_string()],
    }
}

/// Builds the canonical IO Core effect set.
///
/// Inputs:
/// - None.
///
/// Output:
/// - `CoreEffectSet` containing the stable `io` label.
///
/// Transformation:
/// - Centralizes the effect payload used by runtime capabilities that perform
///   observable console or stream effects.
pub(crate) fn core_io_effect_set() -> CoreEffectSet {
    CoreEffectSet {
        effects: vec!["io".to_string()],
    }
}

/// Builds the canonical VM effect-execution Core effect set.
///
/// Inputs:
/// - None.
///
/// Output:
/// - `CoreEffectSet` containing the stable `vm_effect_execution` label.
///
/// Transformation:
/// - Distinguishes executing an inert Effect value from pure Effect
///   construction and inspection in CoreIR proof and optimization metadata.
pub(crate) fn core_vm_effect_execution_set() -> CoreEffectSet {
    CoreEffectSet {
        effects: vec!["vm_effect_execution".to_string()],
    }
}

/// Builds the canonical mutable receiver Core effect set.
///
/// Inputs:
/// - None.
///
/// Output:
/// - `CoreEffectSet` containing the stable `receiver_mutation` label.
///
/// Transformation:
/// - Centralizes the effect payload used by receiver methods whose source
///   receiver is declared mutable, keeping mutation separate from ordinary
///   `Unit`-returning calls in CoreIR.
pub(crate) fn core_receiver_mutation_effect_set() -> CoreEffectSet {
    CoreEffectSet {
        effects: vec!["receiver_mutation".to_string()],
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PrimitiveEffect {
    Pure,
    VmExecution,
    Io,
}

/// Interface inference and CoreIR must agree. Require an explicit decision
/// for every new primitive, including operations without a source body.
pub(super) fn primitive_effect(op: &CorePrimitiveIntrinsic) -> PrimitiveEffect {
    use CorePrimitiveIntrinsic::*;
    match op {
        TaskResult
        | VmEffectRun
        | VmDebuggerBreak
        | VmProcessYield
        | VmProcessSendInt
        | VmProcessReceiveInt
        | VmProcessSendString
        | VmProcessReceiveString
        | VmProcessSendBytes
        | VmProcessReceiveBytes
        | VmProcessSendBinary
        | VmProcessReceiveBinary
        | VmProcessSendAtom
        | VmProcessReceiveAtom
        | VmProcessSleep
        | VmProcessFail
        | VmProcessSchedule => PrimitiveEffect::VmExecution,
        VmTcpLocalPort
        | VmTcpListen
        | VmTcpListenWithBacklog
        | VmTcpAccept
        | VmTcpConnect
        | VmTcpSend
        | VmTcpReceive
        | VmTcpClose
        | VmTcpCloseListener
        | VmPortOpen
        | VmPortWrite
        | VmPortRead
        | VmPortClose => PrimitiveEffect::Io,
        TypeOf
        | IsType
        | MemoryLayoutSize
        | MemoryLayoutAlignment
        | MemoryLayoutStorage
        | BoolToString
        | BoolFromString
        | AtomToString
        | ValueToString
        | IntToString
        | IntFromString
        | IntToStringBase
        | IntFromStringBase
        | IntCheckedMulDiv
        | IntCheckedMulDivRound
        | FloatToString
        | FloatFromString
        | FloatToIntExact
        | FloatFloor
        | FloatCeil
        | FloatLog
        | FloatAtan
        | FloatSqrt
        | FloatRound
        | FloatTrunc
        | FloatExp
        | FloatLog2
        | FloatLog10
        | FloatCbrt
        | FloatSin
        | FloatCos
        | FloatTan
        | FloatAsin
        | FloatAcos
        | FloatSinh
        | FloatCosh
        | FloatTanh
        | FloatAsinh
        | FloatAcosh
        | FloatAtanh
        | FloatExp2
        | FloatExpm1
        | FloatLog1p
        | FloatPow
        | FloatAtan2
        | FloatHypot
        | StringCompare
        | StringConcat
        | StringContains
        | StringStartsWith
        | StringEndsWith
        | StringLength
        | StringByteSize
        | StringLowercase
        | StringUppercase
        | StringReverse
        | StringCharacters
        | StringCodepoints
        | StringUtf8ByteAt
        | StringUtf8FindAnyByte
        | StringUtf8Slice
        | StringTrim
        | StringTrimStart
        | StringTrimEnd
        | StringReplace
        | StringSplit
        | StringSplitOnce
        | ListNew
        | ListIsEmpty
        | ListLength
        | ListGet
        | ListFirst
        | ListRest
        | ListConcat
        | ListSubtract
        | ListIterator
        | ListPush
        | ListClear
        | IteratorNext
        | MapNew
        | MapFromEntries
        | MapIsEmpty
        | MapSize
        | MapGet
        | MapTake
        | MapContainsKey
        | MapIterator
        | MapPut
        | MapRemove
        | MapClear
        | SetNew
        | SetFromList
        | SetIsEmpty
        | SetSize
        | SetContains
        | SetIterator
        | SetAdd
        | SetRemove
        | SetClear
        | TaskDone
        | TaskFailed
        | VmBytesUtf8Prefix
        | VmBytesFromUtf8
        | VmBytesFromList
        | VmBytesToList
        | VmBytesLength
        | VmBytesStartsWith
        | VmBytesContains
        | VmBytesFirstNonAsciiWhitespace
        | VmBytesConcat
        | VmBytesSlice
        | VmBytesReadUintBe
        | VmBytesReadIntBe
        | VmBytesReadUintLe
        | VmBytesReadIntLe
        | VmBitStringFromBytes
        | VmBitStringFromAllBytes
        | VmBitStringFromExactBytes
        | VmBitStringRequireExactBits
        | VmBitStringFromUintBe
        | VmBitStringFromIntBe
        | VmBitStringFromUintLe
        | VmBitStringFromIntLe
        | VmBitStringUtf8Scalar
        | VmBitStringToUtf8Scalar
        | VmBitStringUtf16BeScalar
        | VmBitStringUtf16LeScalar
        | VmBitStringToUtf16BeScalar
        | VmBitStringToUtf16LeScalar
        | VmBitStringUtf32BeScalar
        | VmBitStringUtf32LeScalar
        | VmBitStringToUtf32BeScalar
        | VmBitStringToUtf32LeScalar
        | VmBitStringBitLength
        | VmBitStringByteLength
        | VmBitStringIsByteAligned
        | VmBitStringSlice
        | VmBitStringConcat
        | VmBitStringToBytes
        | VmBitStringToUintBe
        | VmBitStringToIntBe
        | VmBitStringToUintLe
        | VmBitStringToIntLe => PrimitiveEffect::Pure,
    }
}
