//! Native-only dynamic HTTP handler image cache.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU64;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

#[cfg(test)]
use crate::runtime::vm::aot_metadata::AotRouterPlan;
use crate::runtime::vm::fixed_scheduler_control::VmFixedSchedulerControl;
use crate::runtime::vm::protocol_task_executor::retire_protocol_resource;
use crate::runtime::vm::pure_native::PureNativeExecutionImage;
use crate::runtime::vm::scheduler::VmSchedulerClass;
use crate::runtime::vm::scheduler_topology::{
    VmFixedActorRoute, VmSchedulerId, VmSchedulerTopology,
};
use crate::runtime::vm::work_stealing::{
    VmWorkDirective, VmWorkStealingConfig, VmWorkStealingPolicy,
};
use crate::runtime::vm::ReplValue;
use crate::support::fingerprint;
use terlan_http_native::routing::Router;
use terlan_http_native::session_service::{SessionHost, SessionService};

use super::handler::WebPackageHandler;
use super::source_path_from_manifest;

mod cache_epoch;
pub(super) use cache_storage::retire_web_root;
#[path = "handler_cache/cache_storage.rs"]
mod cache_storage;
mod callables;
mod http_response;
mod immediate;
pub(super) mod invocation;
pub(super) mod lifecycle;
mod protocol_capability;
mod replay_evidence;
mod request_projection;
#[cfg(test)]
mod router_materialization;
mod session_service;
mod shard_owner;
mod shutdown_hook;
mod source_generation;
mod source_router;
#[cfg(test)]
mod test_loading;
pub(super) use cache_epoch::current as handler_cache_epoch;
use cache_epoch::{advance as advance_cache_epoch, current as current_cache_epoch};
use cache_storage::cache;
#[cfg(test)]
pub(super) use cache_storage::invalidate_vm_handler_cache;
use immediate::{finish_immediate_step, with_current_handler_resource, LocalImmediateShard};
#[cfg(test)]
use router_materialization::materialize_router;
pub(super) use session_service::http_session_maintenance_for;
use session_service::http_session_service_for;
use source_generation::cached_source_entry;
pub(super) use source_generation::stage_source_generation;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(super) use source_generation::{
    install_source_compiler, package_source_generation, run_compiler_daemon,
};
const CACHE_ERROR: &str = "error[serve.aot.cache]: native handler cache lock poisoned";

static HANDLER_CACHE: OnceLock<RwLock<HashMap<PathBuf, HandlerCacheEntry>>> = OnceLock::new();
static NEXT_HANDLER_GENERATION: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static LOCAL_HANDLER_CACHE: RefCell<LocalHandlerCache> =
        RefCell::new(LocalHandlerCache::default());
}

#[derive(Default)]
struct LocalHandlerCache {
    epoch: u64,
    last: Option<LocalHandlerRuntime>,
    runtimes: HashMap<PathBuf, Weak<AotHandlerRuntime>>,
}

struct LocalHandlerRuntime {
    web_root: PathBuf,
    source: String,
    runtime: Weak<AotHandlerRuntime>,
}

#[cfg(test)]
mod closure_invocation_test;
#[cfg(test)]
#[path = "handler_cache_generation_test.rs"]
mod handler_cache_generation_test;
#[cfg(test)]
#[path = "handler_cache_test_support.rs"]
pub(super) mod handler_cache_test_support;
#[cfg(test)]
#[path = "handler_cache/multicore_performance_test.rs"]
mod multicore_performance_test;
#[cfg(test)]
#[path = "handler_cache/response_policy_test.rs"]
mod response_policy_test;

/// One admitted native handler image. It never owns or retains compiler IR.
#[derive(Debug)]
pub(super) struct AotHandlerRuntime {
    module: String,
    generation: Arc<AotHandlerGeneration>,
    router: Option<Router<ReplValue>>,
    router_startup: Option<source_router::RouterStartup>,
    primary_request_projection: Option<PrimaryRequestProjection>,
    request_projections: HashMap<String, HashMap<usize, AdmittedRequestProjection>>,
}

