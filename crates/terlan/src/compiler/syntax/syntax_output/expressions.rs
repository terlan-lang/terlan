use serde::{Deserialize, Serialize};

use crate::terlan_syntax::ebnf::EbnfSourceSpan;

use super::{SyntaxHtmlNodeOutput, SyntaxPatternOutput, SyntaxTypeOutput};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Serializable expression node emitted by the formal syntax-output pipeline.
///
/// Inputs:
/// - Parsed expression data plus source-span metadata.
///
/// Outputs:
/// - Backend-neutral expression payload for HIR, typecheck, and contract tests.
///
/// Transformation:
/// - Preserves expression kind, textual payloads, children, clauses, fields,
///   patterns, and HTML children without exposing parser-internal enum shapes.
pub struct SyntaxExprOutput {
    pub kind: SyntaxExprKind,
    pub arity: usize,
    pub text: Option<String>,
    #[serde(default)]
    pub span: EbnfSourceSpan,
    #[serde(default)]
    pub raw: Option<String>,
    /// Typechecked unary container that lifts a guarded comprehension.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comprehension_lift: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_args: Vec<SyntaxTypeOutput>,
    pub operator: Option<String>,
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arg_names: Vec<Option<String>>,
    pub children: Vec<SyntaxExprOutput>,
    pub patterns: Vec<SyntaxPatternOutput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub let_guards: Vec<Option<Box<SyntaxExprOutput>>>,
    pub fields: Vec<SyntaxExprFieldOutput>,
    pub clauses: Vec<SyntaxClauseOutput>,
    #[serde(default)]
    pub catch_clauses: Vec<SyntaxClauseOutput>,
    #[serde(default)]
    pub try_after: Option<SyntaxTryAfterOutput>,
    #[serde(default)]
    pub html_nodes: Vec<SyntaxHtmlNodeOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Keyed expression field emitted for map, record, or struct-like expressions.
///
/// Inputs:
/// - Parsed field key, requiredness, and value expression.
///
/// Outputs:
/// - Serializable field payload nested under `SyntaxExprOutput`.
///
/// Transformation:
/// - Boxes the value expression so recursive syntax output has stable ownership.
pub struct SyntaxExprFieldOutput {
    pub key: String,
    pub required: bool,
    pub value: Box<SyntaxExprOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Clause payload for branch-based expression forms.
///
/// Inputs:
/// - Parsed clause patterns, optional guard, and body expression.
///
/// Outputs:
/// - Serializable clause representation used by case, if, try, and receive-like
///   expression outputs.
///
/// Transformation:
/// - Normalizes branch components into one payload shape for downstream phases.
pub struct SyntaxClauseOutput {
    pub patterns: Vec<SyntaxPatternOutput>,
    /// Lambda annotations are semantic input, not disposable formatting text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameter_types: Vec<Option<SyntaxTypeOutput>>,
    pub guard: Option<Box<SyntaxExprOutput>>,
    pub body: Box<SyntaxExprOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Cleanup payload for try-after syntax output.
///
/// Inputs:
/// - Parsed after-trigger expression and cleanup body.
///
/// Outputs:
/// - Serializable try-after node attached to a try expression.
///
/// Transformation:
/// - Keeps cleanup flow explicit so later phases do not infer it from raw text.
pub struct SyntaxTryAfterOutput {
    pub trigger: Box<SyntaxExprOutput>,
    pub body: Box<SyntaxExprOutput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// Expression kind tag used by serialized syntax output.
///
/// Inputs:
/// - Parser expression variants.
///
/// Outputs:
/// - Stable snake-case JSON tags for syntax contracts and downstream compiler
///   phases.
///
/// Transformation:
/// - Decouples serialized expression identity from parser enum names.
pub enum SyntaxExprKind {
    Int,
    Float,
    Atom,
    Binary,
    Var,
    Tuple,
    List,
    ListCons,
    Array,
    Index,
    IndexAssign,
    Map,
    ListComprehension,
    Let,
    Call,
    Case,
    Try,
    If,
    Fun,
    FunctionCall,
    RemoteFunRef,
    Macro,
    RawMacro,
    HtmlBlock,
    FieldAccess,
    RecordConstruct,
    BinaryLayout,
    TemplateInstantiate,
    ConstructorChain,
    UnaryOp,
    Cast,
    BinaryOp,
    Quote,
    Unquote,
    Sequence,
}

impl SyntaxExprOutput {
    /// Compare written expressions independently of where they occur.
    /// Keep the original spans and ordinary equality intact for diagnostics.
    pub fn same_syntax(&self, other: &Self) -> bool {
        let mut left = self.clone();
        let mut right = other.clone();
        clear_expression_spans(&mut left);
        clear_expression_spans(&mut right);
        left == right
    }
}

impl SyntaxExprOutput {
    /// A receiver precedes the interpolation children and never binds a placeholder.
    pub(crate) fn has_sql_target(&self) -> bool {
        self.kind == SyntaxExprKind::RawMacro
            && self.text.as_deref() == Some("sql")
            && self.operator.as_deref() == Some(".")
    }

