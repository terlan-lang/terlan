//! Typed CoreIR process-transition recognition for direct AOT lowering.

use crate::runtime::native_image::control::tcp::Operation as Tcp;
use crate::terlan_typeck::{
    CoreExpr, CoreIntrinsicId, CorePrimitiveIntrinsic, CoreType,
};

use super::{expression::native_type, NativeTransitionOperation, NativeType};

pub(super) use crate::runtime::native_image::control::{
    TVM_SQL_CAPABILITY_PREFIX_WORDS as SQL_CAPABILITY_PREFIX_WORDS,
    TVM_SQL_CAPABILITY_TAG as SQL_CAPABILITY_TAG,
    TVM_TARGETED_SQL_CAPABILITY_TAG as TARGETED_SQL_CAPABILITY_TAG,
};

type Transition = (NativeTransitionOperation, Vec<CoreExpr>, Option<NativeType>);

/// Admission and lowering share the same fallible checks. Only lowering needs
/// owned operands. Never put an arity, type or capability check in the builder.
#[derive(Clone, Copy)]
enum Frame {
    Inspect,
    Emit,
}

impl Frame {
    fn arguments(self, build: impl FnOnce() -> Vec<CoreExpr>) -> Vec<CoreExpr> {
        match self {
            Self::Inspect => Vec::new(),
            Self::Emit => build(),
        }
    }
}

pub(super) fn is_process_transition(expr: &CoreExpr) -> bool {
    transition(expr, Frame::Inspect).is_some()
}

pub(super) fn process_transition(expr: &CoreExpr) -> Option<Transition> {
    transition(expr, Frame::Emit)
}

fn transition(expr: &CoreExpr, frame: Frame) -> Option<Transition> {
    if matches!(expr, CoreExpr::SqlQuery { .. }) {
        return sql_query_transition(frame, expr);
    }
    let CoreExpr::Intrinsic(call) = expr else {
        return None;
    };
    match &call.id {
        CoreIntrinsicId::VmEffectFail if call.args.len() == 1 => Some((
            NativeTransitionOperation::FailureTyped,
            frame.arguments(|| call.args.clone()),
            None,
        )),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmDebuggerBreak)
            if call.args.is_empty() =>
        {
            Some((NativeTransitionOperation::Debug, Vec::new(), None))
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessYield)
            if call.args.is_empty() =>
        {
            Some((NativeTransitionOperation::Yield, Vec::new(), None))
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSendInt)
            if call.args.len() == 2 =>
        {
            Some((
                NativeTransitionOperation::Send,
                frame.arguments(|| call.args.clone()),
                None,
            ))
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSendString) => {
            typed_send_transition(frame, call, NativeType::StringRef)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSendBytes) => {
            typed_send_transition(frame, call, NativeType::BytesRef)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessReceiveInt)
            if call.args.is_empty() =>
        {
            Some((
                NativeTransitionOperation::Receive,
                Vec::new(),
                Some(NativeType::Int),
            ))
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessReceiveString) => {
            typed_receive_transition(frame, call, NativeType::StringRef)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessReceiveBytes) => {
            typed_receive_transition(frame, call, NativeType::BytesRef)
        }
        CoreIntrinsicId::VmProcessSendMessage(value_type) => {
            typed_send_transition(frame, call, NativeType::from_core(value_type)?)
        }
        CoreIntrinsicId::VmProcessReceiveMessage(value_type) => {
            typed_receive_transition(frame, call, NativeType::from_core(value_type)?)
        }
        CoreIntrinsicId::VmProcessCurrent(_) if call.args.is_empty() => Some((
            NativeTransitionOperation::Identity,
            Vec::new(),
            Some(NativeType::Int),
        )),
        CoreIntrinsicId::VmProcessSpawn(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Spawn,
            frame.arguments(|| call.args.clone()),
            Some(NativeType::Int),
        )),
        CoreIntrinsicId::VmProcessSpawnDetached(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::SpawnDetached,
            frame.arguments(|| call.args.clone()),
            Some(NativeType::Int),
        )),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessSleep)
            if call.args.len() == 1 =>
        {
            Some((
                NativeTransitionOperation::Timer,
                frame.arguments(|| call.args.clone()),
                None,
            ))
        }
        CoreIntrinsicId::VmProcessLink(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Link,
            frame.arguments(|| call.args.clone()),
            None,
        )),
        CoreIntrinsicId::VmProcessUnlink(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Unlink,
            frame.arguments(|| call.args.clone()),
            Some(NativeType::Bool),
        )),
        CoreIntrinsicId::VmProcessMonitor(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Monitor,
            frame.arguments(|| call.args.clone()),
            Some(NativeType::Int),
        )),
        CoreIntrinsicId::VmProcessDemonitor(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Demonitor,
            frame.arguments(|| call.args.clone()),
            Some(NativeType::Bool),
        )),
        CoreIntrinsicId::VmProcessCancel(_) if call.args.len() == 1 => Some((
            NativeTransitionOperation::Cancellation,
            frame.arguments(|| call.args.clone()),
            None,
        )),
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmProcessFail)
            if call.args.len() == 1 =>
        {
            Some((
                NativeTransitionOperation::Failure,
                frame.arguments(|| call.args.clone()),
                None,
            ))
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpListen) => {
            tcp_call(frame, call, Tcp::TcpListen)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpListenWithBacklog) => {
            tcp_call(frame, call, Tcp::TcpListenWithBacklog)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpAccept) => {
            tcp_call(frame, call, Tcp::TcpAccept)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpConnect) => {
            tcp_call(frame, call, Tcp::TcpConnect)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpSend) => {
            tcp_call(frame, call, Tcp::TcpSend)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpReceive) => {
            tcp_call(frame, call, Tcp::TcpReceive)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpClose) => {
            tcp_call(frame, call, Tcp::TcpClose)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpCloseListener) => {
            tcp_call(frame, call, Tcp::TcpCloseListener)
        }
        CoreIntrinsicId::Primitive(CorePrimitiveIntrinsic::VmTcpLocalPort) => {
            tcp_call(frame, call, Tcp::TcpLocalPort)
        }
        CoreIntrinsicId::NativeOperation {
            operation,
            parameter_types,
        } => native_operation_transition(frame, call, operation, parameter_types),
        _ => None,
    }
}

