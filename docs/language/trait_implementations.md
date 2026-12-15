# Trait implementations in Terlan 0.0.11

Write the target after `for` and give the method receiver its explicit type.
The compiler fills the trait's receiver argument from the target.

Save this example as `ValidateTest.terl` and run `terlc test ValidateTest.terl`.

```terlan
module probe.

pub struct Interval {
    low: Int,
    high: Int,
}.

pub trait Validate[T] {
    (value: T) validate(): Bool.
}.

pub impl Validate for Interval {
    (value: Interval) validate(): Bool ->
        value.low <= value.high.
}.

pub valid[T: Validate](value: T): Bool ->
    value.validate().

@test
pub checks_intervals(): Bool ->
    valid(Interval {low: 1, high: 2}) and not valid(Interval {low: 3, high: 2}).
```

## Which parameter comes from the target?

In `Validate[T]`, the receiver `(value: T)` identifies `T`. The implementation
substitutes `Interval` wherever that parameter occurs in the contract,
including other arguments and nested results. The name `T` belongs to the
trait. It does not enter the implementation's scope.

The `T` in `valid[T: Validate]` is a separate type parameter. The bound
requires a `Validate` implementation for the type supplied to `valid`.
Both calls in the test use the `Interval` implementation.

## Independent arguments

If a trait declares `Convert[Output, Input]` and its receiver is `Input`,
write `impl Convert[String] for Interval`. The resulting contract is
`Convert[String, Interval]`. The destination stays explicit even when a
conversion happens to return the same type as its receiver.

The receiver declarations must identify one consistent trait parameter.
A parameter used only inside `List[T]` cannot stand for the whole list.
A constructor parameter `C[_]` used as `C[T]` can identify the constructor.
A trait without receiver methods supplies no evidence for omitting an argument.

## Common errors

| Declaration | Correction |
| --- | --- |
| `impl Validate[Interval] for Interval` | Omit the repeated argument and write `impl Validate for Interval`. |
| `impl Validate[Other] for Interval` | Choose a single target and use it as the receiver type. |
| `(value: Other)` inside `impl Validate for Interval` | Use `(value: Interval)` even if both structs have identical fields. |
| `valid[T: Validate[T]]` | Write the bound once as `valid[T: Validate]`. |
