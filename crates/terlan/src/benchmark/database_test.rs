use super::*;

/// Verifies direct VM primitive benchmark tracks execute correctness
/// assertions independently from source-level VM execution.
///
/// Inputs:
/// - VM table, actor, and timer primitive benchmark operations.
///
/// Output:
/// - Test passes when all primitive operations complete successfully.
///
/// Transformation:
/// - Prevents the performance baseline from reporting primitive timings
///   before the underlying runtime operations are actually exercised.
#[test]
pub(super) fn vm_runtime_primitive_benchmark_operations_are_executable() {
    measure_vm_process_runtime_primitives().expect("process primitive benchmark");
    measure_vm_scheduler_runtime_primitives().expect("scheduler primitive benchmark");
    measure_vm_resource_runtime_primitives().expect("resource primitive benchmark");
    measure_vm_cancellation_resource_cleanup_primitives()
        .expect("cancellation resource cleanup primitive benchmark");
    measure_vm_table_runtime_primitives().expect("table primitive benchmark");
    measure_vm_actor_runtime_primitives().expect("actor primitive benchmark");
    measure_vm_selective_receive_primitives().expect("selective receive primitive benchmark");
    measure_vm_timer_runtime_primitives().expect("timer primitive benchmark");
}

/// Exercise each native workload across small and large representations.
#[test]
fn map_benchmarks_measure_the_configured_sizes() {
    for &size in MAP_BENCHMARK_SIZES {
        let sample = measure_vm_map_workload(size, 1).expect("measure VM map");
        assert_eq!(
            sample.name,
            format!("terlan_vm_map_insert_lookup_update_size_{size}")
        );
        assert_eq!(sample.iterations, 1);
    }
    run_vm_collision_heavy_map_workload().expect("collision handling");
    run_vm_shared_persistent_map_workload(MAP_STRESS_SIZE).expect("shared updates");
    run_vm_iterator_equality_rendering_map_workload(MAP_STRESS_SIZE).expect("iteration");
    run_vm_mixed_map_workload(MAP_STRESS_SIZE).expect("mixed updates");
}
