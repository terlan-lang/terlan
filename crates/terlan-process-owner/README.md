# Terlan process owner

Small shared process-lifetime primitives for the VM and build/test tools. This
crate has no compiler, scheduler, or capability-policy dependency.

`OwnedChild` retains the leader during Linux and macOS process-group cleanup
so PID reuse cannot redirect termination at another job. Cleanup also targets
the retained child if it moves to a different group, leaving its peers alone.
Other platforms currently own only the direct child.

On Linux, VM commands, streams and ports run under a dedicated copy of the
calling executable. Each supervisor owns a single command and adopts its
descendants through the Linux child subreaper facility. On exit or cancellation
it reaps the whole tree, including workers that created new process groups or
sessions. The VM waits for this cleanup before reporting a timeout. This path
requires procfs, pidfds and Unix domain sockets. Ordinary build-tool launches
retain process-group ownership.

Build tools use closed stdin, bounded stdout capture, and a single deadline for
execution and pipe drainage. VM capability code supplies its own typed framing,
cancellation, and policy on top of the same child owner.

Linux/macOS `pipe` helpers share nonblocking flag setup and bounded readiness
waiting between VM pipes and tool capture. They retain caller-owned deadlines
and cancellation; descriptor readiness never resets either policy.

Observed execution APIs report a PID only after a successful operating-system
spawn, while the child is still owned. If persisting that observation fails, the
owner terminates and reaps the child. This accounts for direct child launches;
it does not inventory uninstrumented nested compilers or test subprocesses.

`ProcessControl` optionally borrows a caller-owned cancellation flag. The same
flag covers pre-spawn admission, execution, and pipe drainage. The shared library
does not install signal handlers or impose a global VM cancellation policy.
