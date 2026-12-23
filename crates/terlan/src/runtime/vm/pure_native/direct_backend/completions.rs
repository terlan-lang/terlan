//! Decode and unwind caller-owned continuation frames.

use super::{
    PendingNativeCompletionFrame, PendingNativeCompletions, TvmBoundaryType,
    TvmContinuationDescriptor, TVM_COMPLETION_HANDLER,
};

/// Failure unwinds ordinary callers up to the nearest protected frame.
/// Removing the frame before dispatch prevents a handler catching itself.
pub(super) fn take_completion(
    stack: &mut PendingNativeCompletions,
    failed: bool,
) -> Option<(PendingNativeCompletionFrame, u64)> {
    while let Some(frame) = stack.pop_front() {
        if !failed {
            let target = frame.continuation_id;
            return Some((frame, target));
        }
        if let Some(target) = frame.failure_id {
            return Some((frame, target));
        }
    }
    None
}

pub(super) fn validate_handler(
    success: &TvmContinuationDescriptor,
    handler: &TvmContinuationDescriptor,
) -> Result<(), String> {
    let compatible = matches!(
        (success.parameters.split_last(), handler.parameters.split_last()),
        (Some((_, left)), Some((TvmBoundaryType::Int, right))) if left == right
    );
    if !compatible || success.results != handler.results || success.id == handler.id {
        return Err(format!(
            "error[execution_shard.completion_shape]: handler {} disagrees with completion {}",
            handler.id, success.id
        ));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct EncodedCompletion {
    pub(super) completion_id: u64,
    pub(super) failure_id: Option<u64>,
    pub(super) captures: Vec<i64>,
}

/// Decodes append-only completion trailers into innermost-first VM frames.
pub(super) fn decode_completion_frame_words(
    mut words: Vec<i64>,
) -> Result<Vec<EncodedCompletion>, String> {
    let mut reversed = Vec::new();
    while !words.is_empty() {
        let failure_id = if words.last() == Some(&TVM_COMPLETION_HANDLER) {
            words.pop();
            let id = words.pop().ok_or_else(|| {
                "error[execution_shard.completion_frame]: missing handler identity".to_string()
            })?;
            Some(u64::from_ne_bytes(id.to_ne_bytes()))
        } else {
            None
        };
        let capture_count = usize::try_from(words.pop().ok_or_else(|| {
            "error[execution_shard.completion_frame]: missing capture count".to_string()
        })?)
        .map_err(|_| {
            "error[execution_shard.completion_frame]: negative capture count".to_string()
        })?;
        let completion_word = words.pop().ok_or_else(|| {
            "error[execution_shard.completion_frame]: missing completion identity".to_string()
        })?;
        let completion_id = u64::from_ne_bytes(completion_word.to_ne_bytes());
        if words.len() < capture_count {
            return Err("error[execution_shard.completion_frame]: truncated captures".to_string());
        }
        let capture_start = words.len() - capture_count;
        reversed.push(EncodedCompletion {
            completion_id,
            failure_id,
            captures: words.split_off(capture_start),
        });
    }
    reversed.reverse();
    Ok(reversed)
}
