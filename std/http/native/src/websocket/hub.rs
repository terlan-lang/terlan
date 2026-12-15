//! Bounded cross-connection delivery for source-declared paired WebSockets.

use std::collections::HashMap;
use std::future::Future;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::channel_plan::WebSocketPairing;

mod transition;

#[derive(Default)]
pub struct WebSocketHub {
    draining: std::sync::atomic::AtomicBool,
    pub(crate) topics: crate::broadcast::Registry,
    state: Mutex<WebSocketHubState>,
}

impl WebSocketHub {
    /// Stop keep-alive and new streams on the next poll of each connection.
    /// The host must wake its connection owners after publishing this flag.
    pub fn begin_drain(&self) {
        self.draining
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn draining(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[derive(Default)]
struct WebSocketHubState {
    next_id: u64,
    next_room: i64,
    waiting: HashMap<String, u64>,
    rooms: HashMap<(String, String), u64>,
    sessions: HashMap<u64, WebSocketHubSession>,
    pairs: HashMap<u64, WebSocketHubPair>,
}

struct WebSocketHubSession {
    execution: Arc<futures_util::lock::Mutex<()>>,
    outbound: SyncSender<String>,
    pair: Option<u64>,
    role: i64,
    peer_left: String,
}

struct WebSocketHubPair {
    execution: Arc<futures_util::lock::Mutex<()>>,
    first: Option<u64>,
    second: Option<u64>,
    first_request: String,
    second_request: String,
    state: String,
    revision: u64,
    route: String,
    room_id: Option<String>,
    retention: Option<Duration>,
    retained_room_capacity: usize,
    expires_at: Option<Instant>,
}

enum WebSocketHubAdmission {
    Waiting,
    Matched {
        pair_id: u64,
        sequence: i64,
        first_request: String,
        second_request: String,
    },
    Restored {
        room_id: String,
        state: String,
        role: i64,
        first_request: String,
        second_request: String,
        revision: u64,
    },
}

pub struct WebSocketHubLease {
    hub: Arc<WebSocketHub>,
    id: u64,
    admission: Option<WebSocketHubAdmission>,
    pub outbound: Receiver<String>,
}

impl WebSocketHub {
    pub fn join<C>(
        self: &Arc<Self>,
        route: String,
        request_target: String,
        capacity: usize,
        pairing: &WebSocketPairing<C>,
        identity: Option<(String, i64)>,
    ) -> Result<WebSocketHubLease, crate::ServiceError> {
        self.join_at(
            route,
            request_target,
            capacity,
            pairing,
            identity,
            Instant::now(),
        )
    }

    pub fn join_at<C>(
        self: &Arc<Self>,
        route: String,
        request_target: String,
        capacity: usize,
        pairing: &WebSocketPairing<C>,
        identity: Option<(String, i64)>,
        now: Instant,
    ) -> Result<WebSocketHubLease, crate::ServiceError> {
        if capacity == 0 {
            return Err(
                "error[serve.websocket.backpressure]: outbound capacity must be positive".into(),
            );
        }
        if let Some((room, role)) = &identity {
            if pairing.restoration.is_none() || room.is_empty() || !matches!(role, 1 | 2) {
                return Err("error[serve.websocket.restore]: invalid resolved identity".into());
            }
        }
        let (outbound, receiver) = mpsc::sync_channel(capacity);
        let mut state = self
            .state
            .lock()
            .map_err(|_| "error[serve.websocket.hub]: pairing state lock poisoned".to_string())?;
        reap_expired_rooms(&mut state, now);
        state.next_id = state.next_id.checked_add(1).ok_or_else(|| {
            "error[serve.websocket.hub]: session identifiers exhausted".to_string()
        })?;
        let id = state.next_id;
        if let Some((room_id, role)) = identity {
            let pair_id = *state
                .rooms
                .get(&(route.clone(), room_id.clone()))
                .ok_or_else(|| "error[serve.websocket.restore]: room not found".to_string())?;
            let (retained, first_request, second_request, revision) = {
                let pair = state.pairs.get_mut(&pair_id).ok_or_else(|| {
                    "error[serve.websocket.restore]: room state disappeared".to_string()
                })?;
                if pair.revision == u64::MAX {
                    return Err("error[serve.websocket.restore]: room revision exhausted".into());
                }
                let seat = if role == 1 {
                    &mut pair.first
                } else {
                    &mut pair.second
                };
                if seat.is_some() {
                    return Err(
                        "error[serve.websocket.restore]: player is already connected".into(),
                    );
                }
                *seat = Some(id);
                pair.revision += 1;
                pair.expires_at = None;
                (
                    pair.state.clone(),
                    pair.first_request.clone(),
                    pair.second_request.clone(),
                    pair.revision,
                )
            };
            state.sessions.insert(
                id,
                WebSocketHubSession {
                    execution: Arc::default(),
                    outbound,
                    pair: Some(pair_id),
                    role,
                    peer_left: pairing.peer_left.clone(),
                },
            );
            return Ok(WebSocketHubLease {
                hub: Arc::clone(self),
                id,
                admission: Some(WebSocketHubAdmission::Restored {
                    room_id,
                    state: retained,
                    role,
                    first_request,
                    second_request,
                    revision,
                }),
                outbound: receiver,
            });
        }

        let waiting_id = state.waiting.get(&route).copied();
        // Reject admission before committing registry entries. The new receiver
        // is private and its positive-capacity queue is empty at this point.
        if let Some(waiting_id) = waiting_id {
            if !state.pairs.contains_key(&waiting_id) {
                return Err("error[serve.websocket.hub]: waiting metadata disappeared".into());
            }
            let first = state.sessions.get(&waiting_id).ok_or_else(|| {
                "error[serve.websocket.hub]: waiting session disappeared".to_string()
            })?;
            if pairing.restoration.is_some() {
                state.next_room.checked_add(1).ok_or_else(|| {
                    "error[serve.websocket.hub]: room identifiers exhausted".to_string()
                })?;
            } else {
                send_hub_payload(&first.outbound, pairing.first_matched.clone())?;
                send_hub_payload(&outbound, pairing.second_matched.clone())?;
            }
        } else {
            send_hub_payload(&outbound, pairing.waiting.clone())?;
        }
        state.waiting.remove(&route);
        state.sessions.insert(
            id,
            WebSocketHubSession {
                execution: Arc::default(),
                outbound: outbound.clone(),
                pair: None,
                role: if waiting_id.is_some() { 2 } else { 1 },
                peer_left: pairing.peer_left.clone(),
            },
        );
        let admission = if let Some(waiting_id) = waiting_id {
            let first_request = state
                .pairs
                .remove(&waiting_id)
                .ok_or_else(|| {
                    "error[serve.websocket.hub]: waiting metadata disappeared".to_string()
                })?
                .first_request;
            let (sequence, retention, retained_room_capacity) =
                if let Some(restoration) = &pairing.restoration {
                    state.next_room += 1;
                    (
                        Some(state.next_room),
                        Some(Duration::from_millis(restoration.retention_ms)),
                        restoration.retained_room_capacity,
                    )
                } else {
                    (None, None, 0)
                };
            state
                .sessions
                .get_mut(&waiting_id)
                .ok_or_else(|| {
                    "error[serve.websocket.hub]: waiting session disappeared".to_string()
                })?
                .pair = Some(waiting_id);
            state
                .sessions
                .get_mut(&id)
                .expect("new session exists")
                .pair = Some(waiting_id);
            state.pairs.insert(
                waiting_id,
                WebSocketHubPair {
                    execution: Arc::default(),
                    first: Some(waiting_id),
                    second: Some(id),
                    first_request: first_request.clone(),
                    second_request: request_target.clone(),
                    state: String::new(),
                    revision: 0,
                    route: route.clone(),
                    room_id: None,
                    retention,
                    retained_room_capacity,
                    expires_at: None,
                },
            );
            if let Some(sequence) = sequence {
                WebSocketHubAdmission::Matched {
                    pair_id: waiting_id,
                    sequence,
                    first_request,
                    second_request: request_target,
                }
            } else {
                WebSocketHubAdmission::Waiting
            }
        } else {
            state.waiting.insert(route.clone(), id);
            state.pairs.insert(
                id,
                WebSocketHubPair {
                    execution: Arc::default(),
                    first: Some(id),
                    second: None,
                    first_request: request_target,
                    second_request: String::new(),
                    state: String::new(),
                    revision: 0,
                    route: route.clone(),
                    room_id: None,
                    retention: None,
                    retained_room_capacity: 0,
                    expires_at: None,
                },
            );
            WebSocketHubAdmission::Waiting
        };
        Ok(WebSocketHubLease {
            hub: Arc::clone(self),
            id,
            admission: Some(admission),
            outbound: receiver,
        })
    }

    fn complete_restoration(
        &self,
        id: u64,
        revision: u64,
        payload: String,
    ) -> Result<(), crate::ServiceError> {
        let state = self
            .state
            .lock()
            .map_err(|_| "error[serve.websocket.hub]: pairing state lock poisoned".to_string())?;
        let session = state.sessions.get(&id).ok_or_else(|| {
            "error[serve.websocket.hub]: session is no longer registered".to_string()
        })?;
        let pair = session
            .pair
            .and_then(|pair| state.pairs.get(&pair))
            .ok_or_else(|| "error[serve.websocket.restore]: room state disappeared".to_string())?;
        // Never publish a stale initial view behind updates queued during the
        // source wait. Reject rather than replay a potentially effectful callback.
        if pair.revision != revision {
            return Err("error[serve.websocket.restore]: room changed during restoration".into());
        }
        send_hub_payload(&session.outbound, payload)
    }

    fn complete_match(
        &self,
        pair_id: u64,
        room_id: String,
        first: String,
        second: String,
    ) -> Result<(), crate::ServiceError> {
        {
            let mut state = self.state.lock().map_err(|_| {
                "error[serve.websocket.hub]: pairing state lock poisoned".to_string()
            })?;
            let pair = state.pairs.get(&pair_id).ok_or_else(|| {
                "error[serve.websocket.pairing]: paired session state disappeared".to_string()
            })?;
            let key = (pair.route.clone(), room_id.clone());
            if room_id.is_empty() || state.rooms.contains_key(&key) || pair.room_id.is_some() {
                return Err(
                    "error[serve.websocket.pairing]: empty or duplicate room identity".into(),
                );
            }
            if pair.first.is_none() || pair.second.is_none() {
                return Err(
                    "error[serve.websocket.pairing]: peer left before room admission".into(),
                );
            }
            let senders = [pair.first, pair.second].map(|id| {
                id.and_then(|id| state.sessions.get(&id))
                    .map(|session| session.outbound.clone())
            });
            if pair.revision != 0 {
                return Err(
                    "error[serve.websocket.pairing]: room changed during match admission".into(),
                );
            }
            let pair = state.pairs.get_mut(&pair_id).expect("validated pair");
            pair.room_id = Some(room_id);
            pair.revision = 1;
            state.rooms.insert(key, pair_id);
            for (sender, payload) in senders.into_iter().zip([first, second]) {
                if let Some(sender) = sender {
                    send_hub_payload(&sender, payload)?;
                }
            }
        }
        Ok(())
    }

    fn leave(&self, id: u64) {
        self.leave_at(id, Instant::now());
    }

    fn leave_at(&self, id: u64, now: Instant) {
        let notification = self.state.lock().ok().and_then(|mut state| {
            state.waiting.retain(|_, waiting_id| *waiting_id != id);
            let session = state.sessions.remove(&id)?;
            let pair_id = match session.pair {
                Some(pair_id) => pair_id,
                None => {
                    state.pairs.remove(&id);
                    return None;
                }
            };
            let pair = state.pairs.get_mut(&pair_id)?;
            pair.revision = pair.revision.saturating_add(1);
            if pair.first == Some(id) {
                pair.first = None;
            }
            if pair.second == Some(id) {
                pair.second = None;
            }
            let peer_id = pair.first.or(pair.second);
            let restorable = pair.retention.is_some() && pair.room_id.is_some();
            let route = pair.route.clone();
            let retained_room_capacity = pair.retained_room_capacity;
            if restorable && peer_id.is_none() {
                pair.expires_at = pair
                    .retention
                    .and_then(|retention| now.checked_add(retention));
            } else if !restorable {
                remove_pair(&mut state, pair_id);
                if let Some(peer_id) = peer_id {
                    if let Some(peer) = state.sessions.get_mut(&peer_id) {
                        peer.pair = None;
                    }
                }
            }
            if restorable && peer_id.is_none() {
                enforce_retained_capacity(&mut state, &route, retained_room_capacity);
            }
            peer_id.and_then(|peer_id| {
                state
                    .sessions
                    .get(&peer_id)
                    .map(|peer| (peer.outbound.clone(), peer.peer_left.clone()))
            })
        });
        if let Some((sender, payload)) = notification {
            let _ = send_hub_payload(&sender, payload);
        }
    }
}

fn reap_expired_rooms(state: &mut WebSocketHubState, now: Instant) {
    let expired = state
        .pairs
        .iter()
        .filter_map(|(pair_id, pair)| {
            pair.expires_at
                .filter(|expires_at| *expires_at <= now)
                .map(|_| *pair_id)
        })
        .collect::<Vec<_>>();
    for pair_id in expired {
        remove_pair(state, pair_id);
    }
}

fn enforce_retained_capacity(state: &mut WebSocketHubState, route: &str, capacity: usize) {
    let mut retained = state
        .pairs
        .iter()
        .filter_map(|(pair_id, pair)| {
            (pair.route == route && pair.first.is_none() && pair.second.is_none())
                .then_some((pair.expires_at, *pair_id))
        })
        .collect::<Vec<_>>();
    retained.sort_unstable();
    let excess = retained.len().saturating_sub(capacity);
    for (_, pair_id) in retained.into_iter().take(excess) {
        remove_pair(state, pair_id);
    }
}

fn remove_pair(state: &mut WebSocketHubState, pair_id: u64) {
    let Some(pair) = state.pairs.remove(&pair_id) else {
        return;
    };
    if let Some(room_id) = pair.room_id {
        state.rooms.remove(&(pair.route, room_id));
    }
}

impl WebSocketHubLease {
    /// Awaits source admission without holding the registry lock. The caller
    /// retains this lease until completion and drops it on failure/cancellation.
    pub async fn dispatch_admission(
        &mut self,
        session: &mut impl AdmissionCallbacks,
    ) -> Result<(), crate::ServiceError> {
        match self.admission.take() {
            Some(WebSocketHubAdmission::Matched {
                pair_id,
                sequence,
                first_request,
                second_request,
            }) => {
                let room_id = session.room_identity(sequence).await?;
                let (first, second) = session
                    .matched(room_id.clone(), first_request, second_request)
                    .await?;
                self.hub.complete_match(pair_id, room_id, first, second)
            }
            Some(WebSocketHubAdmission::Restored {
                room_id,
                state,
                role,
                first_request,
                second_request,
                revision,
            }) => {
                let payload = session
                    .restored(room_id, state, role, first_request, second_request)
                    .await?;
                self.hub.complete_restoration(self.id, revision, payload)
            }
            Some(WebSocketHubAdmission::Waiting) | None => Ok(()),
        }
    }

    /// Serializes source work per room without holding the registry lock across
    /// execution or waits. Dropping this future releases its execution permit.
    pub async fn transition<F, R>(&self, transition: F) -> Result<(), crate::ServiceError>
    where
        F: FnOnce(Option<crate::source_descriptor::PairContext>) -> R,
        R: Future<Output = Result<crate::source_descriptor::PairedTransition, crate::ServiceError>>,
    {
        self.hub.transition_pair(self.id, transition).await
    }
}

impl Drop for WebSocketHubLease {
    fn drop(&mut self) {
        self.hub.leave(self.id);
    }
}

fn send_hub_payload(
    sender: &SyncSender<String>,
    payload: String,
) -> Result<(), crate::ServiceError> {
    Ok(sender.try_send(payload).map_err(|error| match error {
        TrySendError::Full(_) => {
            "error[serve.websocket.backpressure]: outbound session queue is full".to_string()
        }
        TrySendError::Disconnected(_) => {
            "error[serve.websocket.transport]: outbound session is disconnected".to_string()
        }
    })?)
}

/// Callback execution stays with the embedding runtime; the registry owns no VM values.
pub trait AdmissionCallbacks {
    fn room_identity(
        &mut self,
        sequence: i64,
    ) -> impl Future<Output = Result<String, crate::ServiceError>>;
    fn matched(
        &mut self,
        room: String,
        first: String,
        second: String,
    ) -> impl Future<Output = Result<(String, String), crate::ServiceError>>;
    fn restored(
        &mut self,
        room: String,
        state: String,
        role: i64,
        first: String,
        second: String,
    ) -> impl Future<Output = Result<String, crate::ServiceError>>;
}

#[cfg(test)]
#[path = "hub_test.rs"]
mod tests;
