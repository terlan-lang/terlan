//! Guard script statements while their original source spans are still available.

use super::super::lalrpop_syntax::{
    LalrpopModuleSyntaxOutput, LalrpopSyntaxNode as Node, LalrpopSyntaxNodeKind as Kind,
};

/// Only executable scripts need an assertion failure path. Formatting and
/// ordinary expression positions must preserve the author's Boolean calls.
pub(super) fn guard(source: &str, script: &mut LalrpopModuleSyntaxOutput) {
    let Some(main) = script.root.children.last_mut() else {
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
    sites.statement(body, true);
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

struct Sites<'a> {
    source: &'a str,
    module: &'a str,
    lines: Vec<usize>,
}

impl Sites<'_> {
    fn statement(&mut self, node: &mut Node, terminal: bool) {
        match node.kind {
            Kind::Let | Kind::Group => {
                if let Some(body) = node.children.last_mut() {
                    self.statement(body, terminal);
                }
            }
            Kind::Sequence => {
                if let Some((last, statements)) = node.children.split_last_mut() {
                    for statement in statements {
                        self.statement(statement, false);
                    }
                    self.statement(last, terminal);
                }
            }
            Kind::Call => {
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
                guard_call(node, terminal, &message);
            }
            _ => {}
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
