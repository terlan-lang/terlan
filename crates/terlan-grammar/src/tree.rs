//! Grammar-owned concrete syntax nodes; semantic AST construction is a separate step.

use crate::Rule;

/// One named EBNF rule or terminal, retaining source byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxNode {
    pub kind: NodeKind,
    pub start: usize,
    pub end: usize,
    pub children: Vec<SyntaxNode>,
}

/// Identifies an authored grammar rule or terminal in a recognized syntax tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Rule(Rule<'static>),
    Terminal(&'static str),
}

impl SyntaxNode {
    /// Constructs a rule node with the supplied source byte range and ordered children.
    pub fn rule(name: Rule<'static>, start: usize, end: usize, children: Vec<Self>) -> Self {
        Self {
            kind: NodeKind::Rule(name),
            start,
            end,
            children,
        }
    }

    /// Constructs a terminal leaf with the supplied source byte range.
    pub fn terminal(name: &'static str, start: usize, end: usize) -> Self {
        Self {
            kind: NodeKind::Terminal(name),
            start,
            end,
            children: Vec::new(),
        }
    }
}
