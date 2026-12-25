//! Backend-independent value, control, and callable nodes for NativeIR.

use std::sync::Arc;

use crate::runtime::native_image::managed::{
    ManagedAggregateDescriptor, ManagedClosureDescriptor, ManagedMemoryError, SemanticTypeId,
};
use crate::runtime::native_image::TvmBoundaryType;

/// Closed value representations carried by `terlan-native-v2`.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum NativeType {
    Unit,
    Int,
    Float,
    Bool,
    Atom,
    StringRef,
    BytesRef,
    BinaryRef,
    ManagedRef(SemanticTypeId),
}

impl NativeType {
    /// Reports whether this type is an actor-local relocating managed reference.
    pub(crate) fn is_managed_reference(self) -> bool {
        matches!(
            self,
            Self::StringRef | Self::BytesRef | Self::BinaryRef | Self::ManagedRef(_)
        )
    }

    /// Compute the same closure identity for declarations and their call sites.
    pub(super) fn closure(parameters: &[Self], result: Self) -> Result<Self, ManagedMemoryError> {
        let parameters = parameters
            .iter()
            .copied()
            .map(Self::boundary_type)
            .collect::<Vec<_>>();
        Self::closure_from_boundaries(&parameters, result)
    }

    /// Parsed signatures can collect boundaries directly in a single pass.
    pub(super) fn closure_from_boundaries(
        parameters: &[TvmBoundaryType],
        result: Self,
    ) -> Result<Self, ManagedMemoryError> {
        ManagedClosureDescriptor::semantic_id_for_signature(parameters, &[result.boundary_type()])
            .map(Self::ManagedRef)
    }

    /// Projects the compiler representation into its canonical runtime type.
    pub(crate) fn boundary_type(self) -> TvmBoundaryType {
        match self {
            Self::Unit => TvmBoundaryType::Unit,
            Self::Int => TvmBoundaryType::Int,
            Self::Float => TvmBoundaryType::Float,
            Self::Bool => TvmBoundaryType::Bool,
            Self::Atom => TvmBoundaryType::Atom,
            Self::StringRef => TvmBoundaryType::String,
            Self::BytesRef => TvmBoundaryType::Bytes,
            Self::BinaryRef => TvmBoundaryType::Binary,
            Self::ManagedRef(identity) => TvmBoundaryType::Managed(identity.bytes()),
        }
    }
}

/// One possible callee resume identity wrapped by a suspension-aware call.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeCallResume {
    pub(crate) callee_continuation_id: u64,
    pub(crate) callee_capture_count: usize,
    /// VM-owned completion entry pushed while the callee remains parked.
    pub(crate) continuation_id: u64,
    /// First caller-owned value appended after the callee's captures.
    /// Recursive component edges can skip an already-composed prefix while a
    /// surrounding call appends only its newly introduced frame suffix.
    pub(crate) caller_value_start: usize,
}

/// One target-qualified resume edge of a dynamic closure call.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeDynamicCallResume {
    pub(crate) callee_export_id: u64,
    pub(crate) callee_continuation_id: u64,
    pub(crate) callee_capture_count: usize,
    pub(crate) continuation_id: u64,
    /// First caller-owned value appended after the dynamic callee's captures.
    pub(crate) caller_value_start: usize,
}

/// Alternate exit of a protected call. Both exits share one capture layout.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeFailureExit {
    pub(crate) id: u64,
    pub(crate) function: Option<usize>,
}