#[derive(Debug)]
struct PrimaryRequestProjection {
    function: String,
    arity: usize,
    projection: AdmittedRequestProjection,
}

#[derive(Clone, Debug)]
struct AdmittedRequestProjection {
    fields: terlan_http_native::RequestFieldProjection,
    scalar_entry: Option<String>,
    scalar_field: Option<usize>,
    suspending: bool,
}

/// One admitted handler generation and its long-lived actor execution shards.
///
/// The immutable image factory and mutable shard share this lifetime so parked
/// continuations keep their exact native generation mapped across hot reloads.
pub(super) struct AotHandlerGeneration {
    shutdown_hook: OnceLock<crate::runtime::vm::pure_native::NativeCallTarget<'static>>,
    identity: u64,
    image: Arc<PureNativeExecutionImage>,
    shards: Vec<LazyAotHandlerShardOwner>,
    scheduler_control: Arc<VmFixedSchedulerControl<shard_owner::AotSchedulerPublication>>,
    active_actors: Vec<AtomicUsize>,
    next_actor_route: AtomicU64,
    work_policy: Mutex<VmWorkStealingPolicy>,
    work_metrics: AotGeneratedWorkMetrics,
}

/// Lazily started asynchronous owner for calls that actually suspend.
///
/// Ordinary HTTP calls execute inside the protocol owner's `LocalImmediateShard`
/// and never materialize this second thread or its duplicate mutable VM state.
struct LazyAotHandlerShardOwner {
    scheduler: VmSchedulerId,
    image: Arc<PureNativeExecutionImage>,
    control: Arc<VmFixedSchedulerControl<shard_owner::AotSchedulerPublication>>,
    failure: Arc<Mutex<Option<String>>>,
    owner: OnceLock<Result<shard_owner::AotHandlerShardOwner, String>>,
}

impl LazyAotHandlerShardOwner {
    fn new(
        scheduler: VmSchedulerId,
        image: Arc<PureNativeExecutionImage>,
        control: Arc<VmFixedSchedulerControl<shard_owner::AotSchedulerPublication>>,
        failure: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            scheduler,
            image,
            control,
            failure,
            owner: OnceLock::new(),
        }
    }

    fn get(&self) -> Result<&shard_owner::AotHandlerShardOwner, String> {
        match self.owner.get_or_init(|| {
            let shard = self.image.spawn_shard_on_scheduler(self.scheduler)?;
            shard_owner::AotHandlerShardOwner::spawn(
                self.scheduler,
                shard,
                Arc::clone(&self.control),
                Arc::clone(&self.failure),
            )
        }) {
            Ok(owner) => Ok(owner),
            Err(error) => Err(error.clone()),
        }
    }

    fn initialized(&self) -> Option<&shard_owner::AotHandlerShardOwner> {
        self.owner.get().and_then(|owner| owner.as_ref().ok())
    }
}

impl Deref for LazyAotHandlerShardOwner {
    type Target = shard_owner::AotHandlerShardOwner;

    fn deref(&self) -> &Self::Target {
        self.get()
            .expect("test-accessed asynchronous AOT owner must start")
    }
}

/// Shard-wide generated queue coordination counters.
#[derive(Debug, Default)]
struct AotGeneratedWorkMetrics {
    steal_attempts: AtomicU64,
    transferred: AtomicU64,
    failed_steals: AtomicU64,
    backoff_directives: AtomicU64,
    priority_transferred: AtomicU64,
    normal_transferred: AtomicU64,
    background_transferred: AtomicU64,
}

/// Immutable generated queue coordination evidence.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AotGeneratedWorkMetricsSnapshot {
    steal_attempts: u64,
    transferred: u64,
    failed_steals: u64,
    backoff_directives: u64,
    priority_transferred: u64,
    normal_transferred: u64,
    background_transferred: u64,
}

