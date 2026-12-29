# Supervised processes from Terlan

`entry.spawn()` starts an ordinary unsupervised process. Use
`supervisor.start_child(spec)` to register an executable
`ChildSpec[Entry[T]]` in the VM graph and start a supervised process.
The result is `Result[Process[T], SupervisorError]`.

`Supervisor(...)` and `ChildSpec(...)` build immutable declarations. Admission owns
the mutable graph. Supervisor names belong to the calling actor; reusing a name
with a different policy fails. The owner’s exit terminates its supervised
children and revokes pending restarts.

The existing image-entry convention applies: `Process.entry[T](705)` names a
public zero-argument `spawn_705` function in the image. Admission resolves the
entry before mutating the child graph. Mailbox operations retain the declared
payload type `T`.

The VM applies permanent, transient, and temporary restart classes and
one-for-one, one-for-all, and rest-for-one strategies. Child `order` controls
sibling selection, independently of admission order. Restart intensity counts
failure incidents across the supervisor within its rolling window. Reaching
the limit marks the supervisor failed and terminates its remaining children.
Restart delays use capped exponential backoff. Windows, backoff, and shutdown
deadlines use monotonic VM clock ticks.

`current_child[T](supervisor, spec)` resolves the current replacement using the
original typed declaration; it fails while restart is pending or after a stop.
`snapshot(supervisor)` returns child identities, restart counts, pending state,
and actual restart events with old and replacement identities. The identity
returned by `start_child` belongs to that particular process instance.

`stop_child[T](supervisor, spec)` suppresses restart and cancels pending backoff.
A zero shutdown timeout terminates immediately. A positive timeout bounds
the wait for a VM safepoint. The cooperative scheduler can already release a
parked child when it accepts the stop request. No replacement can run after
that request, even if a backoff timer was pending.

## Running the supervision tests

From the repository root, run the restart suite directly or from a saved image.

```sh
bin/terlc --test --std std tests/language/VmSupervisorRestartTest.terl
bin/terlc --build-tests --std std restart.bin tests/language/VmSupervisorRestartTest.terl
bin/terlan-vm restart.bin
```

The suite checks replacement identities, monitor isolation, sibling order,
the exact window boundary, capped delays, cancellation and shutdown. A
stopped declaration stays visible in the snapshot, but subsequent group
restarts skip it. The original process handle never targets a replacement.

## Durable recovery

Use `supervisor.start_persistent_child(spec, recovery)` to reserve a store
for the lifetime of the owning actor. The initial entry runs first. After
a crash, the recovery entry runs under a new PID and can call
`Supervisor.restore()` to retrieve the checkpoint and ordered events.
Only the live child can use the store. A stopped child cannot use it.
When the owner exits, the VM releases the reservation and cancels any
scheduled restart, leaving the last committed generation intact.

A checkpoint includes every event through its sequence number. It replaces
the snapshot and clears the event suffix. Events must advance the sequence.
Repeating an event still in the suffix succeeds only for identical bytes.
The VM checks the supervisor name, child ID, schema, version and digest
before accepting an existing file. The digest detects corruption. Keep
the directory private and assign one writer across VM launches.

Snapshots and individual events are limited to 16 MiB. The file is limited
to 64 MiB, the schema name to 4096 UTF-8 bytes and the suffix to 100,000
events. The VM synchronizes a private file, renames it over the destination
and synchronizes the directory. If the last step fails, restore before
retrying because the new generation may already be visible.

The file limit includes record headers and the 64-byte checksum. Allow
space in the guest budget for the returned payloads, their metadata and
other live values. The default 16 MiB allowance cannot hold a maximum-size
snapshot and its metadata. A host running such a workload can supply a
larger budget through `Program.execute_with`. Reading a full 64 MiB journal
also costs 4,096 fuel units in addition to the program’s own instructions.

Run the crash and recovery test with a scoped grant.

```sh
bin/terlc --test --std std --allow-temporary terlan-supervision- \
  --allow-temporary-store terlan-supervision-/counter.log \
  tests/language/VmSupervisorRuntimeTest.terl
```

### Typed checkpoints

Declare a concrete state type at the schema call site. The initial entry
and each recovery entry acquire their own binding inside the supervised
child. The schema name and version must match its recovery declaration.

```terlan
pub store(): Result[Persistence[Inventory], SupervisorError] ->
    let policy = Supervisor(731, OneForOne, 3, 100);
    policy.persistence(Supervisor.persistent_schema[Inventory]("Stock", 2)).
```

Use `binding.checkpoint(sequence, value)` to publish a complete snapshot.
`binding.restore()` returns `Ok(None)` before the first checkpoint and
`Ok(Some(snapshot))` after publication. The snapshot contains the state,
sequence, schema and version. Treat an error as a recovery failure.
A missing file and a damaged file have different outcomes.

The compiler records field names, types, enum cases and union alternatives.
The VM reconstructs records with the current program’s identifiers.
Moving a declaration preserves its identity. Changing a field name,
field order or declared type requires a migration. Byte snapshots and
typed snapshots use distinct formats. Typed checkpoints have no event suffix.

Run the inventory recovery test with temporary storage.

```sh
bin/terlc --test --std std --allow-temporary terlan-typed-recovery- \
  --allow-temporary-store terlan-typed-recovery-/stock.log \
  tests/language/VmTypedPersistenceTest.terl
```
