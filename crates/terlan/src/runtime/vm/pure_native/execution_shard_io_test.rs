//! Typed I/O wakes cannot complete a VM-owned mailbox operation.

use super::*;
use crate::runtime::native_image::control::{RECEIVE_ACCEPT, RECEIVE_INSPECT, RECEIVE_NEXT_ID};

/// Typed external-I/O backend used to test generation-fenced completions.
#[derive(Debug, Default)]
struct TypedIoEpochBackend {
    cursor: Option<(i64, i64)>,
    refined: bool,
}

impl NativeImageBackend for TypedIoEpochBackend {
    fn call_frame(
        &mut self,
        context: &mut crate::runtime::vm::pure_native::PureNativeExecutionContext<'_>,
        request_id: u64,
        _export_id: u64,
        _args: &[ReplValue],
    ) -> Result<TvmControlFrame, String> {
        use crate::runtime::native_image::{managed::SemanticTypeId, MailboxType};
        let mailbox = if self.refined {
            MailboxType::for_source(
                TvmBoundaryType::Int,
                SemanticTypeId::from_canonical("Process[Int]").unwrap(),
            )
            .unwrap()
        } else {
            TvmBoundaryType::Int.into()
        };
        let mut arguments = mailbox.transition_words().to_vec();
        if let Some((action, cursor)) = self.cursor {
            arguments.extend([action, context.owner_id() as i64, cursor]);
        }
        Ok(TvmControlFrame::Transition {
            request_id,
            owner_id: context.owner_id(),
            continuation_id: 31,
            operation: TvmTransitionOperation::Receive,
            arguments,
            values: Vec::new(),
        })
    }

    fn resume_frame(
        &mut self,
        context: &mut crate::runtime::vm::pure_native::PureNativeExecutionContext<'_>,
        request_id: u64,
        continuation_id: u64,
        values: Vec<i64>,
    ) -> Result<TvmControlFrame, String> {
        if continuation_id != 31 || values != [42] {
            return Err("unexpected typed I/O resume".to_string());
        }
        Ok(TvmControlFrame::Success {
            request_id,
            owner_id: context.owner_id(),
            value: 1,
        })
    }

    fn shutdown(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn shutdown_owner(
        &mut self,
        context: &mut crate::runtime::vm::pure_native::PureNativeExecutionContext<'_>,
    ) -> Result<(), String> {
        let owner_id = context.owner_id();
        context.managed().release_owner(owner_id);
        Ok(())
    }

    fn fork_box(&self) -> Result<Box<dyn NativeImageBackend>, String> {
        Ok(Box::new(Self {
            cursor: self.cursor,
            refined: self.refined,
        }))
    }
}

/// Creates one typed-I/O image whose local identities repeat after recovery.
pub(super) fn typed_io_epoch_boundary(image_identity: &str, digest: u8) -> PureNativeBoundary {
    PureNativeBoundary {
        artifact: Some(ResolvedPureArtifact {
            image_identity: image_identity.to_string(),
            descriptor_digest: [digest; 32],
            exports: vec![PureNativeExportSpec {
                id: 17,
                module: "local.TypedIo".to_string(),
                function: "wait".to_string(),
                arity: 0,
                parameters: Vec::new(),
                result: TvmBoundaryType::Bool,
            }],
            continuations: vec![TvmContinuationDescriptor {
                id: 31,
                parameters: vec![TvmBoundaryType::Int],
                results: vec![TvmBoundaryType::Bool],
            }]
            .into(),
        }),
        backend: Some(Box::<TypedIoEpochBackend>::default()),
        call_cache: None,
    }
}

#[test]
fn external_wakes_cannot_skip_mailbox_selection() {
    for (cursor, refined) in [
        (None, false),
        (None, true),
        (Some((RECEIVE_NEXT_ID, 0)), false),
        (Some((RECEIVE_INSPECT, 1)), false),
        (Some((RECEIVE_ACCEPT, 1)), false),
    ] {
        let mut image = typed_io_epoch_boundary("typed-mailbox", 13);
        image.backend = Some(Box::new(TypedIoEpochBackend { cursor, refined }));
        let mut shard = PureNativeExecutionShard::with_boundary(image);
        let (owner, execution) = shard.begin_call("local.TypedIo.wait", &[]).unwrap();
        let PureNativeExecution::Suspended(receive) = execution else {
            panic!("expected a suspended receive");
        };
        let wait = shard.io_wait(owner, &receive).unwrap();
        let result = shard.resume_io_call(owner, *receive, wait.wake(ReplValue::Int(42)));
        if cursor.is_none() && !refined {
            assert!(matches!(
                result.unwrap(),
                PureNativeExecution::Complete(ReplValue::Bool(true))
            ));
            shard.finish_completed_call(owner).unwrap();
        } else {
            let error = result
                .expect_err("an external value must not stand in for typed mailbox selection");
            assert!(error.contains("pure_native_io.mailbox"), "{error}");
        }
        assert!(shard.actors().processes().get(owner).is_none());
    }
}
