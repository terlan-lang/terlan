//! Grammar-owned concrete syntax nodes; semantic AST construction is a separate step.

/// One named EBNF rule or terminal, retaining source byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxNode {
    pub kind: NodeKind,
    pub start: usize,
    pub end: usize,
    pub children: Vec<SyntaxNode>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Rule(&'static str),
    Terminal(&'static str),
}

impl SyntaxNode {
    pub fn rule(name: &'static str, start: usize, end: usize, children: Vec<Self>) -> Self {
        Self {
            kind: NodeKind::Rule(name),
            start,
            end,
            children,
        }
    }

    pub fn terminal(name: &'static str, start: usize, end: usize) -> Self {
        Self {
            kind: NodeKind::Terminal(name),
            start,
            end,
            children: Vec::new(),
        }
    }
}
