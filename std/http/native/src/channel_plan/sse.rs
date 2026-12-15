//! Immutable SSE route policies, independent of VM and transport state.

use super::SseError;

/// Package-owned SSE endpoint policy with opaque callback identities.
///
/// Inputs:
/// - Maximum pending event count, maximum encoded event bytes, and optional
///   keep-alive interval.
///
/// Output:
/// - Validated route-level SSE policy consumed by the host stream adapter.
///
/// Transformation:
/// - Keeps router dispatch typed without storing live mutable stream state in the
///   route table itself.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct SseEndpointPlan<C> {
    max_pending_events: usize,
    max_event_bytes: usize,
    keep_alive_ms: Option<u64>,
    callbacks: Option<SseCallbacks<C>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    topic: Option<crate::broadcast::Topic>,
    producer: Option<C>,
    response_headers: Vec<(String, String)>,
}

impl<'de, C: serde::Deserialize<'de>> serde::Deserialize<'de> for SseEndpointPlan<C> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(bound(deserialize = "C: serde::Deserialize<'de>"))]
        struct Wire<C> {
            max_pending_events: usize,
            max_event_bytes: usize,
            keep_alive_ms: Option<u64>,
            callbacks: Option<SseCallbacks<C>>,
            topic: Option<crate::broadcast::Topic>,
            producer: Option<C>,
            response_headers: Vec<(String, String)>,
        }
        let wire = Wire::deserialize(deserializer)?;
        let mut plan = Self::new(wire.max_pending_events, wire.max_event_bytes)
            .map_err(serde::de::Error::custom)?;
        plan = plan
            .with_response_headers(wire.response_headers)
            .map_err(|error| serde::de::Error::custom(error.message()))?;
        if let Some(interval) = wire.keep_alive_ms {
            plan = plan
                .with_keep_alive_ms(interval)
                .map_err(serde::de::Error::custom)?;
        }
        // A new plan has no callbacks to conflict with the deserialized set.
        plan.callbacks = wire.callbacks;
        plan.producer = wire.producer;
        if let Some(topic) = wire.topic {
            plan = plan.with_topic(topic).map_err(serde::de::Error::custom)?;
        }
        Ok(plan)
    }
}

/// Complete callback set for one SSE endpoint.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SseCallbacks<C> {
    /// Called after stream admission.
    pub open: C,
    /// Called when one application event becomes ready.
    pub event_ready: C,
    /// Called when the VM emits a keep-alive comment.
    pub keep_alive: C,
    /// Called before graceful stream drain and close.
    pub drain: C,
    /// Called during abrupt scheduler or transport cancellation.
    pub cancellation: C,
}

impl<C> SseEndpointPlan<C> {
    /// Transforms callback ownership without changing validated endpoint policy.
    pub fn map_callbacks<D>(self, mut map: impl FnMut(C) -> D) -> SseEndpointPlan<D> {
        SseEndpointPlan {
            max_pending_events: self.max_pending_events,
            max_event_bytes: self.max_event_bytes,
            keep_alive_ms: self.keep_alive_ms,
            callbacks: self.callbacks.map(|callbacks| SseCallbacks {
                open: map(callbacks.open),
                event_ready: map(callbacks.event_ready),
                keep_alive: map(callbacks.keep_alive),
                drain: map(callbacks.drain),
                cancellation: map(callbacks.cancellation),
            }),
            topic: self.topic,
            producer: self.producer.map(map),
            response_headers: self.response_headers,
        }
    }

    /// Creates an SSE endpoint plan with explicit non-zero stream limits.
    pub fn new(max_pending_events: usize, max_event_bytes: usize) -> Result<Self, SseError> {
        if max_pending_events == 0 || max_event_bytes == 0 {
            return Err(SseError::BackpressureExceeded);
        }
        Ok(Self {
            max_pending_events,
            max_event_bytes,
            keep_alive_ms: None,
            callbacks: None,
            topic: None,
            producer: None,
            response_headers: Vec::new(),
        })
    }

    /// Adds a non-zero keep-alive interval in milliseconds.
    pub fn with_keep_alive_ms(mut self, keep_alive_ms: u64) -> Result<Self, SseError> {
        if keep_alive_ms == 0 {
            return Err(SseError::InvalidKeepAlive);
        }
        self.keep_alive_ms = Some(keep_alive_ms);
        Ok(self)
    }

    /// Returns the maximum queued event count for streams opened from this plan.
    pub fn max_pending_events(&self) -> usize {
        self.max_pending_events
    }

    /// Returns the maximum encoded event size for streams opened from this plan.
    pub fn max_event_bytes(&self) -> usize {
        self.max_event_bytes
    }

    /// Returns the optional keep-alive interval in milliseconds.
    pub fn keep_alive_ms(&self) -> Option<u64> {
        self.keep_alive_ms
    }

    /// Retains source-selected metadata after maintained header validation.
    /// Framing and content type belong to the transport, not endpoint headers.
    pub fn with_response_headers(
        mut self,
        headers: Vec<(String, String)>,
    ) -> Result<Self, crate::HttpError> {
        for (name, value) in &headers {
            crate::validate_response_header(name, value)?;
        }
        self.response_headers = headers;
        Ok(self)
    }

    /// Metadata shared by GET streams and body-free HEAD admission.
    pub fn response_headers(&self) -> &[(String, String)] {
        &self.response_headers
    }

    /// Attaches one complete callback set to this endpoint.
    pub fn with_callbacks(mut self, callbacks: SseCallbacks<C>) -> Result<Self, SseError> {
        if self.callbacks.is_some() {
            return Err(SseError::CallbacksAlreadyConfigured);
        }
        self.callbacks = Some(callbacks);
        Ok(self)
    }

    /// Returns the generated callback set retained by this endpoint.
    pub fn callbacks(&self) -> Option<&SseCallbacks<C>> {
        self.callbacks.as_ref()
    }

    /// Retains one source producer without invoking it during route discovery.
    pub fn with_producer(mut self, producer: C) -> Result<Self, SseError> {
        if self.producer.is_some() || self.topic.is_some() {
            return Err(SseError::ProducerAlreadyConfigured);
        }
        self.producer = Some(producer);
        Ok(self)
    }

    /// Use the listening server's topic as the sole source of event data.
    pub fn with_topic(mut self, topic: crate::broadcast::Topic) -> Result<Self, SseError> {
        if self.producer.is_some() || self.topic.is_some() {
            return Err(SseError::ProducerAlreadyConfigured);
        }
        if !topic.valid() {
            return Err(SseError::InvalidEventName);
        }
        self.topic = Some(topic);
        Ok(self)
    }

    /// The receiver's server-selected broadcast topic, when configured.
    pub fn topic(&self) -> Option<&crate::broadcast::Topic> {
        self.topic.as_ref()
    }

    /// Borrows the source producer without granting execution authority.
    pub fn producer(&self) -> Option<&C> {
        self.producer.as_ref()
    }

    /// Independent heartbeat scheduling requires a host timer adapter.
    pub fn supports_pull_transport(&self) -> bool {
        (self.producer.is_some() || self.topic.is_some()) && self.keep_alive_ms.is_none()
    }
}
