//! Versioned CoreIR-to-NativeIR lowering coverage.

use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CorePattern, CorePrimitiveIntrinsic,
};

/// Current version of the executable lowering coverage contract.
#[cfg(test)]
pub(super) const LOWERING_COVERAGE_VERSION: u32 = 7;

/// One backend disposition for a CoreIR node family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LoweringDisposition {
    /// NativeIR and the native object emitter implement the node directly.
    NativeLowered,
    /// A mandatory compiler pass removes the node before NativeIR admission.
    CompilerRewrite,
    /// Native admission rejects the node with a stable diagnostic.
    Rejected,
}

/// Versioned coverage entry for one CoreIR node family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct LoweringCoverage {
    /// Stable CoreIR node-family name.
    pub(super) node: &'static str,
    /// Backend disposition assigned to the node family.
    pub(super) disposition: LoweringDisposition,
    /// Stable diagnostic code used when the disposition is `Rejected`.
    pub(super) diagnostic: Option<&'static str>,
}

impl LoweringCoverage {
    /// Creates one directly lowered coverage entry.
    const fn native(node: &'static str) -> Self {
        Self {
            node,
            disposition: LoweringDisposition::NativeLowered,
            diagnostic: None,
        }
    }

    /// Creates one compiler-rewritten coverage entry.
    const fn rewritten(node: &'static str) -> Self {
        Self {
            node,
            disposition: LoweringDisposition::CompilerRewrite,
            diagnostic: None,
        }
    }

    /// Creates one rejected coverage entry with a stable diagnostic code.
    const fn rejected(node: &'static str, diagnostic: &'static str) -> Self {
        Self {
            node,
            disposition: LoweringDisposition::Rejected,
            diagnostic: Some(diagnostic),
        }
    }
}

/// Classifies one executable CoreIR expression node.
///
/// This match is deliberately exhaustive. Adding a CoreIR expression without
/// assigning its native disposition is a compile-time failure.
pub(super) fn expression_coverage(expr: &CoreExpr) -> LoweringCoverage {
    match expr {
        CoreExpr::Int(_) => LoweringCoverage::native("Int"),
        CoreExpr::Float(_) => LoweringCoverage::native("Float"),
        CoreExpr::Binary(_) => LoweringCoverage::native("Binary"),
        CoreExpr::Atom(_) => LoweringCoverage::native("Atom"),
        CoreExpr::Var(_) => LoweringCoverage::native("Var"),
        CoreExpr::Tuple(_) => LoweringCoverage::rewritten("Tuple"),
        CoreExpr::List(_) => LoweringCoverage::native("List"),
        CoreExpr::ListCons { .. } => LoweringCoverage::native("ListCons"),
        CoreExpr::Array(_) => LoweringCoverage::rewritten("Array"),
        CoreExpr::Index { .. } => LoweringCoverage::rewritten("Index"),
        CoreExpr::ListComprehension { .. } => LoweringCoverage::rewritten("ListComprehension"),
        CoreExpr::Let { .. } => LoweringCoverage::native("Let"),
        CoreExpr::Map(_) => LoweringCoverage::native("Map"),
        CoreExpr::RecordConstruct { .. } => LoweringCoverage::native("RecordConstruct"),
        CoreExpr::FieldAccess { .. } => LoweringCoverage::native("FieldAccess"),
        CoreExpr::RecordAccess { .. } => LoweringCoverage::native("RecordAccess"),
        CoreExpr::RecordUpdate { .. } => LoweringCoverage::native("RecordUpdate"),
        CoreExpr::TemplateInstantiate { .. } => LoweringCoverage::rewritten("TemplateInstantiate"),
        CoreExpr::ConstructorChain { .. } => LoweringCoverage::rewritten("ConstructorChain"),
        CoreExpr::RemoteFunRef { .. } => LoweringCoverage::native("RemoteFunRef"),
        CoreExpr::RemoteCall { .. } => LoweringCoverage::rewritten("RemoteCall"),
        CoreExpr::ConstructorCall { .. } => LoweringCoverage::native("ConstructorCall"),
        CoreExpr::Call { .. } => LoweringCoverage::native("Call"),
        CoreExpr::MutableReceiverCall { .. } => LoweringCoverage::rewritten("MutableReceiverCall"),
        CoreExpr::FunctionCall { .. } => LoweringCoverage::native("FunctionCall"),
        CoreExpr::Cast { .. } => LoweringCoverage::native("Cast"),
        CoreExpr::Intrinsic(call) => call
            .effects
            .effects
            .iter()
            .map(|effect| effect_coverage(effect))
            .find(|coverage| coverage.disposition == LoweringDisposition::Rejected)
            .unwrap_or_else(|| intrinsic_coverage(&call.id)),
        CoreExpr::SqlQuery { .. } => LoweringCoverage::native("SqlQuery"),
        CoreExpr::Case { .. } => LoweringCoverage::native("Case"),
        CoreExpr::Try { .. } => LoweringCoverage::native("Try"),
        CoreExpr::If { .. } => LoweringCoverage::native("If"),
        CoreExpr::Lam { .. } => LoweringCoverage::native("Lam"),
        CoreExpr::UnaryOp { .. } => LoweringCoverage::native("UnaryOp"),
        CoreExpr::BinaryOp { .. } => LoweringCoverage::native("BinaryOp"),
    }
}

