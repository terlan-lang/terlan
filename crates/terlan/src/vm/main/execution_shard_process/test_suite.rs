//! Child-owned execution for one compiled Terlan test image.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use terlan_http_native::session_service::SessionService;
use terlan_http_native::session_store::SessionStore;

use crate::runtime::vm::actor_state::VmActorStateStore;
use crate::runtime::vm::execution_shard_protocol::VmSealedShardImage;
use crate::runtime::vm::package_native_helper::{execute_call, VmPackageNativeHelpers};
use crate::runtime::vm::pure_native::{PureNativeExecutionImage, PureNativeExecutionShard};
use crate::runtime::vm::{ReplValue, VmRuntimeError, VmRuntimeResult};

/// One test export with its assertion-preserving entry preferred over fallback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ShardTestEntry {
    pub(crate) assertion_entry: String,
    pub(crate) fallback_entry: String,
}

/// Complete child-owned test-shard request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ShardTestSuiteRequest {
    pub(crate) image: PathBuf,
    pub(crate) entries: Vec<ShardTestEntry>,
    pub(crate) helper_environment: Vec<(String, PathBuf)>,
    pub(crate) benchmark: Option<(usize, usize)>,
    pub(crate) capture_case_entries: bool,
    pub(crate) timing_origin_ms: Option<u64>,
}

/// One ordered test result returned by the isolated shard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ShardTestCaseReport {
    pub(crate) message: Option<String>,
    pub(crate) execution_nanoseconds: u128,
    pub(crate) benchmark_samples: Option<usize>,
    pub(crate) benchmark_min_nanoseconds: Option<u128>,
    pub(crate) benchmark_p95_nanoseconds: Option<u128>,
    pub(crate) entered_native_callables: BTreeSet<u64>,
}

/// Test execution evidence bound to the exact image mapped by the child.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ShardTestSuiteReport {
    pub(crate) native_image_digest: [u8; 32],
    pub(crate) cases: Vec<ShardTestCaseReport>,
    pub(crate) covered_callables: BTreeSet<u64>,
}

#[derive(Deserialize, Serialize)]
struct WireSuiteReport {
    native_image_digest: Vec<u8>,
    cases: Vec<WireCaseReport>,
    covered_callables: Vec<u64>,
}

#[derive(Deserialize, Serialize)]
struct WireCaseReport {
    message: Option<String>,
    execution_nanoseconds: String,
    benchmark_samples: Option<usize>,
    benchmark_min_nanoseconds: Option<String>,
    benchmark_p95_nanoseconds: Option<String>,
    entered_native_callables: Vec<u64>,
}

pub(super) fn execute(
    request: ShardTestSuiteRequest,
) -> VmRuntimeResult<(VmSealedShardImage, ShardTestSuiteReport)> {
    let preparation = request.timing_origin_ms.map(|_| Instant::now());
    let sessions = SessionService::new(SessionStore::new(
        VmActorStateStore::default(),
        terlan_http_native::session_registry::RecoveryPolicy::CreateLocalReplacement,
    ));
    let mut native = PureNativeExecutionImage::load_with_native_services(
        &request.image,
        sessions.native_services()?,
    )?
    .spawn_shard()?;
    let admission = native.sealed_image_evidence()?;
    let entries = request
        .entries
        .iter()
        .map(|entry| select_entry(&native, entry))
        .collect::<Result<Vec<_>, _>>()?;
    let native_image_digest = native.whole_image_digest()?;
    let mut helpers = VmPackageNativeHelpers::from_helper_environment(&request.helper_environment)?;
    let mut covered_callables = BTreeSet::new();
    let mut cases = Vec::with_capacity(entries.len());

    if !request.capture_case_entries {
        native.start_callable_coverage();
    }
    let case_count = entries.len();
    for (index, entry) in entries.into_iter().enumerate() {
        if request.capture_case_entries {
            native.start_callable_coverage();
        }
        let name = &request.entries[index].fallback_entry;
        if let (Some(origin), Some(started)) = (request.timing_origin_ms, preparation) {
            if index == 0 {
                let elapsed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|now| now.as_millis().checked_sub(u128::from(origin)))
                    .map_or_else(|| "unknown".to_owned(), |ms| ms.to_string());
                eprintln!("terlc timing: test.shard.first-case: since-command-start-ms={elapsed} prepare-ms={} cases={case_count}", started.elapsed().as_millis());
            }
            eprintln!(
                "terlc progress: phase=test.case index={}/{case_count} name={name:?}",
                index + 1
            );
        }
        let case_started = preparation.map(|_| Instant::now());
        let report = match request.benchmark {
            Some((warmup, samples)) => {
                run_benchmark_case(&mut native, &mut helpers, &entry, warmup, samples)
            }
            None => Ok(run_single_case(&mut native, &mut helpers, &entry)),
        };
        let mut report = report.unwrap_or_else(|message| ShardTestCaseReport {
            message: Some(message.to_string()),
            execution_nanoseconds: 0,
            benchmark_samples: request.benchmark.map(|(_, samples)| samples),
            benchmark_min_nanoseconds: None,
            benchmark_p95_nanoseconds: None,
            entered_native_callables: BTreeSet::new(),
        });
        if let Some(started) = case_started {
            let status = if report.message.is_some() {
                "failed"
            } else {
                "passed"
            };
            eprintln!(
                "terlc timing: test.case: name={name:?} status={status} elapsed-ns={}",
                started.elapsed().as_nanos()
            );
        }
        if request.capture_case_entries {
            report.entered_native_callables = native.finish_callable_coverage();
            covered_callables.extend(report.entered_native_callables.iter().copied());
        }
        cases.push(report);
    }
    if !request.capture_case_entries {
        covered_callables = native.finish_callable_coverage();
    }
    native.shutdown()?;
    Ok((
        admission,
        ShardTestSuiteReport {
            native_image_digest,
            cases,
            covered_callables,
        },
    ))
}

