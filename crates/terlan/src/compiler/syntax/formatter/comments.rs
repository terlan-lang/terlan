//! Retain source comments across tree-based formatting. Only the lexer may
//! decide what is a comment (strings, SQL and embedded templates are opaque).
use crate::terlan_syntax::{lex, Token, TokenKind};
use std::collections::BTreeMap;

fn doc(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::DocBlockComment | TokenKind::DocComment | TokenKind::ModuleDocComment
    )
}

fn code(token: &&Token) -> bool {
    !doc(token) && token.kind != TokenKind::Comment
}

fn same(a: &Token, b: &Token) -> bool {
    a.kind == b.kind
        && (a.text == b.text
            || matches!(a.kind, TokenKind::Int | TokenKind::Float)
                && a.text.replace('_', "") == b.text.replace('_', ""))
}

/// After import promotion the provider prefix lives in the import list.
/// Match the shortened reference at its use site, with both neighbors intact.
fn shortened_reference(before: &[&Token], after: &[&Token], index: usize) -> Option<usize> {
    let is_name = |t: &Token| matches!(t.kind, TokenKind::Ident | TokenKind::Var | TokenKind::Atom);
    let previous = before.get(index.checked_sub(1)?)?;
    let mut end = index;
    if !is_name(before.get(index)?) {
        return None;
    }
    while before.get(end + 1)?.kind == TokenKind::Dot && is_name(before.get(end + 2)?) {
        end += 2;
    }
    if end == index {
        return None;
    }
    let next = before.get(end + 1)?;
    after
        .windows(3)
        .enumerate()
        .filter(|(_, group)| {
            same(previous, group[0]) && same(before[end], group[1]) && same(next, group[2])
        })
        .map(|(i, _)| i + 1)
        .min_by_key(|i| index.abs_diff(*i))
}

// The formatter can reorder imports or insert punctuation. Match the local
// context of an anchor in those cases, preferring the nearest occurrence
// when identical statements repeat.
fn locate(before: &[&Token], after: &[&Token], index: usize, trailing: bool) -> Option<usize> {
    let token = before.get(index)?;
    if !trailing {
        if let Some(position) = shortened_reference(before, after, index) {
            return Some(position);
        }
    }
    after
        .iter()
        .enumerate()
        .filter(|(_, other)| same(token, other))
        .max_by_key(|(i, _)| {
            let left = before[..index]
                .iter()
                .rev()
                .zip(after[..*i].iter().rev())
                .take(12)
                .take_while(|(a, b)| same(a, b))
                .count();
            let right = before[index + 1..]
                .iter()
                .zip(&after[i + 1..])
                .take(12)
                .take_while(|(a, b)| same(a, b))
                .count();
            (
                if trailing { left } else { right },
                left + right,
                std::cmp::Reverse(index.abs_diff(*i)),
            )
        })
        .map(|(i, _)| i)
}

// Merging selections can remove the only token a comment belongs to.
// The grammar admits no strings or operators in an import path.
pub(super) fn on_import(source: &str, import: &super::ImportDecl) -> bool {
    let span = import.span;
    if span.start == span.end || source.is_empty() {
        return false;
    }
    let Some(text) = source.get(span.start..span.end) else {
        return true;
    };
    // A header before the import group belongs to the module. Only comments
    // inside an import or on its trailing line need the original tokens.
    let after = source[span.end..].split('\n').next().unwrap_or_default();
    [text, after]
        .iter()
        .any(|s| s.contains("//") || s.contains("/*") || s.contains('%'))
}