impl AotHandlerGeneration {
    fn load(
        image: &Path,
        sessions: SessionService<impl SessionHost + 'static>,
    ) -> Result<Self, String> {
        let scheduler_count = VmSchedulerTopology::from_environment()?.width();
        Self::load_with_shard_count(image, sessions, scheduler_count)
    }

    fn load_with_shard_count(
        image: &Path,
        sessions: SessionService<impl SessionHost + 'static>,
        shard_count: usize,
    ) -> Result<Self, String> {
        Self::load_with_shard_count_and_failure(image, sessions, shard_count, None)
    }

    /// Injects a deterministic partial-startup failure for lifecycle tests.
    #[cfg(test)]
    fn load_with_start_failure(
        image: &Path,
        sessions: SessionService<impl SessionHost + 'static>,
        shard_count: usize,
        fail_at: usize,
    ) -> Result<Self, String> {
        Self::load_with_shard_count_and_failure(image, sessions, shard_count, Some(fail_at))
    }

    /// Starts one complete fixed-scheduler generation or tears it all down.
    fn load_with_shard_count_and_failure(
        image: &Path,
        sessions: SessionService<impl SessionHost + 'static>,
        shard_count: usize,
        _fail_at: Option<usize>,
    ) -> Result<Self, String> {
        if shard_count == 0 {
            return Err(
                "error[serve.aot.shard_count]: at least one execution shard is required"
                    .to_string(),
            );
        }
        let topology = VmSchedulerTopology::new(shard_count)?;
        let identity = NEXT_HANDLER_GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |identity| {
                identity.checked_add(1)
            })
            .map_err(|_| "error[serve.aot.generation]: identity exhausted".to_string())?;
        let image = Arc::new(PureNativeExecutionImage::load_with_native_services(
            image,
            sessions.native_services().map_err(String::from)?,
        )?);
        let scheduler_control = Arc::new(VmFixedSchedulerControl::default());
        let scheduler_failure = Arc::new(Mutex::new(None));
        let shards = topology
            .schedulers()
            .map(|scheduler| {
                LazyAotHandlerShardOwner::new(
                    scheduler,
                    Arc::clone(&image),
                    Arc::clone(&scheduler_control),
                    Arc::clone(&scheduler_failure),
                )
            })
            .collect();
        let generation = Self {
            shutdown_hook: OnceLock::new(),
            identity,
            image,
            shards,
            scheduler_control,
            active_actors: (0..shard_count).map(|_| AtomicUsize::new(0)).collect(),
            next_actor_route: AtomicU64::new(1),
            work_policy: Mutex::new(VmWorkStealingPolicy::new(
                shard_count,
                VmWorkStealingConfig::default(),
            )?),
            work_metrics: AotGeneratedWorkMetrics::default(),
        };
        if let Some(fail_at) = _fail_at {
            for scheduler in topology.schedulers().take(fail_at) {
                generation.shard(scheduler.index())?;
            }
            return Err(format!(
                "error[serve.aot.shard_start_injected]: scheduler {fail_at} startup failed"
            ));
        }
        Ok(generation)
    }

    /// Reserves the deterministic home scheduler for a new actor route.
    ///
    /// Stable actors never call this again. Monotonic shard-global identities
    /// distribute evenly while every continuation remains pinned to its home.
    fn route_new_actor(&self) -> Result<VmFixedActorRoute, String> {
        let actor = self
            .next_actor_route
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| "error[vm.actor_route]: actor route identity exhausted".to_string())?;
        let actor = NonZeroU64::new(actor)
            .ok_or_else(|| "error[vm.actor_route]: actor route identity is zero".to_string())?;
        let topology = VmSchedulerTopology::new(self.shards.len())?;
        let route = topology.route(actor);
        let index = route.scheduler().index();
        self.active_actors[index].fetch_add(1, Ordering::Relaxed);
        Ok(route)
    }

    /// Reserves an identity whose immutable home is the calling VM owner.
    fn route_new_actor_on(&self, scheduler: VmSchedulerId) -> Result<VmFixedActorRoute, String> {
        let width = u64::try_from(self.shards.len())
            .map_err(|_| "error[vm.actor_route]: shard width overflow".to_string())?;
        if scheduler.index() >= self.shards.len() {
            return Err(format!(
                "error[vm.actor_route]: scheduler {} is not admitted by width {}",
                scheduler.index(),
                self.shards.len()
            ));
        }
        let base = self
            .next_actor_route
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(width)
            })
            .map_err(|_| "error[vm.actor_route]: actor route identity exhausted".to_string())?;
        let current_home = (base - 1) % width;
        let offset = (scheduler.index() as u64 + width - current_home) % width;
        let actor = base
            .checked_add(offset)
            .and_then(NonZeroU64::new)
            .ok_or_else(|| "error[vm.actor_route]: actor route identity overflow".to_string())?;
        let topology = VmSchedulerTopology::new(self.shards.len())?;
        let route = topology.route(actor);
        debug_assert_eq!(route.scheduler(), scheduler);
        self.active_actors[scheduler.index()].fetch_add(1, Ordering::Relaxed);
        Ok(route)
    }

    fn release_actor_route(&self, index: usize) {
        let prior = self.active_actors[index].fetch_sub(1, Ordering::Relaxed);
        debug_assert!(prior > 0, "actor route reservation underflow");
    }

    fn shard(&self, index: usize) -> Result<&shard_owner::AotHandlerShardOwner, String> {
        self.shards
            .get(index)
            .ok_or_else(|| {
                format!("error[serve.aot.shard_route]: execution shard {index} is not admitted")
            })?
            .get()
    }

    /// Moves one parked actor through the generation-qualified owner protocol.
    #[cfg(test)]
    fn migrate_actor(
        &self,
        source: VmFixedActorRoute,
        owner: crate::runtime::vm::process::VmProcessId,
        destination_index: usize,
    ) -> Result<VmFixedActorRoute, String> {
        let source_index = source.scheduler().index();
        if source_index == destination_index {
            return Ok(source);
        }
        let source_owner = self.shard(source_index)?;
        let destination_owner = self.shard(destination_index)?;
        let ticket = self
            .scheduler_control
            .begin_migration(source, destination_owner.scheduler())?;
        let destination = ticket.destination();
        let transfer = match source_owner.detach_migration(source, owner) {
            Ok(transfer) => transfer,
            Err(reason) => {
                let abort = self.scheduler_control.abort_migration(ticket);
                return Err(combine_migration_error(reason, abort.err()));
            }
        };
        match destination_owner.import_migration(destination, transfer) {
            Ok(crate::runtime::vm::pure_native::PureNativeActorImportOutcome::Ready) => {
                match self.scheduler_control.complete_migration(ticket) {
                    Ok(route) => {
                        let prior =
                            self.active_actors[source_index].fetch_sub(1, Ordering::Relaxed);
                        debug_assert!(prior > 0, "migration source reservation underflow");
                        self.active_actors[destination_index].fetch_add(1, Ordering::Relaxed);
                        Ok(route)
                    }
                    Err(reason) => {
                        let rollback = destination_owner
                            .detach_migration(destination, owner)
                            .and_then(|transfer| {
                                source_owner
                                    .import_migration(source, transfer)
                                    .map_err(|failure| failure.reason().to_string())
                                    .and_then(|outcome| outcome.require_ready())
                            });
                        Err(combine_migration_error(reason, rollback.err()))
                    }
                }
            }
            Ok(crate::runtime::vm::pure_native::PureNativeActorImportOutcome::Cancelled(
                reason,
            )) => {
                let cleanup = self
                    .scheduler_control
                    .complete_migration(ticket)
                    .and_then(|route| self.scheduler_control.discard(route));
                Err(combine_migration_error(reason, cleanup.err()))
            }
            Err(failure) => {
                let reason = failure.reason().to_string();
                let rollback = match failure.into_transfer() {
                    Some(transfer) => source_owner
                        .import_migration(source, transfer)
                        .map_err(|failure| failure.reason().to_string())
                        .and_then(|outcome| outcome.require_ready()),
                    None => Err(
                        "error[serve.aot.migration_lost]: destination owner lost actor transfer"
                            .to_string(),
                    ),
                };
                let abort = self.scheduler_control.abort_migration(ticket);
                Err(combine_migration_error(
                    combine_migration_error(reason, rollback.err()),
                    abort.err(),
                ))
            }
        }
    }

    /// Moves at most one queued generated continuation between owner threads.
    fn steal_one_runnable_in_class(
        &self,
        source_index: usize,
        destination_index: usize,
        class: VmSchedulerClass,
    ) -> Result<Option<VmFixedActorRoute>, String> {
        if source_index == destination_index {
            return Err(
                "error[vm.work_stealing.destination]: source and destination match".to_string(),
            );
        }
        let source_owner = self.shard(source_index)?;
        let destination_owner = self.shard(destination_index)?;
        let Some(transfer) =
            source_owner.detach_runnable_to(destination_owner.scheduler(), class)?
        else {
            return Ok(None);
        };
        let destination = transfer.destination();
        self.move_actor_reservation(source_index, destination_index);
        match destination_owner.import_runnable(destination, transfer) {
            Ok(()) => Ok(Some(destination)),
            Err(failure) => {
                self.move_actor_reservation(destination_index, source_index);
                let reason = failure.reason().to_string();
                let Some(transfer) = failure.into_transfer() else {
                    return Err(format!(
                        "{reason}; error[vm.work_stealing.transfer_lost]: destination owner consumed actor envelope"
                    ));
                };
                let route_rollback = self
                    .scheduler_control
                    .begin_migration(destination, source_owner.scheduler())
                    .and_then(|ticket| self.scheduler_control.complete_migration(ticket));
                let rollback = match route_rollback {
                    Ok(route) => source_owner
                        .import_runnable(route, transfer)
                        .map_err(|failure| failure.reason().to_string()),
                    Err(error) => Err(error),
                };
                Err(combine_migration_error(reason, rollback.err()))
            }
        }
    }

    /// Applies bounded policy decisions to live generated owner snapshots.
    fn rebalance_generated_queues(&self) {
        let snapshots = match self
            .shards
            .iter()
            .map(|shard| shard.runnable_snapshot())
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(snapshots) => snapshots,
            Err(_) => return,
        };
        let Ok(mut policy) = self.work_policy.lock() else {
            return;
        };
        for thief in self.shards.iter().map(|owner| owner.scheduler()) {
            let Ok(directive) = policy.decide(thief, &snapshots) else {
                return;
            };
            match directive {
                VmWorkDirective::Steal(plan) => {
                    self.work_metrics
                        .steal_attempts
                        .fetch_add(1, Ordering::Relaxed);
                    let mut transferred = 0;
                    for _ in 0..plan.maximum_actors() {
                        match self.steal_one_runnable_in_class(
                            plan.victim().index(),
                            plan.thief().index(),
                            plan.class(),
                        ) {
                            Ok(Some(_)) => transferred += 1,
                            Ok(None) => break,
                            Err(_) => {
                                self.work_metrics
                                    .failed_steals
                                    .fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    self.work_metrics
                        .transferred
                        .fetch_add(transferred as u64, Ordering::Relaxed);
                    let class_counter = match plan.class() {
                        VmSchedulerClass::Priority => &self.work_metrics.priority_transferred,
                        VmSchedulerClass::Normal => &self.work_metrics.normal_transferred,
                        VmSchedulerClass::Background => &self.work_metrics.background_transferred,
                    };
                    class_counter.fetch_add(transferred as u64, Ordering::Relaxed);
                    let _ = policy.record_steal_result(thief, transferred);
                }
                VmWorkDirective::Backoff(_) => {
                    self.work_metrics
                        .backoff_directives
                        .fetch_add(1, Ordering::Relaxed);
                }
                VmWorkDirective::ServeLocal(_) | VmWorkDirective::Sleep => {}
            }
        }
    }

    /// Returns generated queue coordination evidence for focused tests.
    #[cfg(test)]
    fn work_metrics(&self) -> AotGeneratedWorkMetricsSnapshot {
        AotGeneratedWorkMetricsSnapshot {
            steal_attempts: self.work_metrics.steal_attempts.load(Ordering::Relaxed),
            transferred: self.work_metrics.transferred.load(Ordering::Relaxed),
            failed_steals: self.work_metrics.failed_steals.load(Ordering::Relaxed),
            backoff_directives: self.work_metrics.backoff_directives.load(Ordering::Relaxed),
            priority_transferred: self
                .work_metrics
                .priority_transferred
                .load(Ordering::Relaxed),
            normal_transferred: self.work_metrics.normal_transferred.load(Ordering::Relaxed),
            background_transferred: self
                .work_metrics
                .background_transferred
                .load(Ordering::Relaxed),
        }
    }

    /// Transfers one live actor reservation before destination service starts.
    fn move_actor_reservation(&self, source: usize, destination: usize) {
        let prior = self.active_actors[source].fetch_sub(1, Ordering::Relaxed);
        debug_assert!(prior > 0, "actor reservation transfer underflow");
        self.active_actors[destination].fetch_add(1, Ordering::Relaxed);
    }

    fn has_export(&self, function: &str, arity: usize) -> bool {
        self.image.has_export(function, arity)
    }

    #[cfg(test)]
    fn completed_call_count(&self) -> Result<u64, String> {
        self.shards
            .iter()
            .filter_map(LazyAotHandlerShardOwner::initialized)
            .try_fold(0_u64, |total, shard| {
                shard.completed_call_count().and_then(|count| {
                    total.checked_add(count).ok_or_else(|| {
                        "error[serve.aot.completed_count]: call count overflow".to_string()
                    })
                })
            })
    }
}

/// Appends rollback context without hiding the primary migration failure.
fn combine_migration_error(primary: String, rollback: Option<String>) -> String {
    match rollback {
        Some(rollback) => format!("{primary}; error[serve.aot.migration_rollback]: {rollback}"),
        None => primary,
    }
}

impl Drop for AotHandlerGeneration {
    fn drop(&mut self) {
        let _ = retire_protocol_resource(self.identity);
        for shard in &self.shards {
            if let Some(shard) = shard.initialized() {
                let _ = shard.shutdown();
            }
        }
        let _ = self.scheduler_control.shutdown();
        if let Some(target) = self.shutdown_hook.take() {
            if let Err(error) = self.finish_router(target) {
                eprintln!("error[serve.aot.shutdown_hook]: {error}");
            }
        }
    }
}

impl AotHandlerRuntime {
    pub(super) fn has_function(&self, module: &str, function: &str, arity: usize) -> bool {
        if module != self.module {
            return false;
        }
        // Source router execution and descriptor validation happen once during
        // generation admission, not on each request.
        if function == "router" && arity == 0 {
            return self.router.is_some();
        }
        self.generation
            .has_export(&format!("{module}.{function}"), arity)
    }

    /// Executes one native callback that is required to complete immediately.
    ///
    /// A suspended callback is cancelled under its request-owned shard and
    /// rejected. External wake values may enter only through the typed
    /// invocation APIs used by request and channel event pumps.
    pub(super) fn execute_immediate_native(
        &self,
        module: &str,
        function: &str,
        args: Vec<ReplValue>,
        _output: &mut dyn FnMut(&str),
    ) -> Result<ReplValue, String> {
        if module != self.module {
            return Err(format!(
                "error[serve.aot.module_missing]: native handler image `{}` does not own module `{module}`",
                self.module
            ));
        }
        if let Some(value) = with_current_handler_resource(
            &self.generation,
            |scheduler| {
                LocalImmediateShard::new(
                    self.generation.image.spawn_shard_on_scheduler(scheduler)?,
                    module,
                    function,
                    args.len(),
                )
            },
            |local: &mut LocalImmediateShard| local.call(module, function, &args),
        )? {
            return Ok(value);
        }
        finish_immediate_step(self.begin_request_invocation(module, function, args)?)
    }

    #[cfg(test)]
    fn completed_call_count(&self) -> Result<u64, String> {
        self.generation.completed_call_count()
    }
}

#[derive(Clone)]
struct HandlerCacheEntry {
    web_root: PathBuf,
    checksum: String,
    runtime: Arc<AotHandlerRuntime>,
    compatibility: source_generation::ServeGenerationCompatibility,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    persisted: source_generation::PersistedServeGeneration,
}

/// Inspect only loaded generations belonging to this application. A concurrent
/// cache publication can make a sample unavailable. Never run startup callbacks
/// or wait for a compilation to complete from the signal handling loop.
#[cfg(unix)]
pub(super) fn admission_pressure(
    web_root: &Path,
) -> Option<std::collections::BTreeMap<String, terlan_http_native::routing::AdmissionSnapshot>> {
    let Some(cache) = HANDLER_CACHE.get() else {
        return Some(Default::default());
    };
    let entries = cache.try_read().ok()?;
    Some(
        entries
            .values()
            .filter(|entry| entry.web_root == web_root)
            .filter_map(|entry| {
                let runtime = &entry.runtime;
                Some((runtime.module.clone(), runtime.admission_snapshot()?))
            })
            .collect(),
    )
}

/// Request lease over one immutable native handler generation.
pub(super) struct VmHandlerRuntimeLease(Arc<AotHandlerRuntime>);

impl VmHandlerRuntimeLease {
    pub(super) fn vm(&self) -> &AotHandlerRuntime {
        &self.0
    }

    /// Transfers the pinned generation to a long-lived source invocation.
    pub(super) fn into_runtime(self) -> Arc<AotHandlerRuntime> {
        self.0
    }
}

pub(super) fn cached_vm_handler_for_manifest(
    web_root: &Path,
    project_root: &Path,
    handler: &WebPackageHandler,
) -> Result<Arc<AotHandlerRuntime>, String> {
    cached_runtime_for_manifest(web_root, project_root, handler)
}

pub(super) fn cached_vm_handler_runtime_for_manifest(
    web_root: &Path,
    project_root: &Path,
    handler: &WebPackageHandler,
) -> Result<VmHandlerRuntimeLease, String> {
    Ok(VmHandlerRuntimeLease(cached_runtime_for_manifest(
        web_root,
        project_root,
        handler,
    )?))
}

/// Resolves the common request handler without repeating project/path lookup.
pub(super) fn cached_vm_handler_runtime_for_request(
    web_root: &Path,
    handler: &WebPackageHandler,
) -> Result<VmHandlerRuntimeLease, String> {
    let source = handler.source.as_ref().ok_or_else(|| {
        format!(
            "error[serve_runtime]: dynamic handler `{}.{}/{}` is missing source metadata",
            handler.module, handler.function, handler.arity
        )
    })?;
    if let Some(runtime) = local_cached_runtime_for_handler(web_root, &source.path) {
        return Ok(VmHandlerRuntimeLease(runtime));
    }
    let project_root = super::manifest::adjacent_project_root(web_root).ok_or_else(|| {
        "error[serve_runtime]: dynamic handlers require an adjacent project root".to_string()
    })?;
    Ok(VmHandlerRuntimeLease(cached_runtime_for_manifest(
        web_root,
        &project_root,
        handler,
    )?))
}

/// Executes through the active owner-local generation without incrementing
/// its shared reference count on every request.
pub(super) fn with_cached_vm_handler_runtime_for_request<R>(
    web_root: &Path,
    handler: &WebPackageHandler,
    operation: impl FnOnce(&AotHandlerRuntime) -> R,
) -> Result<R, String> {
    let source = handler.source.as_ref().ok_or_else(|| {
        format!(
            "error[serve_runtime]: dynamic handler `{}.{}/{}` is missing source metadata",
            handler.module, handler.function, handler.arity
        )
    })?;
    let epoch = current_cache_epoch();
    let mut operation = Some(operation);
    if let Some(result) = LOCAL_HANDLER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != epoch {
            cache.last = None;
            cache.runtimes.clear();
            cache.epoch = epoch;
        }
        let last = cache.last.as_ref()?;
        (last.web_root == web_root && last.source == source.path)
            .then(|| last.runtime.upgrade())
            .flatten()
            .map(|runtime| {
                operation
                    .take()
                    .expect("owner-local handler operation runs exactly once")(
                    runtime.as_ref()
                )
            })
    }) {
        return Ok(result);
    }
    let runtime = cached_vm_handler_runtime_for_request(web_root, handler)?;
    Ok(operation
        .take()
        .expect("cache miss retains the handler operation")(
        runtime.vm(),
    ))
}

