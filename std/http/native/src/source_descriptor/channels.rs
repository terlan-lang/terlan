use super::*;
use crate::channel_plan::{
    SseCallbacks, SseEndpointPlan, WebSocketCallbacks, WebSocketEndpointPlan, WebSocketPairing,
    WebSocketRestoration,
};

/// Admits an executed SSE endpoint; callback authority remains with the host.
pub fn sse_endpoint<V: DescriptorValue, C>(
    value: &V,
    mut callback: impl FnMut(&V, usize) -> Result<C>,
) -> Result<SseEndpointPlan<C>> {
    let [pending, bytes, keep_alive, callbacks, producers, headers] = record(
        value,
        "Endpoint",
        [
            "max_pending_events",
            "max_event_bytes",
            "keep_alive_ms",
            "callbacks",
            "producers",
            "response_headers",
        ],
    )?;
    let mut plan = SseEndpointPlan::new(positive(pending)?, positive(bytes)?).map_err(error)?;
    let headers = list(headers)?
        .iter()
        .map(|header| match header.descriptor_view() {
            DescriptorView::Tuple([name, value]) => Ok((text(name)?, text(value)?)),
            _ => Err(error("malformed SSE response header")),
        })
        .collect::<Result<_>>()?;
    plan = plan
        .with_response_headers(headers)
        .map_err(|cause| error(cause.message()))?;
    match keep_alive.descriptor_view() {
        DescriptorView::Atom("none") => {}
        DescriptorView::Record("None", []) => {}
        _ => {
            let [interval] = record(keep_alive, "Some", ["value"])?;
            plan = plan
                .with_keep_alive_ms(positive_u64(interval)?)
                .map_err(error)?;
        }
    }
    let callbacks = list(callbacks)?;
    if callbacks.len() > 1 {
        return Err(error("SSE callbacks already configured"));
    }
    for value in callbacks {
        let [open, event_ready, keep_alive, drain, cancellation] = record(
            value,
            "Callbacks",
            ["open", "event_ready", "keep_alive", "drain", "cancellation"],
        )?;
        plan = plan
            .with_callbacks(SseCallbacks {
                open: callback(open, 0)?,
                event_ready: callback(event_ready, 1)?,
                keep_alive: callback(keep_alive, 0)?,
                drain: callback(drain, 0)?,
                cancellation: callback(cancellation, 1)?,
            })
            .map_err(error)?;
    }
    for value in list(producers)? {
        if let DescriptorView::Record("Subscription", _) = value.descriptor_view() {
            let [name, capacity] = record(value, "Subscription", ["topic", "capacity"])?;
            plan = plan
                .with_topic(crate::broadcast::Topic {
                    name: text(name)?,
                    capacity: positive(capacity)?,
                })
                .map_err(error)?;
            continue;
        }
        let [next] = record(value, "Producer", ["next"])?;
        plan = plan.with_producer(callback(next, 0)?).map_err(error)?;
    }
    Ok(plan)
}

/// Admits an executed WebSocket endpoint, including stateful recovery policy.
pub fn websocket_endpoint<V: DescriptorValue, C>(
    value: &V,
    mut callback: impl FnMut(&V, usize) -> Result<C>,
) -> Result<WebSocketEndpointPlan<C>> {
    let [pending, bytes, policies] = record(
        value,
        "Endpoint",
        ["max_pending_frames", "max_frame_bytes", "policies"],
    )?;
    let plan = WebSocketEndpointPlan::new(positive(pending)?, positive(bytes)?)
        .map_err(|cause| error(cause.to_string()))?;
    let policies = list(policies)?;
    if policies.len() > 1 {
        return Err(error("WebSocket policies conflict or are duplicated"));
    }
    let Some(policy) = policies.first() else {
        return Ok(plan);
    };
    let (tag, fields) = variant(
        policy,
        &[
            ("Topic_broadcast", &["topic", "capacity", "inbound"]),
            (
                "Callbacks",
                &["open", "inbound", "writable", "close", "cancellation"],
            ),
            (
                "Stateful_pairing",
                &[
                    "waiting",
                    "first_matched",
                    "second_matched",
                    "peer_left",
                    "inbound",
                    "cancellation",
                ],
            ),
            (
                "Restorable_pairing",
                &[
                    "waiting",
                    "peer_left",
                    "identity",
                    "room_identity",
                    "retention_ms",
                    "retained_room_capacity",
                    "matched",
                    "restored",
                    "inbound",
                    "cancellation",
                ],
            ),
        ],
    )?;
    match (tag, fields.as_slice()) {
        ("Topic_broadcast", [topic, capacity, inbound]) => plan
            .with_broadcast(
                crate::broadcast::Topic {
                    name: text(*topic)?,
                    capacity: positive(*capacity)?,
                },
                callback(inbound, 1)?,
            )
            .map_err(error),
        ("Callbacks", [open, inbound, writable, close, cancellation]) => plan
            .with_callbacks(WebSocketCallbacks {
                open: callback(open, 0)?,
                inbound: callback(inbound, 1)?,
                writable: callback(writable, 0)?,
                close: callback(close, 0)?,
                cancellation: callback(cancellation, 1)?,
            })
            .map_err(|cause| error(cause.to_string())),
        ("Stateful_pairing", [waiting, first, second, peer_left, inbound, cancellation]) => plan
            .with_pairing(WebSocketPairing {
                waiting: text(*waiting)?,
                first_matched: text(*first)?,
                second_matched: text(*second)?,
                peer_left: text(*peer_left)?,
                restoration: None,
                inbound: callback(inbound, 2)?,
                cancellation: callback(cancellation, 1)?,
            })
            .map_err(|cause| error(cause.to_string())),
        (
            "Restorable_pairing",
            [waiting, peer_left, identity, room_identity, retention, capacity, matched, restored, inbound, cancellation],
        ) => plan
            .with_pairing(WebSocketPairing {
                waiting: String::new(),
                first_matched: String::new(),
                second_matched: String::new(),
                peer_left: String::new(),
                restoration: Some(WebSocketRestoration {
                    waiting: callback(waiting, 0)?,
                    peer_left: callback(peer_left, 0)?,
                    identity: callback(identity, 1)?,
                    room_identity: callback(room_identity, 1)?,
                    retention_ms: positive_u64(*retention)?,
                    retained_room_capacity: positive(*capacity)?,
                    matched: callback(matched, 3)?,
                    restored: callback(restored, 5)?,
                }),
                inbound: callback(inbound, 2)?,
                cancellation: callback(cancellation, 1)?,
            })
            .map_err(|cause| error(cause.to_string())),
        _ => Err(error("unknown or malformed WebSocket policy")),
    }
}
