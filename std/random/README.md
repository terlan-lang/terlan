# `std.random`

Use `Random.seed(n)` with a nonnegative integer for repeatable tests.
Use `Random.entropy()` to start a sequence with 32 bytes from the OS.
If the OS cannot supply the bytes, initialization fails.

Each draw returns the next generator alongside its value. Pass that generator
to the next draw to continue the sequence. Reusing an earlier generator
replays the same draws. The Terlan implementation uses ChaCha12 and keeps
unused words between draws, including when switching between draw widths.