/// Typed native expression independent from any code-generation backend.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub(crate) enum NativeExpr {
    Unit,
    Int(i64),
    /// One finite IEEE-754 value carried as raw bits across the i64 ABI slot.
    Float(u64),
    Bool(bool),
    /// One semantic atom resolved to the image-generation-local compact index
    /// while the native object is emitted.
    AtomLiteral(Arc<str>),
    /// One immutable typed sequence literal allocated in the current actor heap.
    ManagedLiteral {
        #[serde(with = "encoded_bytes")]
        encoded: Arc<[u8]>,
    },
    /// One checked actor-heap operation executed through the bounded managed callback.
    ManagedOperation {
        #[serde(with = "encoded_bytes")]
        encoded: Arc<[u8]>,
        args: Vec<NativeExpr>,
    },
    /// One image-local callable paired with captures owned by the actor heap.
    MakeClosure {
        #[serde(with = "encoded_bytes")]
        encoded: Arc<[u8]>,
        captures: Vec<NativeExpr>,
    },
    Param(usize),
    /// One fixed algebraic constructor with its canonical runtime layout.
    Construct {
        #[serde(with = "descriptor")]
        descriptor: Arc<ManagedAggregateDescriptor>,
        #[serde(with = "encoded_bytes")]
        encoded_layout: Arc<[u8]>,
        fields: Vec<NativeExpr>,
    },
    Call {
        function: usize,
        args: Vec<NativeExpr>,
    },
    /// One validated owned-closure invocation routed through image-local dispatch.
    InvokeClosure {
        callee: Box<NativeExpr>,
        args: Vec<NativeExpr>,
        parameter_types: Vec<NativeType>,
        result_type: NativeType,
    },
    /// A dynamic closure call whose caller completion is retained by the VM.
    InvokeClosureThen {
        callee: Box<NativeExpr>,
        args: Vec<NativeExpr>,
        parameter_types: Vec<NativeType>,
        result_type: NativeType,
        resumes: Vec<NativeDynamicCallResume>,
        completion_continuation_id: u64,
        completion_function: Option<usize>,
        values: Vec<NativeExpr>,
    },
    /// A call whose result is returned directly and whose transition may be forwarded.
    TailCall {
        function: usize,
        args: Vec<NativeExpr>,
        /// Stable resume entry used when the VM reduction budget is exhausted.
        ///
        /// `None` forwards an already-suspending terminal call without adding
        /// a recursive-component scheduler boundary.
        yield_continuation_id: Option<u64>,
    },
    /// A terminal suspending call followed by a caller-owned continuation.
    CallThen {
        #[serde(default)]
        failure: Option<NativeFailureExit>,
        function: usize,
        args: Vec<NativeExpr>,
        resumes: Vec<NativeCallResume>,
        /// Caller continuation entered when the callee completes without
        /// parking. Application lowering resolves its function index.
        completion_continuation_id: u64,
        completion_function: Option<usize>,
        values: Vec<NativeExpr>,
    },
    /// A shared continuation body whose completion or transition is returned
    /// directly by the current continuation.
    ///
    /// Application lowering resolves this node to `TailCall` after shared
    /// continuation identities have been materialized.
    ContinuationTailCall {
        continuation_id: u64,
        args: Vec<NativeExpr>,
    },
    Neg(Box<NativeExpr>),
    FloatNeg(Box<NativeExpr>),
    FloatFloor(Box<NativeExpr>),
    FloatCeil(Box<NativeExpr>),
    IntToFloat(Box<NativeExpr>),
    /// Repropagate a caught status after running cleanup.
    Reraise(Box<NativeExpr>),
    Not(Box<NativeExpr>),
    Binary {
        operator: NativeBinaryOperator,
        operand_type: NativeType,
        left: Box<NativeExpr>,
        right: Box<NativeExpr>,
    },
    Let {
        bindings: Vec<NativeExpr>,
        body: Box<NativeExpr>,
    },
    If {
        clauses: Vec<(NativeExpr, NativeExpr)>,
    },
    /// One protected native expression with status-aware success/failure selection.
    /// Cleanup expressions execute exactly once on every selected or propagating path.
    Try {
        protected: Box<NativeExpr>,
        success: Box<NativeExpr>,
        failure: Box<NativeExpr>,
        cleanup: Vec<NativeExpr>,
    },
    Suspend {
        operation: NativeTransitionOperation,
        arguments: Vec<NativeExpr>,
        continuation_id: u64,
        values: Vec<NativeExpr>,
    },
}

