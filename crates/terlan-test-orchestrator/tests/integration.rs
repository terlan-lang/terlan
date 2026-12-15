//! Shared integration harness for test-orchestrator acceptance tests.

#[path = "support/mod.rs"]
mod support;

#[path = "artifact_retention_make.rs"]
mod artifact_retention_make;
#[path = "cargo_metadata_make.rs"]
mod cargo_metadata_make;
#[path = "command_dispatch.rs"]
mod command_dispatch;
#[path = "compiler_bootstrap_make.rs"]
mod compiler_bootstrap_make;
#[path = "driver_snapshot.rs"]
mod driver_snapshot;
#[path = "generated_artifacts_make.rs"]
mod generated_artifacts_make;
#[path = "hosted_compiler_split.rs"]
mod hosted_compiler_split;
#[path = "hosted_release_make.rs"]
mod hosted_release_make;
#[path = "library_selection.rs"]
mod library_selection;
#[path = "make_coverage.rs"]
mod make_coverage;
#[path = "owned_command.rs"]
mod owned_command;
#[path = "preparation_lease.rs"]
mod preparation_lease;
#[path = "publish_preflight.rs"]
mod publish_preflight;
#[path = "publish_prepare_make.rs"]
mod publish_prepare_make;
#[path = "refresh_plan_make.rs"]
mod refresh_plan_make;
#[path = "release_graph.rs"]
mod release_graph;
#[path = "typed_validator_owner.rs"]
mod typed_validator_owner;