/// Lowers one checked SQL form into a VM-owned asynchronous capability frame.
///
/// Parameter values remain as CoreIR here. Yield lowering has the complete
/// lexical type environment and expands each value to its exact three-word
/// boundary type plus value word before Cranelift emission.
fn sql_query_transition(frame: Frame, expr: &CoreExpr) -> Option<Transition> {
    let CoreExpr::SqlQuery {
        row_type,
        bound_sql,
        parameters,
        has_target,
        query_kind,
        transaction_requirement,
        cardinality,
        result_type,
        result_core_type,
        projection_fields,
    } = expr
    else {
        return None;
    };
    let result = native_type(Some(result_core_type), result_type)?;
    let arguments = frame.arguments(|| {
        let tag = if *has_target {
            TARGETED_SQL_CAPABILITY_TAG
        } else {
            SQL_CAPABILITY_TAG
        };
        let mut arguments = vec![CoreExpr::Int(tag)];
        arguments.extend(typed_transition_metadata(result));
        arguments.extend([
            CoreExpr::Binary(format!("{row_type:?}")),
            CoreExpr::Binary(format!("{bound_sql:?}")),
            CoreExpr::Binary(format!("{query_kind:?}")),
            CoreExpr::Binary(format!("{transaction_requirement:?}")),
            CoreExpr::Binary(format!("{cardinality:?}")),
            // Writes without RETURNING have no elements to infer the ABI list type from.
            CoreExpr::Cast {
                expr: Box::new(CoreExpr::List(
                    projection_fields
                        .iter()
                        .map(|field| CoreExpr::Binary(format!("{field:?}")))
                        .collect(),
                )),
                target_type: CoreType::List(Box::new(CoreType::String)),
            },
            CoreExpr::Int(parameters.len() as i64),
        ]);
        debug_assert_eq!(arguments.len(), SQL_CAPABILITY_PREFIX_WORDS);
        arguments.extend(parameters.iter().cloned());
        arguments
    });
    Some((
        NativeTransitionOperation::Capability,
        arguments,
        Some(result),
    ))
}

