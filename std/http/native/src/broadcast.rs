//! Server-local fan-out. Every live transport owns one bounded subscription.
//! Publication is serialized per registry. User callbacks and wakes run outside the lock.

use futures_util::task::AtomicWaker;
use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use crate::ServiceError;

/// Server-selected topic name and maximum simultaneous subscriptions across transports.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Topic {
    pub name: String,
    pub capacity: usize,
}

impl Topic {
    /// Reject ambiguous names and zero-sized rooms before allocating a queue.
    pub fn valid(&self) -> bool {
        !self.name.trim().is_empty() && self.name.len() <= 256 && self.capacity > 0
    }
}

/// One registry per listening server. Clones share membership across connection workers.
#[derive(Clone, Default)]
pub struct Registry(Arc<Mutex<HashMap<String, Room>>>);

struct Room {
    capacity: usize,
    members: Vec<Member>,
}

struct Member {
    sender: SyncSender<String>,
    wake: Arc<AtomicWaker>,
    max_bytes: usize,
}

/// Dropping an upgraded socket or an SSE response body immediately releases its slot.
pub struct Subscription {
    registry: Registry,
    name: String,
    wake: Arc<AtomicWaker>,
    pub(crate) outbound: Receiver<String>,
    max_bytes: usize,
}

impl Registry {
    /// A topic's capacity must agree on every route until the last subscriber leaves.
    pub fn subscribe(
        &self,
        topic: &Topic,
        pending: usize,
        max_bytes: usize,
    ) -> Result<Subscription, ServiceError> {
        if !topic.valid() || pending == 0 || max_bytes == 0 {
            return Err("invalid broadcast topic or limits".into());
        }
        let mut rooms = self
            .0
            .lock()
            .map_err(|_| "broadcast registry unavailable")?;
        let room = rooms.entry(topic.name.clone()).or_insert_with(|| Room {
            capacity: topic.capacity,
            members: Vec::new(),
        });
        if topic.capacity != room.capacity || room.members.len() >= room.capacity {
            return Err(
                "error[serve.broadcast.full]: broadcast topic full or capacity mismatch".into(),
            );
        }
        let (sender, outbound) = mpsc::sync_channel(pending);
        let wake = Arc::new(AtomicWaker::new());
        room.members.push(Member {
            sender,
            wake: wake.clone(),
            max_bytes,
        });
        Ok(Subscription {
            registry: self.clone(),
            name: topic.name.clone(),
            wake,
            outbound,
            max_bytes,
        })
    }
}

impl Subscription {
    /// Publish once to every current subscriber, including the sender. Evict a
    /// lagging subscriber instead of dropping a frame silently or waiting on it.
    pub fn publish(&self, payload: &str) -> Result<(), ServiceError> {
        if payload.len() > self.max_bytes {
            return Err("broadcast output exceeds frame limit".into());
        }
        let mut wakes = Vec::new();
        {
            let mut rooms = self
                .registry
                .0
                .lock()
                .map_err(|_| "broadcast registry unavailable")?;
            let room = rooms.get_mut(&self.name).ok_or("broadcast topic closed")?;
            if !room
                .members
                .iter()
                .any(|m| Arc::ptr_eq(&m.wake, &self.wake))
            {
                return Err("broadcast subscription expired".into());
            }
            room.members.retain(|member| {
                wakes.push(member.wake.clone());
                payload.len() <= member.max_bytes
                    && member.sender.try_send(payload.to_owned()).is_ok()
            });
            if room.members.is_empty() {
                rooms.remove(&self.name);
            }
        }
        for wake in wakes {
            wake.wake();
        }
        Ok(())
    }

    /// Park an SSE body until publication or eviction. Register before probing to avoid lost wakes.
    pub async fn next_event(&mut self) -> Result<String, ServiceError> {
        poll_fn(move |cx| {
            self.wake.register(cx.waker());
            match self.outbound.try_recv() {
                Ok(data) => Poll::Ready(Ok(data)),
                Err(TryRecvError::Disconnected) => {
                    Poll::Ready(Err("broadcast subscriber fell behind".into()))
                }
                Err(TryRecvError::Empty) => Poll::Pending,
            }
        })
        .await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ok(mut rooms) = self.registry.0.lock() {
            if let Some(room) = rooms.get_mut(&self.name) {
                room.members
                    .retain(|member| !Arc::ptr_eq(&member.wake, &self.wake));
                if room.members.is_empty() {
                    rooms.remove(&self.name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    fn topic(name: &str, capacity: usize) -> Topic {
        Topic {
            name: name.into(),
            capacity,
        }
    }

    #[test]
    fn bounded_queues_evict_only_slow_readers_and_reject_stale_publications() {
        let hub = Registry::default();
        let name = topic("project", 3);
        let publisher = hub.subscribe(&name, 2, 20).unwrap();
        let mut reader = hub.subscribe(&name, 1, 20).unwrap();
        let slow = hub.subscribe(&name, 1, 20).unwrap();
        assert!(hub.subscribe(&name, 1, 20).is_err());
        assert!(reader.next_event().now_or_never().is_none());
        for data in ["one", "two"] {
            publisher.publish(data).unwrap();
            assert_eq!(reader.next_event().now_or_never().unwrap().unwrap(), data);
        }
        let replacement = hub.subscribe(&name, 1, 20).unwrap();
        assert!(slow.publish("stale").is_err());
        assert_eq!(slow.outbound.try_recv().unwrap(), "one");
        assert_eq!(slow.outbound.try_recv(), Err(TryRecvError::Disconnected));
        drop(slow);
        assert!(hub.subscribe(&name, 1, 20).is_err());
        drop((publisher, reader, replacement));
        assert!(hub.0.lock().unwrap().is_empty());
    }

    #[test]
    fn topics_and_servers_are_isolated_and_empty_rooms_can_be_recreated() {
        let hub = Registry::default();
        let name = topic("alpha", 1);
        let first = hub.subscribe(&name, 1, 4).unwrap();
        let other = hub.subscribe(&topic("beta", 1), 1, 4).unwrap();
        let independent = Registry::default().subscribe(&name, 1, 4).unwrap();
        assert!(hub.subscribe(&topic("alpha", 2), 1, 4).is_err());
        assert!(first.publish("large").is_err());
        first.publish("ok").unwrap();
        assert_eq!(other.outbound.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(independent.outbound.try_recv(), Err(TryRecvError::Empty));
        drop(first);
        let fresh = hub.subscribe(&topic("alpha", 2), 1, 4).unwrap();
        assert_eq!(fresh.outbound.try_recv(), Err(TryRecvError::Empty));
        assert!(hub.subscribe(&topic("", 1), 1, 4).is_err());
        assert!(hub.subscribe(&topic("bad", 0), 1, 4).is_err());
    }
}
