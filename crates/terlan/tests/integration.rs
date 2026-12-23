//! Shared integration harness for compiler acceptance tests.

#[path = "abi1_evidence_producers.rs"]
mod abi1_evidence_producers;
#[path = "support/aot_failure.rs"]
mod aot_failure;
#[path = "support/aot_fixture_directory.rs"]
mod aot_fixture_directory;
#[path = "bounded_file_reads.rs"]
mod bounded_file_reads;
#[path = "check_dependencies.rs"]
mod check_dependencies;
#[path = "direct_aot.rs"]
mod direct_aot;
#[path = "direct_aot_cache.rs"]
mod direct_aot_cache;
#[path = "direct_aot_local_shard.rs"]
mod direct_aot_local_shard;
#[path = "direct_aot_package.rs"]
mod direct_aot_package;
#[path = "directory_reuse.rs"]
mod directory_reuse;
#[path = "execution_shard_process.rs"]
mod execution_shard_process;
#[path = "managed_continuation_aot.rs"]
mod managed_continuation_aot;
#[path = "native_bindings.rs"]
mod native_bindings;
#[path = "provider_closure.rs"]
mod provider_closure;
#[path = "selected_reuse.rs"]
mod selected_reuse;
#[path = "string_byte_ranges.rs"]
mod string_byte_ranges;
#[path = "tvm_transition_rejection.rs"]
mod tvm_transition_rejection;
#[path = "vm_command_limits.rs"]
mod vm_command_limits;
#[path = "vm_supervision_runtime.rs"]
mod vm_supervision_runtime;
