# std.regex

`Regex.compile(pattern)` returns a reusable opaque `Regex` or a typed
`RegexError` with code `regex.compile` and a UTF-8 byte offset. Use
`Regex.escape(text)` to search for literal text.

The Terlan compiler for regular expressions emits a sequence of instructions
with relative branches. At each scalar boundary the matcher visits each
instruction at most once per search. Earlier alternatives take precedence.
Greedy and lazy repetition set the priority of the two branches. Captures
retain byte offsets into the original input, including in case-insensitive
searches.

## Pattern syntax

- UTF-8 literals, escaped punctuation, dot, character ranges and negated classes
- Alternation, groups, noncapturing groups and named groups with `(?P<name>...)` or `(?<name>...)`
- Greedy and lazy `*`, `+`, `?`, `{n}`, `{n,}` and `{n,m}`
- Anchors `^`, `$`, `\A`, `\z` and word boundaries `\b`, `\B`
- Unicode 17 decimal digits, word characters and whitespace using
  `\d`, `\w`, `\s` and their uppercase complements
- Simple Unicode case folding, multiline anchors and dot matching newlines
  using `i`, `m` and `s` flags, including scoped flags such as `(?i:abc)`
- Hexadecimal scalar escapes such as `\x1F`, `\u03C3` and `\x{1F408}`

Patterns are limited to 16,384 UTF-8 bytes, 48 nested groups, 4,096
members per class and 4,096 expanded instructions before acceptance.
Lookaround, backreferences, Unicode property escapes, nested character
classes and class set operations return compilation errors.

## Results

`find` returns the first match. `capture(text, 0)` returns the same
value. Other capture indices start at one. Missing groups return `None`.
`find_all`, `replace` and `split` use non-overlapping matches and advance
one scalar after an empty match. Replacement strings support numbered
and named references, braces to delimit a name and `$$` for a literal dollar.
`matching_line_numbers` counts lines from one and recognizes LF and CRLF.
