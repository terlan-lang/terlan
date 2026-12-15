//! Bounded process-local and persistent reuse of source-derived artifacts.
//! Callers supply contextual inputs and persistent producer revisions;
//! compilation and dependency resolution remain outside this cache.
//! Values are independently decoded so caller mutation cannot change a later
//! observation.

use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

mod disk;
pub use disk::{CacheStatus, DiskSourceCache, DiskSourceScan};

type Key = [u8; 32];

#[derive(Default)]
struct State {
    values: BTreeMap<Key, Arc<[u8]>>,
    order: VecDeque<Key>,
    bytes: usize,
}

/// FIFO artifact cache with explicit entry and retained encoded-byte bounds.
/// Oversized artifacts and failed producers remain usable but are not retained.
/// Concurrent misses may compute independently; no producer runs under a lock.
pub struct SourceCache {
    max_entries: usize,
    max_bytes: usize,
    state: Mutex<State>,
}

impl SourceCache {
    /// Constructs an empty cache. Either zero limit disables retention.
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
            state: Mutex::new(State::default()),
        }
    }

    /// Reuses a value only for the exact source and context identity. A failed
    /// parse, poisoned cache or serialization limit never changes producer results.
    /// Publication requires an exact serialization round trip. The caller must
    /// use a consistent artifact type and producer per context.
    pub fn get_or_try_insert<T, E>(
        &self,
        context: &[u8],
        source: &[u8],
        produce: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        T: Serialize + DeserializeOwned + PartialEq,
    {
        let mut digest = Sha256::new();
        digest.update((context.len() as u64).to_le_bytes());
        digest.update(context);
        digest.update(source);
        let key: Key = digest.finalize().into();
        let cached = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.values.get(&key).cloned());
        if let Some(bytes) = cached {
            if let Ok(value) = serde_json::from_slice(&bytes) {
                return Ok(value);
            }
        }
        let value = produce()?;
        if self.max_entries == 0 || self.max_bytes == 0 {
            return Ok(value);
        }
        let mut encoded = LimitedBytes {
            bytes: Vec::new(),
            limit: self.max_bytes,
        };
        if serde_json::to_writer(&mut encoded, &value).is_ok()
            && serde_json::from_slice::<T>(&encoded.bytes).is_ok_and(|decoded| decoded == value)
        {
            let bytes: Arc<[u8]> = encoded.bytes.into();
            if let Ok(mut state) = self.state.lock() {
                if let Some(previous) = state.values.remove(&key) {
                    state.bytes -= previous.len();
                    state.order.retain(|entry| *entry != key);
                }
                while state.values.len() >= self.max_entries
                    || bytes.len() > self.max_bytes - state.bytes
                {
                    let Some(oldest) = state.order.pop_front() else {
                        break;
                    };
                    if let Some(previous) = state.values.remove(&oldest) {
                        state.bytes -= previous.len();
                    }
                }
                state.bytes += bytes.len();
                state.order.push_back(key);
                state.values.insert(key, bytes);
            }
        }
        Ok(value)
    }
}

struct LimitedBytes {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for LimitedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other(
                "source cache artifact exceeds retention limit",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
