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
#[path = "clause_signatures.rs"]
mod clause_signatures;
#[path = "direct_aot.rs"]
mod direct_aot;
#[path = "direct_aot_cache.rs"]
mod direct_aot_cache;
#[path = "direct_aot_local_shard.rs"]
mod direct_aot_local_shard;
#[path = "direct_aot_package.rs"]
mod direct_aot_package;
#[path = "direct_receivers.rs"]
mod direct_receivers;
#[path = "directory_reuse.rs"]
mod directory_reuse;
#[path = "enum_joins.rs"]
mod enum_joins;
#[path = "execution_shard_process.rs"]
mod execution_shard_process;
#[path = "js_receiver_alias.rs"]
mod js_receiver_alias;
#[path = "list_cons.rs"]
mod list_cons;
#[path = "literal_diagnostics.rs"]
mod literal_diagnostics;
#[path = "managed_continuation_aot.rs"]
mod managed_continuation_aot;
#[path = "nested_joins.rs"]
mod nested_joins;
#[path = "provider_closure.rs"]
mod provider_closure;
#[path = "receiver_capabilities.rs"]
mod receiver_capabilities;
#[path = "receiver_variables.rs"]
mod receiver_variables;
#[path = "string_byte_ranges.rs"]
mod string_byte_ranges;
#[path = "tvm_transition_rejection.rs"]
mod tvm_transition_rejection;
#[path = "vm_command_limits.rs"]
mod vm_command_limits;
#[path = "vm_supervision_runtime.rs"]
mod vm_supervision_runtime;
