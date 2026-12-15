//! Guard script statements while their original source spans are still available.

use super::super::lalrpop_syntax::{
    LalrpopModuleSyntaxOutput, LalrpopSyntaxNode as Node, LalrpopSyntaxNodeKind as Kind,
};

/// Only executable scripts need an assertion failure path. Formatting and
/// ordinary expression positions must preserve the author's Boolean calls.
pub(super) fn guard(source: &str, script: &mut LalrpopModuleSyntaxOutput) {
    let Some((main, declarations)) = script.root.children.split_last_mut() else {
        return;
    };
    let Some(body) = main.children.last_mut() else {
        return;
    };
    let mut sites = Sites {
        source,
        module: &script.module_name,
        lines: Vec::new(),
    };
    for declaration in declarations {
        if declaration.kind == Kind::FunctionDeclaration {
            sites.visit(declaration, Position::Value);
        }
    }
    sites.visit(body, Position::Entry);
    if !sites.lines.is_empty() {
        script.root.children.insert(
            1,
            Node::branch(
                Kind::ImportDeclaration,
                0,
                0,
                Some("std.io.Console.{eprintln as __script_diagnostic}".into()),
                vec![],
            ),
        );
    }
}

/// A helper's return value, an argument, and a condition stay Boolean.
/// Only discarded statements and the script entry itself own failure exits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Value,
    Discard,
    Entry,
}

struct Sites<'a> {
    source: &'a str,
    module: &'a str,
    lines: Vec<usize>,
}

impl Sites<'_> {
    fn visit(&mut self, node: &mut Node, position: Position) {
        // Descend before rewriting so generated checks are never guarded twice.
        let last = node.children.len().saturating_sub(1);
        for (index, child) in node.children.iter_mut().enumerate() {
            let child_position = match node.kind {
                Kind::Sequence if index != last => Position::Discard,
                Kind::Sequence | Kind::Group | Kind::Let | Kind::Clause if index == last => {
                    position
                }
                Kind::If | Kind::Case if child.kind == Kind::Clause => position,
                _ => Position::Value,
            };
            self.visit(child, child_position);
        }
        if node.kind == Kind::Call && position != Position::Value {
            let Some(callee) = node.children.first() else {
                return;
            };
            let Some(name) = callee.text.as_deref() else {
                return;
            };
            if callee.kind != Kind::Binding
                || !matches!(
                    name,
                    "assert"
                        | "assert_equal"
                        | "assert_false"
                        | "assert_not_equal"
                        | "assert_true"
                        | "fail"
                )
            {
                return;
            }
            let start = callee.span.start;
            if self.lines.is_empty() {
                self.lines.push(0);
                self.lines.extend(
                    self.source
                        .match_indices('\n')
                        .map(|(offset, _)| offset + 1),
                );
            }
            let line = self.lines.partition_point(|&offset| offset <= start);
            let column = self.source[self.lines[line - 1]..start].chars().count() + 1;
            let message = format!("{}:{line}:{column}: assertion failed: {name}", self.module);
            guard_call(node, position == Position::Entry, &message);
        }
    }
}

fn guard_call(node: &mut Node, terminal: bool, message: &str) {
    let span = node.span;
    let make = |kind, text, children| Node::branch(kind, span.start, span.end, text, children);
    let binding = |name: &str| make(Kind::Binding, Some(name.into()), vec![]);
    let call = |name: &str, arg| make(Kind::Call, None, vec![binding(name), arg]);
    let reason = call(
        "__script_exit_reason",
        make(Kind::Int, Some("1".into()), vec![]),
    );
    let diagnostic = call(
        "__script_diagnostic",
        make(Kind::String, Some(format!("{message:?}")), vec![]),
    );
    let failure = make(
        Kind::Sequence,
        None,
        vec![diagnostic, call("__script_fail", reason)],
    );
    // Keep the tail outside both branches so each statement occurs once.
    let condition = std::mem::replace(node, binding("Unit"));
    let check = make(
        Kind::If,
        None,
        vec![
            make(Kind::Clause, None, vec![condition, binding("Unit")]),
            make(Kind::Clause, None, vec![binding("true"), failure]),
        ],
    );
    *node = if terminal {
        make(Kind::Sequence, None, vec![check, binding("true")])
    } else {
        check
    };
}
