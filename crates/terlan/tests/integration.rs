//! Shared integration harness for compiler acceptance tests.

#[path = "abi1_evidence_producers.rs"]
mod abi1_evidence_producers;
#[path = "direct_aot.rs"]
mod direct_aot;
#[path = "direct_aot_cache.rs"]
mod direct_aot_cache;
#[path = "direct_aot_local_shard.rs"]
mod direct_aot_local_shard;
#[path = "direct_aot_package.rs"]
mod direct_aot_package;
#[path = "managed_continuation_aot.rs"]
mod managed_continuation_aot;
#[path = "tvm_transition_rejection.rs"]
mod tvm_transition_rejection;
#[path = "vm_supervision_runtime.rs"]
mod vm_supervision_runtime;
