# Time

`std.time` contains portable value types for representing durations and
instants without exposing a host runtime clock representation.

The public surface is intentionally backed by numeric milliseconds. That shape
is predictable in the Terlan VM and maps directly to JavaScript timestamp
values such as `DOMHighResTimeStamp`.

`Clock` delegates host clock reads to `native/`, using Rust's standard
`SystemTime` and `Instant`. Calls use the generic copied-value package boundary.
Clock observations are nonblocking and must never be cached or constant folded.
The monotonic origin is shared within one host process, not across processes.
Wall-clock errors before the Unix epoch and nanosecond overflow are reported
explicitly. Calendar and duration arithmetic remain in Terlan source.

`Clock.sleep_ms(ms)` waits for elapsed milliseconds on a native worker.
It returns false for negative durations and true after the wait. The wait
occupies a worker for its duration. Callers with a deadline should check the
remaining time before sleeping and check again on wakeup. Use
`Process.timer(ticks)` for deterministic VM scheduling.