fn cached_runtime_for_manifest(
    web_root: &Path,
    project_root: &Path,
    handler: &WebPackageHandler,
) -> Result<Arc<AotHandlerRuntime>, String> {
    let source = handler.source.as_ref().ok_or_else(|| {
        format!(
            "error[serve_runtime]: dynamic handler `{}.{}/{}` is missing source metadata",
            handler.module, handler.function, handler.arity
        )
    })?;
    if let Some(runtime) = local_cached_runtime_for_handler(web_root, &source.path) {
        return Ok(runtime);
    }
    let source_path = source_path_from_manifest(project_root, &source.path).ok_or_else(|| {
        format!(
            "error[serve.aot.source_path]: dynamic handler source path `{}` is unsafe",
            source.path
        )
    })?;
    if let Some(runtime) = local_cached_runtime(&source_path) {
        remember_local_handler_runtime(web_root, &source.path, &runtime);
        return Ok(runtime);
    }
    let entry = cached_source_entry(web_root, &source_path, &handler.module)?;
    remember_local_runtime(source_path, &entry.runtime);
    remember_local_handler_runtime(web_root, &source.path, &entry.runtime);
    Ok(entry.runtime)
}

/// Hits the most recently used handler by borrowed request metadata only.
fn local_cached_runtime_for_handler(
    web_root: &Path,
    source: &str,
) -> Option<Arc<AotHandlerRuntime>> {
    let epoch = current_cache_epoch();
    LOCAL_HANDLER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != epoch {
            cache.last = None;
            cache.runtimes.clear();
            cache.epoch = epoch;
        }
        let last = cache.last.as_ref()?;
        (last.web_root == web_root && last.source == source)
            .then(|| last.runtime.upgrade())
            .flatten()
    })
}

