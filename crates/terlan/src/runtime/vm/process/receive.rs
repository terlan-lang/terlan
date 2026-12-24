//! Native mailbox cursor operations. A cursor names a message, never a queue offset.
use super::{VmMessage, VmMessagePriority, VmProcess};
use crate::runtime::native_image::{
    control::{RECEIVE_ACCEPT, RECEIVE_FROM_MONITOR, RECEIVE_INSPECT, RECEIVE_NEXT_ID},
    mailbox_type::TYPE_WORDS,
    MailboxType, TvmBoundaryType,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiveAction {
    First,
    Next(u64),
    Monitored { monitor: u64, cursor: u64 },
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
            [RECEIVE_FROM_MONITOR, monitor, cursor] if *monitor > 0 && *cursor >= 0 => (
                None,
                ReceiveAction::Monitored {
                    monitor: *monitor as u64,
                    cursor: *cursor as u64,
                },
            ),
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
            ReceiveAction::Next(_) | ReceiveAction::Monitored { .. } => TvmBoundaryType::Int,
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

impl VmMessage {
    /// Only system deliveries can complete an observer's monitor. A typed
    /// user tuple with the same spelling must remain ordinary traffic.
    pub(crate) fn completes_monitor(&self, monitor: u64) -> bool {
        self.mailbox_type.is_none()
            && self.accounted_bytes == 0
            && crate::runtime::vm::failure::monitor_down_target(&self.payload, monitor)
                == Some(self.sender.as_u64())
    }
}

impl VmProcess {
    /// A target can exit between publication and selection. Its queued
    /// completion proves the sender even after the active monitor is gone.
    pub(crate) fn monitored_candidate(
        &self,
        active: Option<super::VmProcessId>,
        monitor: u64,
        cursor: u64,
        payload: &MailboxType,
        scanned: &mut u64,
    ) -> Result<i64, String> {
        let completion = if active.is_none() {
            self.mailbox.iter().find(|message| {
                *scanned += 1;
                message.completes_monitor(monitor)
            })
        } else {
            None
        };
        let Some(sender) = active.or_else(|| completion.map(|m| m.sender)) else {
            return Ok(-1);
        };
        for message in self.mailbox_after(cursor) {
            *scanned += 1;
            if completion.is_some_and(|down| message.id >= down.id) {
                break;
            }
            if message.sender == sender && message.mailbox_type.as_ref() == Some(payload) {
                return i64::try_from(message.id)
                    .map_err(|_| "mailbox identity exceeds native Int".into());
            }
        }
        Ok(if completion.is_some() { -1 } else { 0 })
    }

    /// Typed traffic is ordinary FIFO. Skip the priority prefix and binary-search
    /// the monotonically increasing identities, including after a nested receive.
    pub(crate) fn mailbox_after(&self, cursor: u64) -> impl Iterator<Item = &VmMessage> {
        let start = self
            .mailbox
            .partition_point(|m| m.priority == VmMessagePriority::Priority || m.id <= cursor);
        self.mailbox.range(start..)
    }
}
