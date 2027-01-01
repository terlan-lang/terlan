# Std VM Internals

This directory owns Terlan VM process-oriented standard-library modules. Its
runtime APIs expose reliability, supervision, process, and messaging
concepts for targets that provide a VM process runtime. Ordinary source values
such as `Timeout` do not themselves require runtime services.

## Responsibilities

- Define typed wrappers for VM process-oriented abstractions.
- Keep actor, supervision, and messaging APIs under `std.vm.*`.
- Avoid leaking VM-only behavior into portable `std.core` modules.
- Preserve room for default trait-style behavior where runtime abstractions share
  process contracts.

## Public Surface

- `std.vm.Agent`: stateful process helper.
- `std.vm.Process`: process spawning and messaging contract.
- `std.vm.Task`: task-style asynchronous process contract.
- `std.vm.GenServer` and `std.vm.Supervisor`: supervision-shaped process
  modules.
- `std.vm.Bytes`: runtime-owned binary protocol frames.
- `std.vm.Timeout`: source-owned finite and unbounded timeout values.
- `std.vm.Tcp`: TCP contracts awaiting native lowering.
- `std.vm.Port`: external OS process and runtime port lifecycle operations.
- `std.vm.Cluster` provides actor-owned profiles, immutable membership views
  and bounded local transport sessions. Callers supply peers and ticks.
  Sessions construct and classify frames without opening network connections.
- `std.vm.DistributedState` provides actor-owned state, conflict policies,
  ordered snapshots and bounded logical checkpoint encoding.
- `std.vm.DistributedStorage` provides volatile checkpoints, transactional
  appends, schema changes and compaction. Only local storage is available
  in the self-hosted runtime.
- `std.vm.ModelSync`: VM-owned model key, optimistic version, write/delete,
  conflict, and adapter capability descriptors.
- `std.vm.PersistentActor`: Terlan-owned persistent actor ID, typed snapshot schema
  id, retention policy, redaction policy, snapshot plan, replay plan, mailbox
  checkpoint, mailbox restore plan, timer checkpoint, timer restore plan, and
  package store binding descriptors.
- `std.vm.Fault`: VM-owned distributed fault policy, recovery-window, failure,
  and migration-rollback descriptors.
- `std.vm.Scheduler`: VM-owned distributed placement, shard-affinity, migration,
  and scheduler-event descriptors.

## Core Model

VM modules model runtime behaviors that are meaningful only when the target
runtime can provide processes, supervision, and message passing. Terlan source
must import these modules explicitly, and target validation owns rejection for
non-VM-capable targets.

`std.vm` must keep a strict boundary between runtime mechanics and runtime
policy.

The Rust VM owns mechanics that require scheduler, memory, resource, or failure
control: process identity, spawn, mailbox send/receive, selective receive,
timers, cancellation, links, monitors, supervision mechanics, resource
ownership, parked-process wakeups, and NativeBoundary lifecycle.

Terlan stdlib owns policy that can be expressed as source: GenServer-style
call/cast/state loops, Agent-style state cells, Task orchestration, supervisor
convenience APIs, persistent actor protocols, and typed service frameworks.
These modules should compile to VMIR like any other Terlan code and use
lower-level VM primitives instead of introducing framework-specific VMIR opcodes
or `native` implementations for behavior that can be written in Terlan.

`Timeout.milliseconds`, `Timeout.forever`, and `Timeout.wakes_after` are
ordinary Terlan implementations with no native dispatch or compiler intrinsic.
The private value stores an optional non-negative millisecond count. Finite
construction returns `None` for a negative duration, and a negative elapsed
count never wakes a timeout. Deadline checks compare counts directly, including
at the largest `Int`, without clock reads or sleeps.
This value model does not schedule timers. Native lowering for TCP remains
unavailable.

