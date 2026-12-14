//! Typed state is encoded before admission and never exposed via byte recovery.
use super::*;
use crate::runtime::vm::term_format::{decode_actor_state, encode_actor_state};
use sha2::{Digest, Sha256};

const CHECKSUM_BYTES: usize = 32;
const MAX_STATE_BYTES: usize = MAX_PAYLOAD_BYTES - CHECKSUM_BYTES;

pub(super) struct Binding<'a> {
    pub(super) store: &'a mut VmFileBackedPersistentActorStore,
    pub(super) actor: VmPersistentActorId,
    pub(super) schema: VmPersistentActorSchema,
    pub(super) owner: VmProcessId,
    pub(super) policy: &'a ReplValue,
    pub(super) declared_atoms: &'a [String],
}

fn invalid(message: impl Into<String>) -> VmSupervisionError {
    VmSupervisionError::new(Configuration, message)
}

impl Binding<'_> {
    pub(super) fn run(
        mut self,
        operation: &str,
        arguments: &[ReplValue],
    ) -> Result<ReplValue, VmSupervisionError> {
        let Some((ReplValue::String(identity), args)) = arguments.split_last() else {
            return Err(invalid("missing persistence type fingerprint"));
        };
        self.schema = self.schema.typed(identity).map_err(invalid)?;
        if self
            .store
            .load_snapshot(&self.actor)
            .is_some_and(|current| current.schema != self.schema)
        {
            return Err(invalid("persistent state type or schema changed"));
        }
        let capability = ReplValue::Tuple(vec![
            ReplValue::Int(self.owner.as_u64() as i64),
            ReplValue::String(self.actor.as_str().into()),
            ReplValue::String(self.schema.id.clone()),
            ReplValue::Int(self.schema.version as i64),
            ReplValue::String(identity.clone()),
        ]);
        match (operation, args) {
            ("persistence", [policy, schema])
                if policy == self.policy
                    && text(schema, "name", 0)? == self.schema.id
                    && nonnegative(schema, "version", 1)? == self.schema.version =>
            {
                Ok(capability)
            }
            ("typed_checkpoint", [binding, ReplValue::Int(sequence), state])
                if field(binding, "binding", 0)? == &capability && *sequence >= 0 =>
            {
                self.checkpoint(*sequence as u64, state)
            }
            ("typed_restore", [binding]) if field(binding, "binding", 0)? == &capability => {
                self.restore()
            }
            _ => Err(invalid(
                "invalid actor persistence binding, schema or sequence",
            )),
        }
    }

    fn checkpoint(
        &mut self,
        sequence: u64,
        state: &ReplValue,
    ) -> Result<ReplValue, VmSupervisionError> {
        let generation = self
            .store
            .load_snapshot(&self.actor)
            .map_or(Some(1), |snapshot| snapshot.generation.checked_add(1))
            .ok_or_else(|| invalid("snapshot generation exhausted"))?;
        let mut payload =
            encode_actor_state(state, self.declared_atoms, MAX_STATE_BYTES).map_err(invalid)?;
        let digest = self.checksum(generation, sequence, &payload);
        payload.extend_from_slice(&digest);
        let snapshot = VmPersistentActorSnapshot::new(
            self.actor.clone(),
            self.schema.clone(),
            generation,
            ReplValue::Bytes(payload.into()),
            Vec::new(),
            Vec::new(),
            VmPersistentActorDurability {
                resource_handles: Vec::new(),
                last_event_sequence: sequence,
            },
        )
        .map_err(invalid)?;
        match self.store.store_snapshot(snapshot) {
            VmPersistentActorStoreOutcome::SnapshotStored(_) => Ok(ReplValue::Unit),
            VmPersistentActorStoreOutcome::PersistenceFailed { reason, .. } => Err(invalid(reason)),
            _ => Err(invalid("actor checkpoint rejected by store")),
        }
    }

    fn restore(&self) -> Result<ReplValue, VmSupervisionError> {
        let Some(snapshot) = self.store.load_snapshot(&self.actor) else {
            return Ok(ReplValue::Record {
                name: "None".into(),
                fields: vec![],
            });
        };
        let ReplValue::Bytes(payload) = &snapshot.state else {
            return Err(invalid("expected a typed actor state envelope"));
        };
        if !(CHECKSUM_BYTES..=MAX_PAYLOAD_BYTES).contains(&payload.len()) {
            return Err(invalid("invalid typed actor state length"));
        }
        let (encoded, digest) = payload.split_at(payload.len() - CHECKSUM_BYTES);
        let sequence = snapshot.last_event_sequence;
        if self.checksum(snapshot.generation, sequence, encoded) != digest {
            return Err(invalid("typed actor checkpoint checksum mismatch"));
        }
        let sequence =
            i64::try_from(sequence).map_err(|_| invalid("checkpoint sequence exceeds Int"))?;
        let state =
            decode_actor_state(encoded, self.declared_atoms, MAX_STATE_BYTES).map_err(invalid)?;
        let restored = ReplValue::Tuple(vec![
            ReplValue::String(self.schema.id.clone()),
            ReplValue::Int(self.schema.version as i64),
            ReplValue::Int(sequence),
            state,
        ]);
        Ok(ReplValue::Record {
            name: "Some".into(),
            fields: vec![("value".into(), restored)],
        })
    }

    /// Bind the payload to its outer log header. This detects corruption,
    /// including accidental substitution of another valid encoded value.
    fn checksum(&self, generation: u64, sequence: u64, bytes: &[u8]) -> [u8; CHECKSUM_BYTES] {
        let mut hash = Sha256::new();
        hash.update(b"terlan/actor-state/v1");
        for part in [
            self.actor.as_str(),
            &self.schema.id,
            self.schema.state_type.as_deref().expect("typed schema"),
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        for value in [self.schema.version, generation, sequence] {
            hash.update(value.to_be_bytes());
        }
        hash.update(bytes);
        hash.finalize().into()
    }
}
