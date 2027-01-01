# Terlan Scripts

Terlan uses `.terls` for executable scripts and `.terl` for declaration-only
modules. The distinction is semantic, not merely a discovery convention.

A `.terls` file may contain imports and helper declarations followed by
ordered top-level expressions:

```terlan
#!/usr/bin/env terlc
import std.io.Console.{println}.

message(name: String): String -> "hello " + name.

name = "Terlan";
println(message(name)).
```

The compiler derives a stable module identity from the path and synthesizes a
public typed `main/0` around the top-level expression sequence. Scripts use
the same type checker, lowering and execution paths as applications.

At script top level, `name = value;` is shorthand for an immutable `let`
binding. Intermediate expression results may be ignored. The final expression
is the script result. A failed assertion terminates the script with a nonzero
process status.

## Process status

Return `std.system.ExitStatus` from a script or public `main` to set the
process status. For example, this script accepts one argument and reports
invalid usage with status 2.

```terlan
import std.system.{Arguments, ExitStatus}.

if { Arguments.count() == 1 -> ExitStatus(0); _ -> ExitStatus(2) }.
```

The code must be between 0 and 255 inclusive. The launcher consumes the
status without displaying it as a result. An ordinary `Int` remains data.
For example, returning `2` prints the value and the program exits successfully.
Tuples and user-defined types named `ExitStatus` have no special meaning.

Scripts may not declare `module` or `main`; either is a source-mode error.
Only `.terls` accepts a first-line shebang. `terlc fmt`, `terlc lint`, direct
`terlc run`, `terlc run script <name>`, and `[scripts]` manifest aliases all
select script behavior from the extension.

Configured aliases use package-relative paths:

```toml
[scripts]
seed = "scripts/SeedDatabase.terls"
```

Run the alias with `terlc run script seed`. Project modules are compiled into
the application closure, but the selected script's synthetic `main/0` is the
only application root.
