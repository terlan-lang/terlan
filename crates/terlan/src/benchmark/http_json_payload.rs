use serde::{Deserialize, Serialize};

pub(crate) const MAX_BENCHMARK_JSON_BODY_BYTES: usize = 1_024;
const MAX_BENCHMARK_JSON_VALUE_BYTES: usize = 256;
const MAX_BENCHMARK_JSON_COUNT: i64 = 1_000_000;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BenchmarkJsonPayload {
    pub(crate) value: String,
    pub(crate) count: i64,
}

impl BenchmarkJsonPayload {
    pub(crate) fn decode(body: &[u8]) -> Option<Self> {
        let payload = serde_json::from_slice::<Self>(body).ok()?;
        payload.is_valid().then_some(payload)
    }

    pub(crate) fn is_valid(&self) -> bool {
        !self.value.is_empty()
            && self.value.len() <= MAX_BENCHMARK_JSON_VALUE_BYTES
            && (-MAX_BENCHMARK_JSON_COUNT..=MAX_BENCHMARK_JSON_COUNT).contains(&self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_accepts_only_the_bounded_benchmark_contract() {
        let payload = BenchmarkJsonPayload::decode(br#"{"value":"benchmark","count":7}"#)
            .expect("valid benchmark payload");
        assert_eq!(payload.value, "benchmark");
        assert_eq!(payload.count, 7);

        for rejected in [
            br#"{"value":"","count":7}"#.as_slice(),
            br#"{"value":"benchmark","count":1000001}"#.as_slice(),
            br#"{"value":"benchmark","count":7,"extra":true}"#.as_slice(),
            br#"{"value":"benchmark"}"#.as_slice(),
            b"not-json".as_slice(),
        ] {
            assert!(BenchmarkJsonPayload::decode(rejected).is_none());
        }

        let oversized = format!(
            r#"{{"value":"{}","count":7}}"#,
            "x".repeat(MAX_BENCHMARK_JSON_VALUE_BYTES + 1)
        );
        assert!(BenchmarkJsonPayload::decode(oversized.as_bytes()).is_none());
    }
}