Import `Command` and `EnvVar` from `std.vm.Port`. Use
`Command(executable, arguments, environment).open()` to start a child on
Linux x86-64. Interpreted programs require `--allow-process`. Grant it
only to trusted programs. The opening actor owns the opaque handle.
Writes send the entire byte buffer. Reads return up to 64 KiB from stdout.
A timeout leaves the port open. The child’s stderr goes to `/dev/null`.
Call `port.close()` to stop and reap the child before continuing. Actor
exit also releases outstanding ports. Invalid commands and launch failures return
`InvalidCommand` and `PortSpawnFailed` respectively in `Error.code`.
The compiler’s `check_ports` suite exercises ownership, cancellation and
byte I/O in native and interpreted programs.

For bounded one-shot child commands with live output, use
[`std.system.Process`](../system/Process.terl) on Linux x86-64.
`command.stream(4096)` starts a child with the configured stdin, deadline
and combined byte limit. Read `next_chunk()` until the source is `exit`,
checking for cancellation on `pending`. Handle `stdout` and `stderr` as
separate byte sequences. Call `close()` on every path, including after exit.
The [process tests](../system/ProcessTest.terl) exercise partial reads and
the [ownership test](../system/ProcessStreamTest.terl) checks actor isolation.
The [process tree tests](../system/ProcessTreeTest.terl) cover detached
workers on close, actor exit, deadline, overflow and command completion.
The supervisor requires procfs and Linux pidfd support.

Run `terlc test std/vm/TimeoutTest.terl` for the source deadline checks.
The Rust `timeout_source_test` integration tests additionally verify explicit
negative-input behavior and compile an edited local module to prove source
authority.

Magic lowering is acceptable only for thin wrappers around real VM primitives.
For example, `Process.receive`, timer creation, link/monitor operations, or
resource cleanup may be primitive. GenServer timeout policy, stale reply
handling, callback dispatch, and state-transition ordering should be readable
and testable as Terlan stdlib code.

The main flow is:

1. Source imports a `std.vm.*` module explicitly.
2. Type checking validates the selected target can provide the VM contract.
3. The VM lowers the typed surface to runtime process operations.

Important invariants:

- VM-only APIs stay under `std.vm`.
- Process protocols are typed at the Terlan boundary.
- A monitor installed before a failure can read the original sealed
  `Effect.FailureReason` with `watch.failure()`. Linked exits preserve the
  same reason. Normal completion, cancellation and a live peer all return
  `None`, so use the reply protocol to determine whether the peer is down.
  Only the owner can inspect a watch. Reading is repeatable until
  `demonitor`, `receive_reply` or `receive_until` consumes it.
- Use `Port` for child process ownership and `std.system.Process` for bounded
  child I/O. TCP and port byte operations cannot yet run on the VM.

## Runtime Mechanics Versus Runtime Policy

The VM owns hard runtime primitives: process spawn, process identity, mailbox
send/receive, selective receive, timers, cancellation, links, monitors,
supervision mechanics, scheduler accounting, resource cleanup, and native
parking/resume.

High-level service semantics belong in Terlan stdlib. `Agent`, `Task`,
`GenServer`, `Supervisor` policy helpers, persistent actors, and typed service
loops should be implemented as Terlan modules over lower-level `std.vm`
primitives whenever the behavior can be expressed safely in source.

Magic lowering is reserved for thin primitive wrappers. It may expose VM-owned
operations to Terlan code, but it must not become the hidden implementation of a
framework abstraction whose behavior should be readable, testable, and
replaceable as stdlib code.

This split keeps `std.vm` serious: application-level reliability policy remains
source-visible, while the VM stays focused on the mechanics that require runtime
ownership.

## Waiting for replies

`Task`, `Agent` and `GenServer` select the first reply matching the request ID
and reply type. Waiting leaves other messages in their original order. Give
each outstanding request in the same mailbox a distinct ID, even across
different servers of the same type. A skipped reply remains available to
`await_reply`. Reusing an ID while an earlier reply can still arrive may
select that earlier reply.

## Integration Points

- Terlan VM execution owns runtime behavior.

## Edge Cases

