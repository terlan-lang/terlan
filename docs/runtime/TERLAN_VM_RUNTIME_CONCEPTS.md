# Terlan VM runtime concepts

This guide describes the boundary between VM primitives, standard library
policy and distributed services.

## Classifications

`required-vm-semantics` means the concept must be implemented by Terlan VM
because source-level actor behavior depends on it.

`library-abstraction` means the VM provides lower-level primitives, while the
public convenience API belongs in standard library modules or packages.

`distribution-machinery` means the concept is needed for multi-VM coordination
or remote actors, but local runtime execution must not pay for it by default.

## Runtime Mechanics Versus Runtime Policy

The VM owns hard runtime primitives. These are operations that require direct
control over scheduling, process identity, mailboxes, timers, links, monitors,
resource ownership, native parking/resume, memory accounting, and failure
propagation.

High-level service semantics belong in Terlan stdlib. Agent, Task, GenServer,
Supervisor policy wrappers, persistent actors, typed service loops, and similar
framework-level behavior should be ordinary Terlan modules compiled over the VM
primitive surface wherever the behavior can be expressed safely in Terlan.

Magic lowering is reserved for thin primitive wrappers. A lowering rule may
expose a VM primitive, but it must not hide framework policy such as call/reply
matching, stale reply handling, timeout behavior, lifecycle callbacks, state
transition ordering, or restart policy behind opaque Rust-only behavior.

## Runtime responsibilities

| Concept | Classification | Terlan Direction |
| --- | --- | --- |
| process identity | required-vm-semantics | VM pid, parent pid, source identity, lifecycle state, and exit reason. |
| scheduler reductions | required-vm-semantics | Reduction budgeting, fairness, cooperative yield points, and starvation diagnostics. |
| mailbox ordering | required-vm-semantics | Priority-before-ordinary mailbox lanes with FIFO inside each lane, sender identity, and monotonic message ids. |
| selective receive | required-vm-semantics | Cursor/save-queue behavior plus receive timeout integration. |
| local spawn | required-vm-semantics | Spawn AOT-compiled TVM entrypoints into VM-owned processes. |
| local send | required-vm-semantics | Route typed envelopes through the local process table. |
| self reference | required-vm-semantics | Return the actor's typed local process reference. |
| timers | required-vm-semantics | One-shot timers, cancellation, timeout receive integration, and inspection rows. |
| links | required-vm-semantics | Linked-process failure propagation in Terlan-owned terms. |
| monitors | required-vm-semantics | Monitor refs, down messages, demonitor cleanup, and stale-ref diagnostics. |
| process aliases | required-vm-semantics | Opaque local capabilities with explicit priority admission, removal, owner-exit cleanup, and one-shot reply consumption. |
| trapped exits | required-vm-semantics | Normal/abnormal exit-message policy, ignored remote normal signals, untrappable kill translation, and linked propagation. |
| supervisor trees | required-vm-semantics | Supervisor identity, child specs, restart strategies, limits, and restart history. |
| resource ownership | required-vm-semantics | NativeBoundary owner pid, transfer policy, actor-exit cleanup, and leak diagnostics. |
| heap pressure | required-vm-semantics | Process-visible accounting used by inspection and scheduler policy. |
| hot reload generations | required-vm-semantics | Module generations, generation drain rules, and active process continuation. |
| VM inspection | required-vm-semantics | Live process, supervisor, timer, resource, mailbox, and source identity snapshots. |
| VM-owned table storage | library-abstraction | Local key-value storage with explicit ownership. |
| task abstraction | library-abstraction | Standard-library API over spawn, monitor, timeout, and result delivery. |
| agent abstraction | library-abstraction | Standard-library API over a stateful process with typed get/update calls. |
| gen-server abstraction | library-abstraction | Standard-library API over process state, calls, casts, and lifecycle callbacks. |
| node identity | distribution-machinery | Explicit node id, VM id, app id, cluster id, and runtime version. |
| distributed envelopes | distribution-machinery | TETF-backed message envelopes with sender, recipient, epoch, trace id, and capability metadata. |
| cluster capability checks | distribution-machinery | Remote routing only after cluster, runtime, and capability validation. |
| network partition simulation | distribution-machinery | Docker-driven validation for latency, drop, reconnect, and stale epoch cases. |

The compiler resolves atoms to immutable Unicode identities. The VM uses
typed calls for local operations and explicit transitions across isolation,
persistence and network boundaries.

## Verification

Run `make dev-vm-check` for VM execution and diagnostics.
Run `make vm-otp-abstractions-terlan-stdlib-check` for service behavior and
the boundary between VM primitives and library policy.