impl NativeExpr {
    /// Give direct Core expressions and ABI-1 scalar moves the same native form.
    /// Keep the original body if any part needs ownership or control-flow tracking.
    pub(super) fn canonical_scalar_body(self, params: &[NativeType], result: NativeType) -> Self {
        if !matches!(self, Self::Let { .. } | Self::If { .. })
            || !params.iter().chain([&result]).all(|ty| {
                matches!(
                    ty,
                    NativeType::Unit | NativeType::Int | NativeType::Bool | NativeType::Float
                )
            })
        {
            return self;
        }
        self.resolve_scalar_moves(params.len(), &mut Vec::new())
            .unwrap_or(self)
    }

    /// The scope contains only literals and references to original parameters.
    /// A computed value may trap, so it must never be copied or discarded.
    fn resolve_scalar_moves(&self, arity: usize, scope: &mut Vec<Self>) -> Option<Self> {
        let resolve = |expr: &Self, scope: &mut Vec<Self>| expr.resolve_scalar_moves(arity, scope);
        match self {
            Self::Unit | Self::Int(_) | Self::Bool(_) | Self::Float(_) => Some(self.clone()),
            Self::Param(i) if *i < arity => Some(self.clone()),
            Self::Param(i) => scope.get(*i - arity).cloned(),
            Self::Binary {
                operator,
                operand_type,
                left,
                right,
            } => Some(Self::Binary {
                operator: *operator,
                operand_type: *operand_type,
                left: Box::new(resolve(left, scope)?),
                right: Box::new(resolve(right, scope)?),
            }),
            Self::Let { bindings, body } => {
                let base = scope.len();
                // Returning the last binding directly evaluates it exactly once,
                // in the scope preceding that binding.
                let (bindings, result) = match (bindings.split_last(), body.as_ref()) {
                    (Some((last, prefix)), Self::Param(index))
                        if *index == arity + base + prefix.len() =>
                    {
                        (prefix, last)
                    }
                    _ => (bindings.as_slice(), body.as_ref()),
                };
                for binding in bindings {
                    let value = resolve(binding, scope)?;
                    if !matches!(
                        value,
                        Self::Unit | Self::Int(_) | Self::Bool(_) | Self::Float(_) | Self::Param(_)
                    ) {
                        return None;
                    }
                    scope.push(value);
                }
                let value = resolve(result, scope);
                scope.truncate(base);
                value
            }
            Self::If { clauses } => {
                let mut resolved = Vec::with_capacity(clauses.len());
                for (condition, branch) in clauses {
                    let condition = resolve(condition, scope)?;
                    let branch = resolve(branch, scope)?;
                    if clauses.len() == 1 && condition == Self::Bool(true) {
                        return Some(branch);
                    }
                    resolved.push((condition, branch));
                }
                Some(Self::If { clauses: resolved })
            }
            _ => None,
        }
    }
}