fn remember_local_handler_runtime(web_root: &Path, source: &str, runtime: &Arc<AotHandlerRuntime>) {
    let epoch = current_cache_epoch();
    LOCAL_HANDLER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != epoch {
            cache.last = None;
            cache.runtimes.clear();
            cache.epoch = epoch;
        }
        cache.last = Some(LocalHandlerRuntime {
            web_root: web_root.to_path_buf(),
            source: source.to_string(),
            runtime: Arc::downgrade(runtime),
        });
    });
}

/// Resolves an admitted immutable generation without a process-wide lock.
fn local_cached_runtime(source_path: &Path) -> Option<Arc<AotHandlerRuntime>> {
    let epoch = current_cache_epoch();
    LOCAL_HANDLER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != epoch {
            cache.last = None;
            cache.runtimes.clear();
            cache.epoch = epoch;
        }
        cache.runtimes.get(source_path).and_then(Weak::upgrade)
    })
}

/// Remembers only a weak generation reference on one fixed protocol owner.
fn remember_local_runtime(source_path: PathBuf, runtime: &Arc<AotHandlerRuntime>) {
    let epoch = current_cache_epoch();
    LOCAL_HANDLER_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != epoch {
            cache.last = None;
            cache.runtimes.clear();
            cache.epoch = epoch;
        }
        cache.runtimes.insert(source_path, Arc::downgrade(runtime));
    });
}