fn select_entry(
    native: &PureNativeExecutionShard,
    entry: &ShardTestEntry,
) -> VmRuntimeResult<String> {
    if native.has_export(&entry.assertion_entry, 0) {
        Ok(entry.assertion_entry.clone())
    } else if native.has_export(&entry.fallback_entry, 0) {
        Ok(entry.fallback_entry.clone())
    } else {
        Err(format!(
            "error[test.aot_export_missing]: native image contains neither `{}/0` nor `{}/0`; runtime CoreIR interpretation has been removed",
            entry.assertion_entry, entry.fallback_entry
        ).into())
    }
}

fn run_single_case(
    native: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    entry: &str,
) -> ShardTestCaseReport {
    let started = Instant::now();
    let result = execute_boolean_case(native, helpers, entry);
    let elapsed = started.elapsed().as_nanos().max(1);
    ShardTestCaseReport {
        message: result.err().map(String::from),
        execution_nanoseconds: elapsed,
        benchmark_samples: None,
        benchmark_min_nanoseconds: None,
        benchmark_p95_nanoseconds: None,
        entered_native_callables: BTreeSet::new(),
    }
}

fn run_benchmark_case(
    native: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    entry: &str,
    warmup: usize,
    samples: usize,
) -> VmRuntimeResult<ShardTestCaseReport> {
    if samples == 0 {
        return Err("error[test.benchmark_samples]: sample count must be positive".into());
    }
    for _ in 0..warmup {
        execute_boolean_case(native, helpers, entry)?;
    }
    let mut durations = Vec::with_capacity(samples);
    for _ in 0..samples {
        let started = Instant::now();
        execute_boolean_case(native, helpers, entry)?;
        durations.push(started.elapsed().as_nanos().max(1));
    }
    durations.sort_unstable();
    let median_nanoseconds = durations[durations.len() / 2];
    let p95_index = durations
        .len()
        .saturating_mul(95)
        .div_ceil(100)
        .saturating_sub(1);
    Ok(ShardTestCaseReport {
        message: None,
        execution_nanoseconds: median_nanoseconds,
        benchmark_samples: Some(samples),
        benchmark_min_nanoseconds: Some(durations[0]),
        benchmark_p95_nanoseconds: Some(durations[p95_index]),
        entered_native_callables: BTreeSet::new(),
    })
}

fn execute_boolean_case(
    native: &mut PureNativeExecutionShard,
    helpers: &mut VmPackageNativeHelpers,
    entry: &str,
) -> VmRuntimeResult<()> {
    match execute_call(native, helpers, entry, &[]) {
        Ok(ReplValue::Bool(true)) => Ok(()),
        Ok(ReplValue::Bool(false)) => Err("assertion returned false".into()),
        Ok(ReplValue::Tuple(values)) if values.len() == 3 => match &values[0] {
            ReplValue::Atom(kind) if kind == "test_assert_equal" => Err(format!(
                "assertion failed\n  expected: {}\n     found: {}",
                values[1].render(),
                values[2].render(),
            )
            .into()),
            ReplValue::Atom(kind) if kind == "test_assert_not_equal" => Err(format!(
                "assertion failed\n  expected: a value different from {}\n     found: {}",
                values[1].render(),
                values[2].render(),
            )
            .into()),
            _ => Err(format!(
                "unexpected test result: {}",
                ReplValue::Tuple(values).render()
            )
            .into()),
        },
        Ok(value) => Err(format!("unexpected test result: {}", value.render()).into()),
        Err(message) => Err(message),
    }
}

