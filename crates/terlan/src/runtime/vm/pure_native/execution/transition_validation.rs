//! Scheduler transition argument validation.

use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::native_image::mailbox_type::{
    MailboxType, SELECT_WORDS, SEND_WORDS, TYPE_WORDS,
};

use super::validate_capability_arguments;

pub(crate) fn validate_transition_arguments(
    operation: &TvmTransitionOperation,
    arguments: &[i64],
) -> Result<(), String> {
    match operation {
        TvmTransitionOperation::FailureTyped => match arguments {
            [word] if u64::from_ne_bytes(word.to_ne_bytes()) >> 32 != 0 => Ok(()),
            _ => Err("error[pure_native_effect_failure]: expected one managed error envelope".to_string()),
        },
        TvmTransitionOperation::Debug if arguments.is_empty() => Ok(()),
        TvmTransitionOperation::Debug => Err(
            "error[pure_native_transition_arguments]: Debug expects no arguments".to_string(),
        ),
        TvmTransitionOperation::Identity if arguments.is_empty() => Ok(()),
        TvmTransitionOperation::Identity => Err(
            "error[pure_native_transition_arguments]: Identity expects no arguments".to_string(),
        ),
        TvmTransitionOperation::Yield if arguments.is_empty() => Ok(()),
        TvmTransitionOperation::Yield => Err(
            "error[pure_native_transition_arguments]: Yield transition must not carry operation arguments"
                .to_string(),
        ),
        TvmTransitionOperation::Send if !matches!(arguments.len(), 2 | SEND_WORDS) => Err(format!(
            "error[pure_native_transition_arguments]: Send transition requires 2 scalar or {SEND_WORDS} typed arguments, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Send if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Send recipient must be a positive process identity"
                .to_string(),
        ),
        TvmTransitionOperation::Send if arguments.len() == SEND_WORDS => {
            MailboxType::decode(&arguments[1..=TYPE_WORDS]).map(|_| ())
        }
        TvmTransitionOperation::Send => Ok(()),
        TvmTransitionOperation::Receive if arguments.is_empty() => Ok(()),
        TvmTransitionOperation::Receive if matches!(arguments.len(), TYPE_WORDS | SELECT_WORDS) => {
            crate::runtime::vm::process::receive::TypedReceive::decode(arguments).map(|_| ())
        }
        TvmTransitionOperation::Receive => Err(format!(
            "error[pure_native_transition_arguments]: Receive transition requires 0 scalar, {TYPE_WORDS} typed or {SELECT_WORDS} selective arguments, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Spawn | TvmTransitionOperation::SpawnDetached if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Spawn transition requires one native entry identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Spawn | TvmTransitionOperation::SpawnDetached if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Spawn entry must be a positive native identity"
                .to_string(),
        ),
        TvmTransitionOperation::Spawn | TvmTransitionOperation::SpawnDetached => Ok(()),
        TvmTransitionOperation::Timer if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Timer transition requires one positive delay, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Timer if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Timer delay must be positive".to_string(),
        ),
        TvmTransitionOperation::Timer => Ok(()),
        TvmTransitionOperation::Link if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Link transition requires one positive peer identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Link if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Link peer must be a positive process identity"
                .to_string(),
        ),
        TvmTransitionOperation::Link => Ok(()),
        TvmTransitionOperation::Unlink if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Unlink transition requires one positive peer identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Unlink if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Unlink peer must be a positive process identity"
                .to_string(),
        ),
        TvmTransitionOperation::Unlink => Ok(()),
        TvmTransitionOperation::Monitor if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Monitor transition requires one positive target identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Monitor if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Monitor target must be a positive process identity"
                .to_string(),
        ),
        TvmTransitionOperation::Monitor => Ok(()),
        TvmTransitionOperation::Demonitor if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Demonitor transition requires one positive monitor identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Demonitor if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Demonitor reference must be positive"
                .to_string(),
        ),
        TvmTransitionOperation::Demonitor => Ok(()),
        TvmTransitionOperation::Resource if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Resource transition requires one positive kind tag, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Resource if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Resource kind tag must be positive"
                .to_string(),
        ),
        TvmTransitionOperation::Resource => Ok(()),
        TvmTransitionOperation::ResourceRelease if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: ResourceRelease transition requires one positive resource identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::ResourceRelease if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: resource identity must be positive"
                .to_string(),
        ),
        TvmTransitionOperation::ResourceRelease => Ok(()),
        TvmTransitionOperation::Cancellation if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Cancellation transition requires one positive target identity, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Cancellation if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Cancellation target must be a positive process identity"
                .to_string(),
        ),
        TvmTransitionOperation::Cancellation => Ok(()),
        TvmTransitionOperation::Failure if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Failure transition requires one positive failure code, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Failure if arguments[0] <= 0 => Err(
            "error[pure_native_transition_arguments]: Failure code must be positive".to_string(),
        ),
        TvmTransitionOperation::Failure => Ok(()),
        TvmTransitionOperation::Scheduling if arguments.len() != 1 => Err(format!(
            "error[pure_native_transition_arguments]: Scheduling transition requires one class tag, received {} arguments",
            arguments.len()
        )),
        TvmTransitionOperation::Scheduling if !(1..=3).contains(&arguments[0]) => Err(
            "error[pure_native_transition_arguments]: Scheduling class tag must be 1, 2, or 3"
                .to_string(),
        ),
        TvmTransitionOperation::Scheduling => Ok(()),
        TvmTransitionOperation::Capability | TvmTransitionOperation::Supervision => Ok(validate_capability_arguments(arguments)?),
    }
}