/// Lowers one compiler-native declaration into a typed package-capability frame.
fn native_operation_transition(
    frame: Frame,
    call: &crate::terlan_typeck::CoreIntrinsicCall,
    operation: &str,
    parameter_types: &[crate::terlan_typeck::CoreType],
) -> Option<Transition> {
    if call.args.len() != parameter_types.len() {
        return None;
    }
    let operation = super::json_read::operation(operation, &call.return_type)?;
    let result = NativeType::from_core(&call.return_type)?;
    let parameter_native_types = parameter_types
        .iter()
        .map(NativeType::from_core)
        .collect::<Option<Vec<_>>>()?;
    let alternatives = parameter_types
        .iter()
        .map(|ty| match ty {
            CoreType::Union(variants)
                if variants.len() > 1
                    && variants.len() <= 16
                    && !super::union_values::is_boxed(ty)
                    && variants
                        .iter()
                        .all(|variant| matches!(variant, CoreType::Struct { .. })) =>
            {
                variants
                    .iter()
                    .map(NativeType::from_core)
                    .collect::<Option<Vec<_>>>()
            }
            _ => Some(Vec::new()),
        })
        .collect::<Option<Vec<_>>>()?;
    let arguments = frame.arguments(|| {
        let union_frame = alternatives.iter().any(|variants| !variants.is_empty());
        let tag = if union_frame {
            crate::runtime::native_image::control::package_union::TAG
        } else {
            7
        };
        let mut arguments = vec![CoreExpr::Int(tag)];
        arguments.extend(typed_transition_metadata(result));
        arguments.push(CoreExpr::Binary(format!("{operation:?}")));
        arguments.push(CoreExpr::Int(call.args.len() as i64));
        if union_frame {
            arguments.push(CoreExpr::Int(0));
        }
        for (((argument, core_type), native_type), variants) in call
            .args
            .iter()
            .zip(parameter_types)
            .zip(parameter_native_types)
            .zip(alternatives)
        {
            if union_frame {
                let variants = if variants.is_empty() {
                    vec![native_type]
                } else {
                    variants
                };
                arguments.push(CoreExpr::Int(variants.len() as i64));
                for variant in variants {
                    arguments.extend(typed_transition_metadata(variant));
                }
            } else {
                arguments.extend(typed_transition_metadata(native_type));
            }
            arguments.push(CoreExpr::Cast {
                expr: Box::new(argument.clone()),
                target_type: core_type.clone(),
            });
        }
        if union_frame {
            arguments[6] = CoreExpr::Int(arguments.len() as i64);
        }
        arguments
    });
    Some((
        if operation.starts_with(terlan_runtime_abi::SUPERVISION_OPERATION_PREFIX) {
            NativeTransitionOperation::Supervision
        } else {
            NativeTransitionOperation::Capability
        },
        arguments,
        Some(result),
    ))
}

fn tcp_call(
    frame: Frame,
    call: &crate::terlan_typeck::CoreIntrinsicCall,
    operation: Tcp,
) -> Option<Transition> {
    let arity = operation.arguments().len();
    let result = NativeType::from_core(&call.return_type)?;
    (call.args.len() == arity).then(|| {
        let arguments = frame.arguments(|| {
            let mut arguments = vec![CoreExpr::Int(operation as i64)];
            arguments.extend(typed_transition_metadata(result));
            arguments.extend(call.args.iter().cloned());
            arguments
        });
        (
            NativeTransitionOperation::Capability,
            arguments,
            Some(result),
        )
    })
}

/// Keep the physical layout for transport, even when multiple source
/// contracts use that layout (e.g. Iterator[T] and List[T]).
fn mailbox_metadata(
    call: &crate::terlan_typeck::CoreIntrinsicCall,
    native_type: NativeType,
) -> Option<crate::runtime::native_image::MailboxType> {
    use crate::runtime::native_image::{managed::SemanticTypeId, MailboxType};
    let storage = native_type.boundary_type();
    let mailbox = match &call.id {
        CoreIntrinsicId::VmProcessSendMessage(value)
        | CoreIntrinsicId::VmProcessReceiveMessage(value) => match mailbox_contract(value) {
            Some(contract) => {
                let id = SemanticTypeId::from_canonical(&contract).ok()?;
                if matches!(native_type, NativeType::ManagedRef(layout) if layout == id) {
                    MailboxType::from(storage)
                } else {
                    MailboxType::for_source(storage, id)?
                }
            }
            None => MailboxType::from(storage),
        },
        _ => MailboxType::from(storage),
    };
    Some(mailbox)
}