/// Classifies one CoreIR pattern node.
///
/// Function-parameter variables are native-lowered. Scalar case patterns enter
/// compiler rewriting; structured destructuring remains rejected.
pub(super) fn pattern_coverage(pattern: &CorePattern) -> LoweringCoverage {
    match pattern {
        CorePattern::Var(_) => LoweringCoverage::native("Pattern.Var"),
        CorePattern::Wildcard => LoweringCoverage::rewritten("Pattern.Wildcard"),
        CorePattern::Int(_) => LoweringCoverage::rewritten("Pattern.Int"),
        CorePattern::Float(_) => LoweringCoverage::rewritten("Pattern.Float"),
        CorePattern::String(_) => LoweringCoverage::native("Pattern.String"),
        CorePattern::StringPattern(_) => LoweringCoverage::native("Pattern.StringPattern"),
        CorePattern::Atom(_) => LoweringCoverage::rewritten("Pattern.Atom"),
        CorePattern::Tuple(_) => LoweringCoverage::native("Pattern.Tuple"),
        CorePattern::Alias { .. } => LoweringCoverage::rewritten("Pattern.Alias"),
        CorePattern::List(_) => LoweringCoverage::native("Pattern.List"),
        CorePattern::ListCons { .. } => LoweringCoverage::native("Pattern.ListCons"),
        CorePattern::Map(_) => LoweringCoverage::native("Pattern.Map"),
        CorePattern::Record { .. } => LoweringCoverage::native("Pattern.Record"),
        CorePattern::BinaryLayout { .. } => LoweringCoverage::native("Pattern.BinaryLayout"),
        CorePattern::Constructor { .. } => LoweringCoverage::native("Pattern.Constructor"),
    }
}

/// Classifies one closed CoreIR intrinsic identity.
///
/// The exhaustive primitive match is the intrinsic portion of the coverage
/// gate: a newly introduced intrinsic cannot inherit an accidental default.
pub(super) fn intrinsic_coverage(intrinsic: &CoreIntrinsicId) -> LoweringCoverage {
    match intrinsic {
        CoreIntrinsicId::Primitive(primitive) => primitive_intrinsic_coverage(primitive),
        CoreIntrinsicId::MemoryLayoutOf(_) => {
            LoweringCoverage::native("Intrinsic.memory.layout_of")
        }
        CoreIntrinsicId::ErasedValueIs(_) => LoweringCoverage::native("Intrinsic.erased.is"),
        CoreIntrinsicId::VmEffectFail => LoweringCoverage::native("Intrinsic.vm.effect.fail"),
        CoreIntrinsicId::MemoryShallowSize(_) => {
            LoweringCoverage::native("Intrinsic.memory.shallow_size")
        }
        CoreIntrinsicId::MemoryRetainedSize(_) => {
            LoweringCoverage::native("Intrinsic.memory.retained_size")
        }
        CoreIntrinsicId::NativeOperation { .. } => {
            LoweringCoverage::native("Intrinsic.runtime.native_package")
        }
        CoreIntrinsicId::VmProcessSendMessage(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.send")
        }
        CoreIntrinsicId::VmProcessReceiveMessage(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.receive")
        }
        CoreIntrinsicId::VmProcessSpawn(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.spawn")
        }
        CoreIntrinsicId::VmProcessSpawnDetached(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.spawn_detached")
        }
        CoreIntrinsicId::VmProcessEntry(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.entry")
        }
        CoreIntrinsicId::VmProcessCurrent(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.current")
        }
        CoreIntrinsicId::VmProcessLink(_) => LoweringCoverage::native("Intrinsic.vm.process.link"),
        CoreIntrinsicId::VmProcessUnlink(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.unlink")
        }
        CoreIntrinsicId::VmProcessMonitor(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.monitor")
        }
        CoreIntrinsicId::VmProcessDemonitor(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.demonitor")
        }
        CoreIntrinsicId::VmProcessCancel(_) => {
            LoweringCoverage::native("Intrinsic.vm.process.cancel")
        }
    }
}