- Process cleanup and failure semantics belong to the selected VM runtime
  contract.
- Non-VM-capable targets must reject these modules before artifact emission.

## Types And Interfaces

`Agent[T]`
: Runtime-backed state process abstraction.

`Task[T]`
: Runtime-backed asynchronous result abstraction.

`Bytes`
: Runtime-owned binary protocol frame.

`TcpSocket`
: Runtime-owned TCP socket handle.

`Port`
: Runtime-owned external process or port handle.

`Profile`, `Membership`, `Session`, `Frame`
: Runtime-owned distributed coordination and transport descriptors.

`DistributedState.Scope`, `DistributedState.Version`, `DistributedState.Policy`,
`DistributedState.Store`, `DistributedState.Entry`, `DistributedState.Outcome`,
`DistributedState.Conflict`, `DistributedState.Snapshot`, `DistributedState.Checkpoint`
: A store serializes writes through an actor. A snapshot can restore an
  independent store or encode its sorted entries as a logical checkpoint.
  The encoding retains the declared schema of each value, including empty
  containers. Only the creating actor can read or restore the checkpoint.

`DistributedStorage.Mode`, `DistributedStorage.Policy`,
`DistributedStorage.Adapter`, `DistributedStorage.Snapshot`,
`DistributedStorage.Outcome`
: Use `DistributedStorage.force_local().adapter()` for an actor-owned journal.
  Closing and reopening the same adapter preserves its sequence watermark.
  Exiting the owner releases the journal. A local flush acknowledges memory
  only. Requesting a durable or cluster policy grants no host authority.

`ModelSync.Key`, `ModelSync.Version`, `ModelSync.Write`, `ModelSync.Delete`,
`ModelSync.Conflict`, `ModelSync.Capability`, `ModelSync.AdapterContract`,
`ModelSync.PersistentActorAdapter`, `ModelSync.PackageStoreAdapter`
: Runtime-owned model synchronization descriptors for source-visible
  optimistic concurrency, typed write/delete plans, stale-write conflict
  metadata, portable adapter capability declarations, and persistent actor
  or package store adapter bindings.

`PersistentActor.ActorId`, `PersistentActor.SchemaId`,
`PersistentActor.SchemaDeclaration`, `PersistentActor.RetentionPolicy`,
`PersistentActor.RedactionPolicy`, `PersistentActor.SnapshotPlan[State]`,
`PersistentActor.ReplayPlan`,
`PersistentActor.ResourceCheckpoint`, `PersistentActor.ResourceRestorePlan`,
`PersistentActor.MailboxCheckpoint`, `PersistentActor.MailboxRestorePlan`,
`PersistentActor.TimerCheckpoint`, `PersistentActor.TimerRestorePlan`,
`PersistentActor.PackageStoreBinding`
: Immutable Terlan descriptors for actor
  identity, typed snapshot schema identity, schema declarations, snapshot write
  plans, retention policies, redaction policies, replay schema expectations,
  durable resource checkpoints, restart resource restore plans, mailbox
  checkpoints, restart mailbox restore plans, actor-owned timer checkpoints,
  restart timer restore plans, and package-owned storage bindings.
  A snapshot retains the original state and its type. The state must implement
  Persistable. Descriptor creation validates text and counters before returning
  a plan. It performs no storage operations.

`Policy`, `State`, `Transition`, `Recovery`, `Failure`, `Rollback`
: Runtime-owned distributed fault and recovery descriptors for heartbeat
  suspicion, partition isolation, bounded recovery, and migration rollback.

`Node`, `Scheduler`, `Policy`, `Placement`, `Migration`, `Event`
: Runtime-owned distributed scheduler descriptors for process placement, shard
  affinity, controlled migration, and scheduler event observation.

## Testing Notes

- Positive tests should live beside the owning module when source-level
  behavior is testable.
- Backend process behavior is validated through Terlan-owned runtime tests.
- Target-profile tests should reject VM modules for incompatible targets.