    pub(crate) fn sql_parameter_count(&self) -> usize {
        self.children
            .len()
            .saturating_sub(usize::from(self.has_sql_target()))
    }
}

/// Clear positions throughout a temporary expression used for comparison.
fn clear_expression_spans(expr: &mut SyntaxExprOutput) {
    expr.span = Default::default();
    for ty in &mut expr.type_args {
        ty.span = Default::default();
    }
    for clause in expr.clauses.iter_mut().chain(&mut expr.catch_clauses) {
        for ty in clause.parameter_types.iter_mut().flatten() {
            ty.span = Default::default();
        }
    }
    expr.visit_children_mut(&mut clear_expression_spans);
}

impl SyntaxExprOutput {
    /// Empty node for moving a subtree out of a borrowed expression slot.
    pub(crate) fn placeholder() -> Self {
        super::expr_leaf_with_span(SyntaxExprKind::Var, None, Default::default())
    }

    /// Visit each direct expression edge once, in stable syntax-output order.
    pub(crate) fn visit_children_mut(&mut self, visit: &mut dyn FnMut(&mut Self)) {
        for child in &mut self.children {
            visit(child);
        }
        for guard in self.let_guards.iter_mut().filter_map(Option::as_deref_mut) {
            visit(guard);
        }
        for field in &mut self.fields {
            visit(&mut field.value);
        }
        for clause in self.clauses.iter_mut().chain(&mut self.catch_clauses) {
            if let Some(guard) = clause.guard.as_deref_mut() {
                visit(guard);
            }
            visit(&mut clause.body);
        }
        if let Some(after) = &mut self.try_after {
            visit(&mut after.trigger);
            visit(&mut after.body);
        }
        visit_html_expressions(&mut self.html_nodes, visit);
    }
}

/// Include expressions in element attributes, slots and nested HTML content.
fn visit_html_expressions(
    nodes: &mut [SyntaxHtmlNodeOutput],
    visit: &mut dyn FnMut(&mut SyntaxExprOutput),
) {
    for node in nodes {
        match node {
            SyntaxHtmlNodeOutput::Text { .. } => {}
            SyntaxHtmlNodeOutput::Expr { expr } => visit(expr),
            SyntaxHtmlNodeOutput::NamedSlot { slot } => {
                visit_html_expressions(&mut slot.children, visit)
            }
            SyntaxHtmlNodeOutput::Element { element } => {
                for attr in &mut element.attrs {
                    if let Some(super::SyntaxHtmlAttrValueOutput::Expr { expr }) = &mut attr.value {
                        visit(expr);
                    }
                }
                visit_html_expressions(&mut element.children, visit);
            }
        }
    }
}

#[cfg(test)]
mod serialization_test {
    /// Positional markers carry supplied slots even when none has a source name.
    #[test]
    fn syntax_round_trip_preserves_positional_and_named_argument_slots() {
        let source = r#"module fixture.Arguments.
pub (value: Int) add(other: Int): Int -> value + other.
pub identity(value: Int): Int -> value.
pub positional(value: Int): Int -> value.add(identity(2)).
pub named(value: Int): Int -> value.add(other = 2).
"#;
        let syntax = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
        let bytes = serde_json::to_vec(&syntax).unwrap();
        let restored: crate::terlan_syntax::SyntaxModuleOutput =
            serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, syntax);
    }
}
