//! Validation and diagnostic helpers for pure-native execution transitions.

use super::super::direct_backend::{split_continuation_types, transition_injected_type};
use crate::runtime::native_image::control::{
    tvm_fixed_capability_frame_words, TvmTransitionOperation, TVM_SQL_CAPABILITY_PREFIX_WORDS,
    TVM_SQL_CAPABILITY_TAG, TVM_TARGETED_SQL_CAPABILITY_TAG,
};
use crate::runtime::native_image::{TvmBoundaryType, TvmContinuationDescriptor};
use crate::runtime::vm::process::VmExitReason;
use crate::runtime::vm::ReplValue;
use crate::runtime::vm::VmRuntimeResult;
use crate::terlan_native_boundary::term::NativeBoundaryTerm;

use super::super::validate_continuation_captures;

/// Converts a descriptor-checked VM value into the recursively owned term
/// accepted by the capability boundary.
pub(crate) fn repl_value_to_boundary_term(value: ReplValue) -> VmRuntimeResult<NativeBoundaryTerm> {
    match value {
        ReplValue::Map(entries) => entries.into_iter().map(|(key, value)| Ok((repl_value_to_boundary_term(key)?, repl_value_to_boundary_term(value)?))).collect::<VmRuntimeResult<_>>().map(NativeBoundaryTerm::Map),
        ReplValue::Unit => Ok(NativeBoundaryTerm::Unit),
        ReplValue::Int(value) => Ok(NativeBoundaryTerm::Int(value)),
        ReplValue::Float(value) => Ok(value
            .parse::<f64>()
            .map(NativeBoundaryTerm::Float)
            .map_err(|error| format!("error[pure_native_capability_argument]: {error}"))?),
        ReplValue::Bool(value) => Ok(NativeBoundaryTerm::Bool(value)),
        ReplValue::Atom(value) => Ok(NativeBoundaryTerm::Atom(value)),
        ReplValue::String(value) => Ok(NativeBoundaryTerm::Text(value)),
        ReplValue::StringBytes(value) => Ok(std::str::from_utf8(&value)
            .map(|value| NativeBoundaryTerm::Text(value.to_string()))
            .map_err(|error| format!("error[pure_native_capability_argument]: {error}"))?),
        ReplValue::Bytes(value) => Ok(NativeBoundaryTerm::Bytes(value.to_vec())),
        ReplValue::Record { name, fields } => Ok(NativeBoundaryTerm::Record {
            name,
            fields: fields
                .into_iter()
                .map(|(name, value)| repl_value_to_boundary_term(value).map(|value| (name, value)))
                .collect::<Result<Vec<_>, _>>()?,
        }),
        ReplValue::List(values) => Ok(NativeBoundaryTerm::List(
            values
                .into_iter()
                .map(repl_value_to_boundary_term)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        ReplValue::Tuple(values) => Ok(NativeBoundaryTerm::Tuple(
            values
                .into_iter()
                .map(repl_value_to_boundary_term)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        _ => Err("error[pure_native_capability_argument]: unsupported managed value for external worker transport".into()),
    }
}

pub(super) fn native_actor_exit_error(owner_id: u64, reason: &VmExitReason) -> String {
    match reason {
        VmExitReason::Error(message) => {
            format!("error[pure_native_failure]: native actor {owner_id} failed: {message}")
        }
        VmExitReason::TypedError { .. } => format!(
            "error[pure_native_effect_failure]: native actor {owner_id} failed with a typed error"
        ),
        other => format!(
            "error[pure_native_failure]: native actor {owner_id} exited before resume: {other:?}"
        ),
    }
}

/// Validate only the transported captures. The backend injects its result
/// when resuming, using the same operation signature used to park this call.
pub(super) fn validate_transition_continuation<'a>(
    continuation: &'a TvmContinuationDescriptor,
    operation: &TvmTransitionOperation,
    arguments: &[i64],
    values: &[i64],
    compact_managed: bool,
) -> VmRuntimeResult<&'a [TvmBoundaryType]> {
    let injected = transition_injected_type(operation, arguments)?;
    let (_, captures) = split_continuation_types(injected.as_ref(), continuation)
        .map_err(|error| format!("error[pure_native_continuation_type]: {operation:?} {error}"))?;
    let mut descriptor;
    let transport = if injected.is_some() {
        descriptor = continuation.clone();
        descriptor.parameters.remove(0);
        &descriptor
    } else {
        continuation
    };
    if compact_managed {
        super::super::validate_compact_continuation_captures(transport, values)?
    } else {
        validate_continuation_captures(transport, values)?
    }
    Ok(captures)
}

pub(super) fn validate_capability_arguments(arguments: &[i64]) -> VmRuntimeResult<()> {
    if arguments.first() == Some(&crate::runtime::native_image::control::package_union::TAG) {
        return crate::runtime::native_image::control::package_union::arguments(arguments)
            .map(|_| ())
            .map_err(|error| error.to_string().into());
    }
    if arguments.first() == Some(&7) {
        if arguments.len() < 6 {
            return Err(
                "error[pure_native_capability_arguments]: package capability frame is truncated"
                    .into(),
            );
        }
        let argument_count = usize::try_from(arguments[5]).map_err(|_| {
            "error[pure_native_capability_arguments]: package argument count must be nonnegative"
                .to_string()
        })?;
        let expected = 6usize
            .checked_add(argument_count.checked_mul(4).ok_or_else(|| {
                "error[pure_native_capability_arguments]: package argument count overflow"
                    .to_string()
            })?)
            .ok_or_else(|| {
                "error[pure_native_capability_arguments]: package frame length overflow".to_string()
            })?;
        return if arguments.len() == expected {
            Ok(())
        } else {
            Err(format!(
                "error[pure_native_capability_arguments]: package capability requires {expected} words, received {}",
                arguments.len()
            ).into())
        };
    }
    if matches!(
        arguments.first(),
        Some(&TVM_SQL_CAPABILITY_TAG | &TVM_TARGETED_SQL_CAPABILITY_TAG)
    ) {
        if arguments.len() < TVM_SQL_CAPABILITY_PREFIX_WORDS {
            return Err(
                "error[pure_native_capability_arguments]: SQL capability frame is truncated".into(),
            );
        }
        let parameter_count = usize::try_from(arguments[TVM_SQL_CAPABILITY_PREFIX_WORDS - 1])
            .map_err(|_| {
                "error[pure_native_capability_arguments]: SQL parameter count must be nonnegative"
                    .to_string()
            })?;
        if arguments[0] == TVM_TARGETED_SQL_CAPABILITY_TAG && parameter_count == 0 {
            return Err("error[pure_native_capability_arguments]: missing SQL receiver".into());
        }
        let expected = TVM_SQL_CAPABILITY_PREFIX_WORDS
            .checked_add(parameter_count.checked_mul(4).ok_or_else(|| {
                "error[pure_native_capability_arguments]: SQL parameter count overflow".to_string()
            })?)
            .ok_or_else(|| {
                "error[pure_native_capability_arguments]: SQL frame length overflow".to_string()
            })?;
        if arguments.len() != expected {
            return Err(format!(
                "error[pure_native_capability_arguments]: SQL capability requires {expected} words, received {}",
                arguments.len()
            ).into());
        }
        for index in 0..parameter_count {
            let offset = TVM_SQL_CAPABILITY_PREFIX_WORDS + index * 4;
            TvmBoundaryType::from_transition_words(&arguments[offset..offset + 3]).map_err(
                |error| {
                    format!(
                        "error[pure_native_capability_arguments]: SQL parameter {} type: {error}",
                        index + 1
                    )
                },
            )?;
        }
        return Ok(());
    }
    let expected = match arguments.first().copied() {
        Some(tag) if tvm_fixed_capability_frame_words(tag).is_some() => {
            tvm_fixed_capability_frame_words(tag).expect("fixed capability count was checked")
        }
        Some(tag) => {
            return Err(format!(
                "error[pure_native_capability_arguments]: unknown capability tag {tag}"
            )
            .into());
        }
        None => {
            return Err("error[pure_native_capability_arguments]: missing capability tag".into());
        }
    };
    if arguments.len() == expected {
        Ok(())
    } else {
        Err(format!(
            "error[pure_native_capability_arguments]: capability tag {} requires {} payload words, received {}",
            arguments[0],
            expected - 4,
            arguments.len() - 1
        ).into())
    }
}