pub(super) fn restore(input: &str, formatted: String) -> String {
    if !input.contains('/') && !input.contains('%') {
        return formatted;
    }
    let output = formatted.as_str();
    let (Ok(original), Ok(rendered)) = (lex(input), lex(output)) else {
        return input.to_owned();
    };
    // Documentation attached to declarations was already printed by the
    // tree formatter. Adjacent doc tokens can become one canonical block.
    let mut docs = rendered.iter().filter(|t| doc(t)).map(|t| t.text.as_str());
    let mut pending = docs.next();
    let mut comments = Vec::new();
    let mut position = 0;
    for t in &original {
        if doc(t) {
            if let Some(rest) = pending.and_then(|body| body.strip_prefix(&t.text)) {
                if rest.is_empty() {
                    pending = docs.next();
                    continue;
                }
                if let Some(tail) = rest.strip_prefix('\n') {
                    pending = Some(tail);
                    continue;
                }
            }
        } else if t.kind != TokenKind::Comment {
            position += 1;
            continue;
        }
        comments.push((position, t));
    }
    if comments.is_empty() {
        return formatted;
    }
    let before: Vec<_> = original.iter().filter(code).collect();
    let after: Vec<_> = rendered.iter().filter(code).collect();
    let aligned = before.len() == after.len() && before.iter().zip(&after).all(|(a, b)| same(a, b));
    let mut gaps = BTreeMap::<usize, Vec<(&Token, bool)>>::new();
    for (index, comment) in comments {
        let trailing = index > 0 && !input[before[index - 1].end..comment.start].contains('\n');
        let offset = if aligned || index == 0 {
            index
        } else if trailing {
            locate(&before, &after, index - 1, true)
                .map(|pos| pos + 1)
                .unwrap_or_else(|| index.min(after.len() - 1))
        } else {
            locate(&before, &after, index, false).unwrap_or_else(|| index.min(after.len() - 1))
        };
        // Include rendered docs in the gap so that an earlier line comment
        // does not move between a doc block and the item it describes.
        let mut start = if offset == 0 {
            0
        } else {
            after[offset - 1].end
        };
        if !trailing {
            let previous = original.partition_point(|token| token.end <= comment.start);
            if previous > 0 && doc(&original[previous - 1]) {
                let end = rendered.partition_point(|t| t.end <= after[offset].start);
                if end > 0 && doc(&rendered[end - 1]) {
                    start = rendered[end - 1].end;
                }
            }
        }
        gaps.entry(start).or_default().push((comment, trailing));
    }
    let mut result = String::with_capacity(formatted.len());
    let mut cursor = 0;
    for (start, group) in gaps {
        result.push_str(&output[cursor..start]);
        let rest = &output[start..];
        let next = rest.trim_start();
        let gap = &rest[..rest.len() - next.len()];
        let line = result.rsplit('\n').next().unwrap_or_default();
        let indent = if let Some((_, padding)) = gap.rsplit_once('\n') {
            padding.to_owned()
        } else {
            let mut padding = line[..line.len() - line.trim_start().len()].to_owned();
            if line.ends_with("->") || line.ends_with('{') || line.ends_with('(') {
                padding.push_str("    ");
            }
            padding
        };
        let mut ends_inline = false;
        for (i, (token, trailing)) in group.iter().enumerate() {
            let block = doc(token) || token.text.contains('\n');
            ends_inline = *trailing && i == 0 && !block;
            if ends_inline {
                result.push(' ');
            } else {
                if !result.is_empty() && !result.ends_with('\n') {
                    result.push('\n');
                }
                if (block || (i == usize::from(group[0].1) && gap.contains("\n\n")))
                    && !result.trim().is_empty()
                    && !result.ends_with("\n\n")
                {
                    result.push('\n');
                }
                if !block {
                    result.push_str(&indent);
                }
            }
            if start == 0 && !doc(token) && token.text.starts_with("/*") {
                // License notices are verbatim file headers. Promoting one to
                // documentation would move it below imports on the next pass.
                result.push_str(&token.text);
            } else {
                write_comment(&mut result, token, &indent, block);
            }
            result.push('\n');
        }
        if !next.is_empty() {
            if next.starts_with("/**")
                || (gap.contains("\n\n") && ends_inline)
                || (start == 0
                    && next.starts_with("import ")
                    && group
                        .last()
                        .is_some_and(|(t, _)| doc(t) || t.text.contains('\n')))
            {
                result.push('\n');
            }
            result.push_str(&indent);
        }
        cursor = output.len() - next.len();
    }
    result.push_str(&output[cursor..]);
    result
}

fn write_comment(out: &mut String, token: &Token, indent: &str, block: bool) {
    let text = token.text.as_str();
    let body = if doc(token) {
        text
    } else if let Some(content) = text.strip_prefix("/*").and_then(|s| s.strip_suffix("*/")) {
        content.trim()
    } else {
        text.strip_prefix("//")
            .or_else(|| text.strip_prefix('%'))
            .unwrap_or(text)
            .trim()
    };
    if block {
        let lines = body.lines().map(|line| {
            if doc(token) {
                return line;
            }
            // Remove the margin and one separator, keeping example indentation.
            let line = line.trim();
            match line.strip_prefix('*') {
                Some(rest) => rest.strip_prefix(' ').unwrap_or(rest),
                None => line,
            }
        });
        write_block(out, indent, lines);
    } else {
        out.push_str("//");
        if !body.is_empty() {
            out.push(' ');
            out.push_str(body);
        }
    }
}

/// Render both parsed documentation and standalone blocks with one margin.
pub(super) fn write_block<'a>(
    out: &mut String,
    indent: &str,
    lines: impl Iterator<Item = &'a str>,
) {
    out.push_str(indent);
    out.push_str("/**");
    for line in lines {
        out.push('\n');
        out.push_str(indent);
        out.push_str(" *");
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
    }
    out.push('\n');
    out.push_str(indent);
    out.push_str(" */");
}

#[cfg(test)]
mod tests {
    use crate::terlan_syntax::{format_script_source, format_validated_source_module};

    fn twice(source: &str) -> String {
        let printed = format_validated_source_module(source).unwrap();
        assert_eq!(format_validated_source_module(&printed).unwrap(), printed);
        printed
    }