impl NativeExpr {
    /// Appends every managed descriptor reachable from this expression.
    pub(crate) fn collect_managed_encodings(&self, encodings: &mut Vec<Arc<[u8]>>) {
        match self {
            Self::ManagedLiteral { encoded } => encodings.push(encoded.clone()),
            Self::ManagedOperation { encoded, args } => {
                encodings.push(encoded.clone());
                Self::collect_many(args, encodings);
            }
            Self::MakeClosure { encoded, captures } => {
                encodings.push(encoded.clone());
                Self::collect_many(captures, encodings);
            }
            Self::Construct {
                encoded_layout,
                fields,
                ..
            } => {
                encodings.push(encoded_layout.clone());
                Self::collect_many(fields, encodings);
            }
            Self::Call { args, .. }
            | Self::TailCall { args, .. }
            | Self::ContinuationTailCall { args, .. } => Self::collect_many(args, encodings),
            Self::InvokeClosure { callee, args, .. } => {
                callee.collect_managed_encodings(encodings);
                Self::collect_many(args, encodings);
            }
            Self::InvokeClosureThen {
                callee,
                args,
                values,
                ..
            } => {
                callee.collect_managed_encodings(encodings);
                Self::collect_many(args, encodings);
                Self::collect_many(values, encodings);
            }
            Self::CallThen { args, values, .. } => {
                Self::collect_many(args, encodings);
                Self::collect_many(values, encodings);
            }
            Self::Neg(value)
            | Self::FloatNeg(value)
            | Self::FloatFloor(value)
            | Self::FloatCeil(value)
            | Self::Reraise(value)
            | Self::IntToFloat(value)
            | Self::Not(value) => value.collect_managed_encodings(encodings),
            Self::Binary { left, right, .. } => {
                left.collect_managed_encodings(encodings);
                right.collect_managed_encodings(encodings);
            }
            Self::Let { bindings, body } => {
                Self::collect_many(bindings, encodings);
                body.collect_managed_encodings(encodings);
            }
            Self::If { clauses } => {
                for (condition, body) in clauses {
                    condition.collect_managed_encodings(encodings);
                    body.collect_managed_encodings(encodings);
                }
            }
            Self::Try {
                protected,
                success,
                failure,
                cleanup,
            } => {
                protected.collect_managed_encodings(encodings);
                success.collect_managed_encodings(encodings);
                failure.collect_managed_encodings(encodings);
                Self::collect_many(cleanup, encodings);
            }
            Self::Suspend {
                arguments, values, ..
            } => {
                Self::collect_many(arguments, encodings);
                Self::collect_many(values, encodings);
            }
            Self::Unit
            | Self::Int(_)
            | Self::Float(_)
            | Self::Bool(_)
            | Self::AtomLiteral(_)
            | Self::Param(_) => {}
        }
    }

    /// Appends managed descriptors from an ordered expression sequence.
    fn collect_many(expressions: &[Self], encodings: &mut Vec<Arc<[u8]>>) {
        for expression in expressions {
            expression.collect_managed_encodings(encodings);
        }
    }
}

/// VM-owned operation emitted when native code suspends.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeTransitionOperation {
    Debug,
    Identity,
    Yield,
    Send,
    SendTyped,
    Receive,
    ReceiveTyped,
    Spawn,
    SpawnDetached,
    Timer,
    Link,
    Unlink,
    Monitor,
    Demonitor,
    Resource,
    ResourceRelease,
    Cancellation,
    Failure,
    /// Terminal failure carrying one checked existential error envelope.
    FailureTyped,
    Scheduling,
    /// One declared asynchronous capability request serviced outside the shard.
    Capability,
    /// Actor-local supervision admission and inspection serviced by the VM.
    Supervision,
    /// Typed receive with a cursor or a specific queued message identity.
    ReceiveSelected,
}

/// Arithmetic and comparison operations in the native scalar profile.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeBinaryOperator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    BitAnd,
    BitXor,
    BitOr,
    ShiftLeft,
    ShiftRight,
    Equal,
    NotEqual,
    LessThan,
    LessThanOrEqual,
    GreaterThan,
    GreaterThanOrEqual,
}

// Persist descriptors through their checked runtime encoding. Decoding goes
// through layout validation, never through private runtime representation.
mod descriptor {
    use super::*;
    use crate::runtime::native_image::managed::{decode_aggregate_layout, encode_aggregate_layout};

    pub(super) fn serialize<S: serde::Serializer>(
        value: &ManagedAggregateDescriptor,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let encoded = encode_aggregate_layout(value)
            .map_err(|_| serde::ser::Error::custom("invalid layout"))?;
        encoded_bytes::serialize(&encoded, serializer)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<ManagedAggregateDescriptor>, D::Error> {
        let encoded = encoded_bytes::deserialize(deserializer)?;
        decode_aggregate_layout(&encoded)
            .map(Arc::new)
            .map_err(|_| serde::de::Error::custom("invalid layout"))
    }
}

pub(super) mod encoded_bytes {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::Deserialize;

    pub(in crate::compiler::native_ir) fn serialize<S: serde::Serializer>(
        value: &[u8],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(value))
    }

    pub(in crate::compiler::native_ir) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<[u8]>, D::Error> {
        STANDARD
            .decode(<&str>::deserialize(deserializer)?)
            .map(Arc::from)
            .map_err(serde::de::Error::custom)
    }
}