pub(super) fn serialize(report: &ShardTestSuiteReport) -> VmRuntimeResult<String> {
    let wire = WireSuiteReport {
        native_image_digest: report.native_image_digest.to_vec(),
        cases: report
            .cases
            .iter()
            .map(|case| WireCaseReport {
                message: case.message.clone(),
                execution_nanoseconds: case.execution_nanoseconds.to_string(),
                benchmark_samples: case.benchmark_samples,
                benchmark_min_nanoseconds: case
                    .benchmark_min_nanoseconds
                    .map(|value| value.to_string()),
                benchmark_p95_nanoseconds: case
                    .benchmark_p95_nanoseconds
                    .map(|value| value.to_string()),
                entered_native_callables: case.entered_native_callables.iter().copied().collect(),
            })
            .collect(),
        covered_callables: report.covered_callables.iter().copied().collect(),
    };
    serde_json::to_string(&wire)
        .map_err(|error| VmRuntimeError::sourced("execution_shard.test_report", "encode", error))
}

pub(super) fn deserialize(encoded: &str) -> VmRuntimeResult<ShardTestSuiteReport> {
    let wire: WireSuiteReport = serde_json::from_str(encoded)
        .map_err(|error| VmRuntimeError::sourced("execution_shard.test_report", "decode", error))?;
    let native_image_digest: [u8; 32] = wire
        .native_image_digest
        .try_into()
        .map_err(|_| "error[execution_shard.test_report]: digest must have 32 bytes".to_string())?;
    let cases = wire
        .cases
        .into_iter()
        .map(|case| {
            Ok(ShardTestCaseReport {
                message: case.message,
                execution_nanoseconds: parse_u128(&case.execution_nanoseconds)?,
                benchmark_samples: case.benchmark_samples,
                benchmark_min_nanoseconds: case
                    .benchmark_min_nanoseconds
                    .as_deref()
                    .map(parse_u128)
                    .transpose()?,
                benchmark_p95_nanoseconds: case
                    .benchmark_p95_nanoseconds
                    .as_deref()
                    .map(parse_u128)
                    .transpose()?,
                entered_native_callables: case.entered_native_callables.into_iter().collect(),
            })
        })
        .collect::<VmRuntimeResult<Vec<_>>>()?;
    Ok(ShardTestSuiteReport {
        native_image_digest,
        cases,
        covered_callables: wire.covered_callables.into_iter().collect(),
    })
}

fn parse_u128(value: &str) -> VmRuntimeResult<u128> {
    value.parse().map_err(|_| {
        format!("error[execution_shard.test_report]: invalid nanosecond value `{value}`").into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_codec_preserves_wide_timings_and_coverage() {
        let report = ShardTestSuiteReport {
            native_image_digest: [9; 32],
            cases: vec![ShardTestCaseReport {
                message: Some("assertion failed\n  expected: 1\n     found: 2".to_string()),
                execution_nanoseconds: u128::MAX,
                benchmark_samples: Some(17),
                benchmark_min_nanoseconds: Some(1),
                benchmark_p95_nanoseconds: Some(u128::MAX - 1),
                entered_native_callables: [7, 11].into_iter().collect(),
            }],
            covered_callables: [7, 11, 13].into_iter().collect(),
        };

        assert_eq!(deserialize(&serialize(&report).unwrap()).unwrap(), report);
    }

    #[test]
    fn report_codec_rejects_malformed_digest_and_timing() {
        let malformed_digest = r#"{"native_image_digest":[1],"cases":[],"covered_callables":[]}"#;
        assert!(deserialize(malformed_digest)
            .unwrap_err()
            .contains("digest must have 32 bytes"));

        let malformed_timing = format!(
            r#"{{"native_image_digest":[{}],"cases":[{{"message":null,"execution_nanoseconds":"not-a-number","benchmark_samples":null,"benchmark_min_nanoseconds":null,"benchmark_p95_nanoseconds":null,"entered_native_callables":[]}}],"covered_callables":[]}}"#,
            vec!["1"; 32].join(",")
        );
        assert!(deserialize(&malformed_timing)
            .unwrap_err()
            .contains("invalid nanosecond value"));
    }
}