    #[test]
    fn comments_stay_at_the_use_site_when_imports_are_promoted() {
        let printed = twice(
            r#"/** Multi-provider import promotion. */
module fmt.Promoted.

pub wrap(value: std.core.Option.Option[Int]): std.core.Option.Option[Int] ->
    // Keep the choices explicit.
    std.test.Test.assert_equal(1, 1);
    std.test.Test.assert(true);
    std.test.Test.assert_equal(2, 2);
    std.test.Test.assert(true);
    value.
"#,
        );
        assert!(
            printed.contains("import std.test.Test.{assert, assert_equal}."),
            "{printed}"
        );
        assert!(
            printed.contains("->\n    // Keep the choices explicit.\n    assert_equal(1, 1)"),
            "{printed}"
        );
    }

    #[test]
    fn keeps_comments_when_imports_move_and_bodies_collapse() {
        let printed = twice(
            r#"module fmt.Example.
import std.time.Instant. // time
import std.core.Int. //integer
// keeps comment
pub value(): String ->
    // on string
    "https://x/*foo*/". // done
pub n(): Int -> 1000. /* more */"#,
        );
        assert!(
            printed.contains("import std.core.Int. // integer\nimport std.time.Instant. // time"),
            "{printed}"
        );
        assert!(printed.contains("\n\n// keeps comment\npub value(): String ->\n    // on string\n    \"https://x/*foo*/\". // done"), "{printed}");
        assert!(printed.ends_with("1_000. // more\n"));
    }

    #[test]
    fn separates_blocks_and_preserves_expression_comments() {
        let printed = twice(
            r#"/** Example */
module fmt.Comments.
pub struct Row {
/** First */
a: Int, //value
/** Second */
b: Int,
}.
pub sum(): Int ->
    /* text
     * continued
     */
    let x = 1; // keep
    x /* temporary */ + 1. //sum"#,
        );
        assert!(printed.starts_with("/**\n * Example\n */\nmodule fmt.Comments."));
        assert!(
            printed.contains("a: Int, // value\n\n    /**\n     * Second\n     */\n    b: Int,")
        );
        assert!(printed.contains(
            "->\n\n    /**\n     * text\n     * continued\n     */\n    let x = 1; // keep"
        ));
        assert!(printed.ends_with("x // temporary\n    + 1. // sum\n"));
    }

    #[test]
    fn license_stays_above_imports_and_docs_follow_them() {
        for license in [
            "/*\n * Copyright 2026\n */",
            "/**\n * SPDX-License-Identifier: MIT\n */",
        ] {
            let printed = twice(&format!(
                "{license}\n\n/** App */\nmodule app.\nimport x.Foo.\npub main(): Int -> 2."
            ));
            assert!(
                printed.starts_with(&format!(
                    "{license}\n\nimport x.Foo.\n\n/**\n * App\n */\nmodule app."
                )),
                "{printed}"
            );
        }
    }

    #[test]
    fn blocks_preserve_indented_examples_and_blank_lines() {
        let printed = twice("module demo.\npub a(): Int ->\n    /* Example\n     *\n     *     keep indent\n     */\n    42. //ok");
        assert!(printed.contains(
            "->\n\n    /**\n     * Example\n     *\n     *     keep indent\n     */\n    42. // ok"
        ));
    }

    #[test]
    fn scripts_retain_shebang_and_utf8_comment_offsets() {
        let printed =
            format_script_source("#!/usr/bin/env terlc\n//input\nx = \"α\"; //letter\nx.").unwrap();
        assert_eq!(
            printed,
            "#!/usr/bin/env terlc\n// input\nx = \"α\"; // letter\nx.\n"
        );
        assert_eq!(format_script_source(&printed).unwrap(), printed);
    }

    #[test]
    fn trailing_multiline_comment_separates_from_code_only_once() {
        let printed =
            twice("module sample.\npub a(): Int -> 1. /* first\nsecond */\npub b(): Int -> 2.");
        assert!(
            printed.contains("1.\n\n/**\n * first\n * second\n */\npub b"),
            "{printed}"
        );
    }

    #[test]
    fn command_preserves_comments_on_selected_imports_and_script_headers() {
        use crate::commands::fmt::run;
        use std::{fs, process::ExitCode};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Comments.terls");
        fs::write(&file, "#!/usr/bin/env terlc\n/** Script */\nimport std.core.Option.Some. //some\nimport std.core.Option.None. //none\n42.\n").unwrap();
        let path = file.display().to_string();
        assert_eq!(run(&["--write".into(), path.clone()]), ExitCode::SUCCESS);
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with("#!/usr/bin/env terlc\nimport ")
                && text.contains("\n\n/**\n * Script\n */\n\n42."),
            "{text}"
        );
        assert!(
            text.contains(
                "import std.core.Option.None. // none\nimport std.core.Option.Some. // some"
            ),
            "{text}"
        );
        assert_eq!(run(&["--check".into(), path]), ExitCode::SUCCESS);
    }
}