/// Classifies one compiler-owned primitive intrinsic.
fn primitive_intrinsic_coverage(intrinsic: &CorePrimitiveIntrinsic) -> LoweringCoverage {
    use CorePrimitiveIntrinsic as P;

    match intrinsic {
        P::MemoryLayoutSize => LoweringCoverage::native("Intrinsic.memory.layout.size"),
        P::MemoryLayoutAlignment => LoweringCoverage::native("Intrinsic.memory.layout.alignment"),
        P::MemoryLayoutStorage => LoweringCoverage::native("Intrinsic.memory.layout.storage"),
        P::VmDebuggerBreak => LoweringCoverage::native("Intrinsic.vm.debugger.break"),
        P::VmProcessYield => LoweringCoverage::native("Intrinsic.vm.process.yield_now"),
        P::VmProcessSendInt => LoweringCoverage::native("Intrinsic.vm.process.send_int"),
        P::VmProcessReceiveInt => LoweringCoverage::native("Intrinsic.vm.process.receive_int"),
        P::VmProcessSendString => LoweringCoverage::native("Intrinsic.vm.process.send_string"),
        P::VmProcessReceiveString => {
            LoweringCoverage::native("Intrinsic.vm.process.receive_string")
        }
        P::VmProcessSendBytes => LoweringCoverage::native("Intrinsic.vm.process.send_bytes"),
        P::VmProcessReceiveBytes => LoweringCoverage::native("Intrinsic.vm.process.receive_bytes"),
        P::VmTcpListen => LoweringCoverage::native("Intrinsic.vm.tcp.listen"),
        P::VmTcpListenWithBacklog => {
            LoweringCoverage::native("Intrinsic.vm.tcp.listen_with_backlog")
        }
        P::VmTcpAccept => LoweringCoverage::native("Intrinsic.vm.tcp.accept"),
        P::VmTcpConnect => LoweringCoverage::native("Intrinsic.vm.tcp.connect"),
        P::VmTcpSend => LoweringCoverage::native("Intrinsic.vm.tcp.send"),
        P::VmTcpReceive => LoweringCoverage::native("Intrinsic.vm.tcp.receive"),
        P::VmTcpClose => LoweringCoverage::native("Intrinsic.vm.tcp.close"),
        P::VmTcpCloseListener => LoweringCoverage::native("Intrinsic.vm.tcp.close_listener"),
        P::VmTcpLocalPort => LoweringCoverage::native("Intrinsic.vm.tcp.local_port"),
        P::VmProcessSleep => LoweringCoverage::native("Intrinsic.vm.process.sleep"),
        P::VmProcessFail => LoweringCoverage::native("Intrinsic.vm.process.fail"),
        P::FloatFloor => LoweringCoverage::native("Intrinsic.core.float.floor"),
        P::FloatCeil => LoweringCoverage::native("Intrinsic.core.float.ceil"),
        P::FloatToString => LoweringCoverage::native("Intrinsic.core.float.to_string"),
        P::FloatFromString => LoweringCoverage::native("Intrinsic.core.float.from_string"),
        P::FloatToIntExact => LoweringCoverage::native("Intrinsic.core.float.to_int_exact"),
        P::FloatLog => LoweringCoverage::native("Intrinsic.core.float.log"),
        P::FloatAtan => LoweringCoverage::native("Intrinsic.core.float.atan"),
        P::FloatSqrt => LoweringCoverage::native("Intrinsic.core.float.sqrt"),
        P::FloatRound => LoweringCoverage::native("Intrinsic.core.float.round"),
        P::FloatTrunc => LoweringCoverage::native("Intrinsic.core.float.trunc"),
        P::FloatExp => LoweringCoverage::native("Intrinsic.core.float.exp"),
        P::FloatLog2 => LoweringCoverage::native("Intrinsic.core.float.log2"),
        P::FloatLog10 => LoweringCoverage::native("Intrinsic.core.float.log10"),
        P::FloatCbrt => LoweringCoverage::native("Intrinsic.core.float.cbrt"),
        P::FloatSin => LoweringCoverage::native("Intrinsic.core.float.sin"),
        P::FloatCos => LoweringCoverage::native("Intrinsic.core.float.cos"),
        P::FloatTan => LoweringCoverage::native("Intrinsic.core.float.tan"),
        P::FloatAsin => LoweringCoverage::native("Intrinsic.core.float.asin"),
        P::FloatAcos => LoweringCoverage::native("Intrinsic.core.float.acos"),
        P::FloatSinh => LoweringCoverage::native("Intrinsic.core.float.sinh"),
        P::FloatCosh => LoweringCoverage::native("Intrinsic.core.float.cosh"),
        P::FloatTanh => LoweringCoverage::native("Intrinsic.core.float.tanh"),
        P::FloatAsinh => LoweringCoverage::native("Intrinsic.core.float.asinh"),
        P::FloatAcosh => LoweringCoverage::native("Intrinsic.core.float.acosh"),
        P::FloatAtanh => LoweringCoverage::native("Intrinsic.core.float.atanh"),
        P::FloatExp2 => LoweringCoverage::native("Intrinsic.core.float.exp2"),
        P::FloatExpm1 => LoweringCoverage::native("Intrinsic.core.float.expm1"),
        P::FloatLog1p => LoweringCoverage::native("Intrinsic.core.float.log1p"),
        P::FloatPow => LoweringCoverage::native("Intrinsic.core.float.pow"),
        P::FloatAtan2 => LoweringCoverage::native("Intrinsic.core.float.atan2"),
        P::FloatHypot => LoweringCoverage::native("Intrinsic.core.float.hypot"),
        P::BoolToString => LoweringCoverage::native("Intrinsic.core.bool.to_string"),
        P::BoolFromString => LoweringCoverage::native("Intrinsic.core.bool.from_string"),
        P::ValueToString => LoweringCoverage::native("Intrinsic.core.value.to_string"),
        P::AtomToString => LoweringCoverage::native("Intrinsic.core.atom.to_string"),
        P::IntToString => LoweringCoverage::native("Intrinsic.core.int.to_string"),
        P::IntFromString => LoweringCoverage::native("Intrinsic.core.int.from_string"),
        P::IntToStringBase => LoweringCoverage::native("Intrinsic.core.int.to_string_base"),
        P::IntFromStringBase => LoweringCoverage::native("Intrinsic.core.int.from_string_base"),
        P::IntCheckedMulDiv => LoweringCoverage::native("Intrinsic.core.int.checked_mul_div"),
        P::IntCheckedMulDivRound => {
            LoweringCoverage::native("Intrinsic.core.int.checked_mul_div_round")
        }
        P::ListNew => LoweringCoverage::native("Intrinsic.collections.list.new"),
        P::ListIsEmpty => LoweringCoverage::native("Intrinsic.collections.list.is_empty"),
        P::ListLength => LoweringCoverage::native("Intrinsic.collections.list.length"),
        P::ListGet => LoweringCoverage::native("Intrinsic.collections.list.get"),
        P::ListFirst => LoweringCoverage::native("Intrinsic.collections.list.first"),
        P::ListRest => LoweringCoverage::native("Intrinsic.collections.list.rest"),
        P::ListIterator => LoweringCoverage::native("Intrinsic.collections.list.iterator"),
        P::SetFromList => LoweringCoverage::native("Intrinsic.collections.set.from_list"),
        P::SetContains => LoweringCoverage::native("Intrinsic.collections.set.contains"),
        P::SetNew => LoweringCoverage::native("Intrinsic.collections.set.new"),
        P::SetIsEmpty => LoweringCoverage::native("Intrinsic.collections.set.is_empty"),
        P::SetSize => LoweringCoverage::native("Intrinsic.collections.set.size"),
        P::SetIterator => LoweringCoverage::native("Intrinsic.collections.set.iterator"),
        P::SetAdd => LoweringCoverage::native("Intrinsic.collections.set.add"),
        P::SetRemove => LoweringCoverage::native("Intrinsic.collections.set.remove"),
        P::VmBytesUtf8Prefix => LoweringCoverage::native("Intrinsic.vm.bytes.utf8_prefix"),
        P::VmBytesFromUtf8 => LoweringCoverage::native("Intrinsic.vm.bytes.from_utf8"),
        P::VmBytesFromList => LoweringCoverage::native("Intrinsic.vm.bytes.from_list"),
        P::VmBytesToList => LoweringCoverage::native("Intrinsic.vm.bytes.to_list"),
        P::VmBytesLength => LoweringCoverage::native("Intrinsic.vm.bytes.length"),
        P::VmBytesStartsWith => LoweringCoverage::native("Intrinsic.vm.bytes.starts_with"),
        P::VmBytesContains => LoweringCoverage::native("Intrinsic.vm.bytes.contains"),
        P::VmBytesFirstNonAsciiWhitespace => {
            LoweringCoverage::native("Intrinsic.vm.bytes.first_non_ascii_whitespace")
        }
        P::VmBytesConcat => LoweringCoverage::native("Intrinsic.vm.bytes.concat"),
        P::VmBytesSlice => LoweringCoverage::native("Intrinsic.vm.bytes.slice"),
        P::VmBytesReadUintBe => LoweringCoverage::native("Intrinsic.vm.bytes.read_uint_be"),
        P::VmBytesReadIntBe => LoweringCoverage::native("Intrinsic.vm.bytes.read_int_be"),
        P::VmBytesReadUintLe => LoweringCoverage::native("Intrinsic.vm.bytes.read_uint_le"),
        P::VmBytesReadIntLe => LoweringCoverage::native("Intrinsic.vm.bytes.read_int_le"),
        P::VmBitStringFromBytes
        | P::VmBitStringFromAllBytes
        | P::VmBitStringFromExactBytes
        | P::VmBitStringRequireExactBits
        | P::VmBitStringFromUintBe
        | P::VmBitStringFromIntBe
        | P::VmBitStringFromUintLe
        | P::VmBitStringFromIntLe
        | P::VmBitStringUtf8Scalar
        | P::VmBitStringToUtf8Scalar
        | P::VmBitStringUtf16BeScalar
        | P::VmBitStringUtf16LeScalar
        | P::VmBitStringToUtf16BeScalar
        | P::VmBitStringToUtf16LeScalar
        | P::VmBitStringUtf32BeScalar
        | P::VmBitStringUtf32LeScalar
        | P::VmBitStringToUtf32BeScalar
        | P::VmBitStringToUtf32LeScalar
        | P::VmBitStringBitLength
        | P::VmBitStringByteLength
        | P::VmBitStringIsByteAligned
        | P::VmBitStringSlice
        | P::VmBitStringConcat
        | P::VmBitStringToBytes
        | P::VmBitStringToUintBe
        | P::VmBitStringToIntBe
        | P::VmBitStringToUintLe
        | P::VmBitStringToIntLe => LoweringCoverage::native("Intrinsic.vm.bitstring"),
        P::StringCompare
        | P::StringConcat
        | P::StringContains
        | P::StringStartsWith
        | P::StringEndsWith
        | P::StringLength
        | P::StringByteSize
        | P::StringLowercase
        | P::StringUppercase
        | P::StringReverse
        | P::StringCharacters
        | P::StringCodepoints
        | P::StringUtf8ByteAt
        | P::StringUtf8FindAnyByte
        | P::StringUtf8Slice
        | P::StringTrim
        | P::StringTrimStart
        | P::StringTrimEnd
        | P::StringReplace
        | P::StringSplit
        | P::StringSplitOnce => LoweringCoverage::native("Intrinsic.core.string"),
        P::VmEffectRun => LoweringCoverage::rewritten("Intrinsic.vm.effect.run"),
        P::TypeOf | P::IsType => LoweringCoverage::rewritten("Intrinsic.core.type"),
        P::ListConcat
        | P::ListPush
        | P::IteratorNext
        | P::MapNew
        | P::MapFromEntries
        | P::MapIsEmpty
        | P::MapSize
        | P::MapGet
        | P::MapTake
        | P::MapContainsKey
        | P::MapIterator
        | P::MapPut
        | P::MapRemove
        | P::TaskDone
        | P::TaskFailed
        | P::TaskResult => {
            LoweringCoverage::rejected("Intrinsic.primitive", "native_ir.unsupported_intrinsic")
        }
    }
}

/// Classifies one CoreIR effect label.
pub(super) fn effect_coverage(effect: &str) -> LoweringCoverage {
    match effect {
        "pure" => LoweringCoverage::native("Effect.pure"),
        "vm_effect_execution" => LoweringCoverage::native("Effect.vm_effect_execution"),
        "io" => LoweringCoverage::native("Effect.io"),
        "receiver_mutation" => LoweringCoverage::rewritten("Effect.receiver_mutation"),
        _ => LoweringCoverage::rejected("Effect.unknown", "native_ir.effect.unknown"),
    }
}
