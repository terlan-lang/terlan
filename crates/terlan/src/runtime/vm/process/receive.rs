//! Native mailbox cursor operations. A cursor names a message, never a queue offset.
use super::{VmMessage, VmMessagePriority, VmProcess};
use crate::runtime::native_image::{
    control::{RECEIVE_ACCEPT, RECEIVE_INSPECT, RECEIVE_NEXT_ID},
    mailbox_type::TYPE_WORDS,
    MailboxType, TvmBoundaryType,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiveAction {
    First,
    Next(u64),
    Inspect(u64),
    Accept(u64),
}

/// Checked transition metadata shared by continuation admission and execution.
pub(crate) struct TypedReceive {
    pub(crate) payload: MailboxType,
    pub(crate) action: ReceiveAction,
    owner: Option<u64>,
}

impl TypedReceive {
    pub(crate) fn decode(words: &[i64]) -> Result<Self, String> {
        let (metadata, selector) = words
            .split_at_checked(TYPE_WORDS)
            .ok_or("error[pure_native_transition_arguments]: missing mailbox type")?;
        let (owner, action) = match selector {
            [] => (None, ReceiveAction::First),
            [mode, owner, id] if *owner > 0 => {
                let action = match *mode {
                    RECEIVE_NEXT_ID if *id >= 0 => ReceiveAction::Next(*id as u64),
                    RECEIVE_INSPECT if *id > 0 => ReceiveAction::Inspect(*id as u64),
                    RECEIVE_ACCEPT if *id > 0 => ReceiveAction::Accept(*id as u64),
                    _ => {
                        return Err(
                            "error[pure_native_transition_arguments]: invalid mailbox cursor"
                                .into(),
                        )
                    }
                };
                (Some(*owner as u64), action)
            }
            _ => {
                return Err(
                    "error[pure_native_transition_arguments]: invalid typed receive frame".into(),
                )
            }
        };
        Ok(Self {
            payload: MailboxType::decode(metadata)?,
            owner,
            action,
        })
    }

    pub(crate) fn result(self) -> TvmBoundaryType {
        match self.action {
            ReceiveAction::Next(_) => TvmBoundaryType::Int,
            _ => self.payload.storage().clone(),
        }
    }

    pub(crate) fn check_owner(&self, actor: u64) -> Result<(), String> {
        if self.owner.is_some_and(|owner| owner != actor) {
            return Err("error[pure_native_owner]: cannot inspect another actor's mailbox".into());
        }
        Ok(())
    }
}

impl VmProcess {
    /// Typed traffic is ordinary FIFO. Skip the priority prefix and binary-search
    /// the monotonically increasing identities, including after a nested receive.
    pub(crate) fn mailbox_after(&self, cursor: u64) -> impl Iterator<Item = &VmMessage> {
        let start = self
            .mailbox
            .partition_point(|m| m.priority == VmMessagePriority::Priority || m.id <= cursor);
        self.mailbox.range(start..)
    }
}