fn mailbox_words(
    mailbox: crate::runtime::native_image::MailboxType,
) -> impl Iterator<Item = CoreExpr> {
    mailbox.transition_words().into_iter().map(CoreExpr::Int)
}

/// Only the built-in scalar protocols are identified by their carrier alone.
fn mailbox_contract(value: &CoreType) -> Option<String> {
    use super::standard_abi;
    let canonical = match value {
        CoreType::Int
        | CoreType::Float
        | CoreType::Bool
        | CoreType::String
        | CoreType::Binary
        | CoreType::Atom => return None,
        CoreType::Named(name)
            if standard_abi::bytes(name)
                || standard_abi::binary(name)
                || CoreType::is_unit_name(name) =>
        {
            return None
        }
        CoreType::Union(variants) => CoreType::Union(super::structured_case::canonical_atom_union(
            variants.clone(),
        )),
        CoreType::Apply { constructor, args }
            if standard_abi::mailbox_handle(constructor) || standard_abi::message(constructor) =>
        {
            CoreType::Apply {
                constructor: constructor
                    .rsplit('.')
                    .next()
                    .expect("constructor")
                    .to_owned(),
                args: args.clone(),
            }
        }
        CoreType::Named(name) if standard_abi::process_scalar(name) => {
            CoreType::Named(name.rsplit('.').next().expect("name").to_owned())
        }
        _ => return Some(super::expression::managed_semantic_contract(value)),
    };
    Some(super::expression::managed_semantic_contract(&canonical))
}

/// Send the checked payload using the same metadata as every receive mode.
fn typed_send_transition(
    frame: Frame,
    call: &crate::terlan_typeck::CoreIntrinsicCall,
    native_type: NativeType,
) -> Option<Transition> {
    let [recipient, value] = call.args.as_slice() else {
        return None;
    };
    let mailbox = mailbox_metadata(call, native_type)?;
    let arguments = frame.arguments(|| {
        let mut arguments = vec![recipient.clone()];
        arguments.extend(mailbox_words(mailbox));
        arguments.push(match &call.id {
            CoreIntrinsicId::VmProcessSendMessage(value_type) => CoreExpr::Cast {
                expr: Box::new(value.clone()),
                target_type: value_type.clone(),
            },
            _ => value.clone(),
        });
        arguments
    });
    Some((NativeTransitionOperation::SendTyped, arguments, None))
}

/// Lowers one exact typed mailbox receive into its fixed transition frame.
fn typed_receive_transition(
    frame: Frame,
    call: &crate::terlan_typeck::CoreIntrinsicCall,
    native_type: NativeType,
) -> Option<Transition> {
    if let [CoreExpr::Atom(action), actor, cursor] = call.args.as_slice() {
        use crate::runtime::native_image::control::{
            RECEIVE_ACCEPT, RECEIVE_FROM_MONITOR, RECEIVE_INSPECT, RECEIVE_NEXT_ID,
        };
        let (mode, result) = match action.as_str() {
            "next_message_id" => (RECEIVE_NEXT_ID, NativeType::Int),
            "next_monitored_id" => (RECEIVE_FROM_MONITOR, NativeType::Int),
            "inspect_message" => (RECEIVE_INSPECT, native_type),
            "accept_message" => (RECEIVE_ACCEPT, native_type),
            _ => return None,
        };
        let mailbox = mailbox_metadata(call, native_type)?;
        let words = frame.arguments(|| {
            mailbox_words(mailbox)
                .chain([CoreExpr::Int(mode), actor.clone(), cursor.clone()])
                .collect()
        });
        return Some((
            NativeTransitionOperation::ReceiveSelected,
            words,
            Some(result),
        ));
    }
    if !call.args.is_empty() {
        return None;
    }
    let mailbox = mailbox_metadata(call, native_type)?;
    Some((
        NativeTransitionOperation::ReceiveTyped,
        frame.arguments(|| mailbox_words(mailbox).collect()),
        Some(native_type),
    ))
}

/// Encodes one exact native type as scalar CoreIR transition arguments.
fn typed_transition_metadata(native_type: NativeType) -> Vec<CoreExpr> {
    native_type
        .boundary_type()
        .transition_words()
        .into_iter()
        .map(CoreExpr::Int)
        .collect()
}
