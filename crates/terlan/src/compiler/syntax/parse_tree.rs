use crate::terlan_syntax::span::Span;

/// Parsed Terlan source module.
#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub docs: Vec<String>,
    pub declarations: Vec<Decl>,
    pub declaration_annotations: Vec<Vec<Annotation>>,
    pub span: Span,
}

/// Parsed source annotation attached to a declaration or item.
#[derive(Debug, Clone)]
pub struct Annotation {
    pub path: Vec<String>,
    pub args: Option<String>,
    pub entries: Vec<AnnotationEntry>,
    pub values: Vec<AnnotationValue>,
    pub span: Span,
}

/// Key-value entry inside an annotation object body.
#[derive(Debug, Clone)]
pub struct AnnotationEntry {
    pub key: Vec<String>,
    pub value: AnnotationValue,
    pub span: Span,
}

/// Literal value accepted by annotation syntax.
#[derive(Debug, Clone)]
pub enum AnnotationValue {
    Name(Vec<String>),
    Bool(bool),
    Int(String),
    Float(String),
    String(String),
    List(Vec<AnnotationValue>),
    Object(Vec<AnnotationEntry>),
}

/// Top-level declaration node in a Terlan module.
#[derive(Debug, Clone)]
pub enum Decl {
    Import(ImportDecl),
    Export(ExportDecl),
    Constant(ConstantDecl),
    ConstFunction(ConstFunctionDecl),
    Type(TypeDecl),
    Struct(StructDecl),
    Constructor(ConstructorDecl),
    Function(FunctionDecl),
    Method(MethodDecl),
    Trait(TraitDecl),
    TraitImpl(TraitImplDecl),
    AnnotationSchema(AnnotationSchemaDecl),
    Template(TemplateDecl),
    Shape(ShapeDecl),
    Raw(UnsupportedDecl),
}

/// Typed module constant evaluated and substituted during compilation.
#[derive(Debug, Clone)]
pub struct ConstantDecl {
    pub name: String,
    pub annotation: TypeExpr,
    pub value: Expr,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Compile-time-only function retained exclusively by the constant evaluator.
#[derive(Debug, Clone)]
pub struct ConstFunctionDecl {
    pub name: String,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub body: Expr,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Source import declaration.
#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub kind: ImportKind,
    pub module_name: String,
    pub items: Vec<ImportItem>,

    pub is_selected: bool,
    pub source_path: Option<String>,
    pub span: Span,
}

/// Import source category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Module,
    File,
    Css,
    Markdown,
}

/// One imported name and its optional local alias.
#[derive(Debug, Clone)]
pub struct ImportItem {
    pub name: String,
    pub as_alias: Option<String>,
    pub span: Span,
}

/// Explicit export declaration retained for parsed source compatibility.
#[derive(Debug, Clone)]
pub struct ExportDecl {
    pub items: Vec<ExportItem>,
    pub span: Span,
}

/// One exported function identity.
#[derive(Debug, Clone)]
pub struct ExportItem {
    pub name: String,
    pub arity: usize,
    pub span: Span,
}

/// Type or opaque type declaration.
#[derive(Debug, Clone)]
pub struct TypeDecl {
    pub name: String,
    pub params: Vec<String>,
    pub variants: Vec<TypeExpr>,
    pub variant_docs: Vec<Vec<String>>,
    pub representation: Option<TypeExpr>,
    pub valued_arms: Vec<ValuedUnionArmDecl>,
    pub implements: Vec<TypeExpr>,
    pub is_public: bool,
    pub is_opaque: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// One type-owned member of a closed nominal valued union.
#[derive(Debug, Clone)]
pub struct ValuedUnionArmDecl {
    pub name: String,
    pub value: Expr,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Struct declaration and its declared fields.
#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub generic_params: Vec<String>,
    pub includes: Vec<String>,
    pub implements: Vec<TypeExpr>,
    pub fields: Vec<StructFieldDecl>,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// One field in a struct declaration.
#[derive(Debug, Clone)]
pub struct StructFieldDecl {
    pub name: String,
    pub annotation: TypeExpr,
    pub default: Option<Expr>,
    pub is_private: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Constructor declaration for a named type.
#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub name: String,
    pub params: Vec<String>,
    pub clauses: Vec<ConstructorClause>,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// One constructor clause body and signature.
#[derive(Debug, Clone)]
pub struct ConstructorClause {
    pub docs: Vec<String>,
    pub params: Vec<ConstructorParam>,
    pub return_type: TypeExpr,
    pub body: Expr,
    pub span: Span,
}

/// One constructor parameter.
#[derive(Debug, Clone)]
pub struct ConstructorParam {
    pub name: String,
    pub annotation: TypeExpr,
    pub default: Option<Expr>,
    pub is_varargs: bool,
    pub span: Span,
}

/// Named function declaration.
#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    /// True only when this callable was declared with an explicit receiver.
    pub has_receiver: bool,
    pub generic_params: Vec<String>,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub is_public: bool,
    pub is_macro: bool,
    pub generic_bounds: Vec<String>,
    pub clauses: Vec<FunctionClause>,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Receiver method declaration.
#[derive(Debug, Clone)]
pub struct MethodDecl {
    pub receiver: Param,
    pub name: String,
    pub generic_params: Vec<String>,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub is_public: bool,
    pub generic_bounds: Vec<String>,
    pub clauses: Vec<FunctionClause>,
    pub docs: Vec<String>,
    pub span: Span,
}

/// One pattern-matched function or lambda clause.
#[derive(Debug, Clone)]
pub struct FunctionClause {
    pub patterns: Vec<Pattern>,
    /// Explicit lambda parameter annotations, aligned with patterns when present.
    pub parameter_types: Vec<Option<TypeExpr>>,
    pub body: Expr,
    pub span: Span,
    pub guard: Option<Box<Expr>>,
}

/// Function, method, or receiver parameter.
#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub annotation: TypeExpr,
    pub is_mutable: bool,
    pub default: Option<Expr>,
    pub span: Span,
}

/// Raw parsed type expression text with source span.
#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub text: String,
    pub span: Span,
}

/// A declaration owns its HTML body or refers to a separate file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateSource {
    SourcePath(String),
    InlineHtml {
        body: String,
        span: Span,
        line: u64,
        column: usize,
    },
}

/// A typed template declaration.
#[derive(Debug, Clone)]
pub struct TemplateDecl {
    pub name: String,
    pub source: TemplateSource,
    pub props: Vec<TemplatePropDecl>,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Compile-time schema declaration for a source annotation path.
#[derive(Debug, Clone)]
pub struct AnnotationSchemaDecl {
    pub path: Vec<String>,
    pub entries: Vec<AnnotationSchemaEntry>,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// One entry inside an annotation schema declaration.
#[derive(Debug, Clone)]
pub enum AnnotationSchemaEntry {
    AppliesTo {
        targets: Vec<String>,
        span: Span,
    },
    Key {
        key: Vec<String>,
        value_type: AnnotationValueType,
        options: Vec<AnnotationKeyOption>,
        span: Span,
    },
}

/// One option attached to an annotation schema key.
#[derive(Debug, Clone)]
pub enum AnnotationKeyOption {
    Required { value: bool, span: Span },
    Repeatable { value: bool, span: Span },
    Default { value: AnnotationValue, span: Span },
    AppliesTo { targets: Vec<String>, span: Span },
}

/// Annotation metadata value type accepted by a schema key.
#[derive(Debug, Clone)]
pub struct AnnotationValueType {
    pub text: String,
}

/// One typed property accepted by a template declaration.
#[derive(Debug, Clone)]
pub struct TemplatePropDecl {
    pub name: String,
    pub annotation: TypeExpr,
    pub default: Option<Expr>,
    pub span: Span,
}

/// Parsed shape-synonym declaration reserved for compile-time pattern expansion.
#[derive(Debug, Clone)]
pub struct ShapeDecl {
    pub name: String,
    pub params: Vec<String>,
    pub body: String,
    pub guard: Option<String>,
    pub text: String,
    pub docs: Vec<String>,
    pub is_public: bool,
    pub span: Span,
}

/// Pattern map field.
#[derive(Debug, Clone)]
pub struct MapField {
    pub key: String,
    /// Retain the source spelling category independently of the decoded key.
    pub quoted: bool,
    pub value: Box<Pattern>,
    pub required: bool,
}

/// Expression map field.
#[derive(Debug, Clone)]
pub struct MapExprField {
    pub key: String,
    /// Retain the source spelling category independently of the decoded key.
    pub quoted: bool,
    pub value: Box<Expr>,
    pub required: bool,
}

/// One descriptor-backed field inside a binary layout.
#[derive(Debug, Clone)]
pub struct BinaryLayoutField {
    pub name: String,
    pub descriptor: TypeExpr,
}

/// One segment inside a capture-bearing string pattern.
#[derive(Debug, Clone)]
pub enum StringPatternSegment {
    Literal(String),
    Capture(StringPatternCapture),
}

/// Capture slot inside a string pattern.
#[derive(Debug, Clone)]
pub struct StringPatternCapture {
    pub name: String,
    pub annotation: Option<TypeExpr>,
}

/// Pattern syntax tree used in cases, clauses, and destructuring.
#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard,
    Var(String),
    Int(i64),
    Float(f64),
    String(String),
    StringSegments(Vec<StringPatternSegment>),
    Atom(String),
    AtomLiteral(String),
    NullaryConstructorCall(String),
    Tuple(Vec<Pattern>),
    Alias {
        alias: String,
        pattern: Box<Pattern>,
    },
    List(Vec<Pattern>),
    ListCons(Vec<Pattern>, Box<Pattern>),
    Map(Vec<MapField>),
    Record {
        name: String,
        fields: Vec<MapField>,
    },
    BinaryLayout {
        endian: String,
        fields: Vec<BinaryLayoutField>,
    },
}

/// One ordered generator in a list comprehension.
#[derive(Clone)]
pub struct ListComprehensionGenerator {
    pub pattern: Pattern,
    pub pattern_span: Span,
    pub source: Box<Expr>,
}

// As with case clauses, coordinates are not part of expression shape.
impl std::fmt::Debug for ListComprehensionGenerator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListComprehensionGenerator")
            .field("pattern", &self.pattern)
            .field("source", &self.source)
            .finish()
    }
}

/// Argument values in source order. The parser keeps source locations
/// separate from the values so generated calls can inherit an outer span.
#[derive(Clone)]
pub struct CallArguments {
    pub(crate) values: Vec<Expr>,
    pub(crate) source: Option<Box<CallSource>>,
}

#[derive(Clone)]
pub(crate) struct CallSource {
    pub(crate) call: Span,
    pub(crate) callee: Span,
    pub(crate) arguments: Box<[Span]>,
}

// Display the expression list independently of its source coordinates.
impl std::fmt::Debug for CallArguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.values.fmt(f)
    }
}

impl std::ops::Deref for CallArguments {
    type Target = Vec<Expr>;

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

impl<'a> IntoIterator for &'a CallArguments {
    type Item = &'a Expr;
    type IntoIter = std::slice::Iter<'a, Expr>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}

impl<'a> IntoIterator for &'a mut CallArguments {
    type Item = &'a mut Expr;
    type IntoIter = std::slice::IterMut<'a, Expr>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.iter_mut()
    }
}

/// Expression syntax tree produced by the parser.
#[derive(Debug, Clone)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Atom(String),
    AtomLiteral(String),
    Binary(String),
    InterpolatedString {
        segments: Vec<String>,
        expressions: Vec<Expr>,
    },
    Var(String),
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    ListCons(Box<Expr>, Box<Expr>),
    Array(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>, Span),
    IndexAssign {
        span: Span,
        collection: Box<Expr>,
        index: Box<Expr>,
        value: Box<Expr>,
    },
    Map(Vec<MapExprField>),
    ListComprehension {
        expr: Box<Expr>,
        generators: Vec<ListComprehensionGenerator>,
        guards: Vec<Expr>,
    },
    Let {
        bindings: Vec<LetBinding>,
        else_clauses: Vec<CaseClause>,
        body: Option<Box<Expr>>,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: CallArguments,
        arg_names: Vec<Option<String>>,
        remote: Option<String>,
        is_fun_value: bool,
    },
    Case {
        scrutinee: Box<Expr>,
        clauses: Vec<CaseClause>,
    },
    Try {
        body: Box<Expr>,
        of_clauses: Vec<CaseClause>,
        catch_clauses: Vec<CaseClause>,
        after_clause: Option<TryAfterClause>,
    },
    If {
        clauses: Vec<IfClause>,
    },
    Fun {
        clauses: Vec<FunctionClause>,
    },
    MacroCall {
        name: String,
        args: Vec<Expr>,
    },
    RawMacro {
        span: Span,
        name: String,
        type_args: Vec<TypeExpr>,
        target: Option<Box<Expr>>,
        interpolations: Vec<Expr>,
        raw: String,
    },
    HtmlBlock(HtmlBlockExpr),
    FieldAccess {
        span: Span,
        value: Box<Expr>,
        field: String,
    },
    RecordConstruct {
        span: Span,
        name: String,
        fields: Vec<MapExprField>,
    },
    BinaryLayout {
        endian: String,
        fields: Vec<BinaryLayoutField>,
    },
    ConstructorChain {
        base: Box<Expr>,
        record: Box<Expr>,
    },
    UnaryOp {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        target_type: TypeExpr,
    },
    BinaryOp {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Quote(Box<Expr>),
    Unquote(Box<Expr>),
    Sequence(Vec<Expr>),
}

/// One binding in a `let` expression.
#[derive(Clone)]
pub struct LetBinding {
    pub pattern: Pattern,
    pub pattern_span: Span,
    pub value: Expr,
}

// As with case clauses, coordinates are not part of expression shape.
impl std::fmt::Debug for LetBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LetBinding")
            .field("pattern", &self.pattern)
            .field("value", &self.value)
            .finish()
    }
}

/// Parsed built-in block macro body.
#[derive(Debug, Clone)]
pub struct HtmlBlockExpr {
    pub macro_kind: BuiltinBlockMacro,
    pub raw: String,
    pub nodes: Vec<HtmlNode>,
}

/// Built-in raw block macro kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinBlockMacro {
    Html,
}

impl BuiltinBlockMacro {
    /// Returns the canonical source name for a built-in block macro.
    ///
    /// Inputs:
    /// - `self`: built-in macro kind.
    ///
    /// Output:
    /// - Source spelling used by the parser and formatter.
    ///
    /// Transformation:
    /// - Converts the enum discriminant back to its reserved macro name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Html => "html",
        }
    }
}

/// Node inside a parsed HTML block.
#[derive(Debug, Clone)]
pub enum HtmlNode {
    Text(String),
    Element(HtmlElement),
    Expr(Expr),
    NamedSlot(HtmlNamedSlot),
}

/// HTML element node inside an HTML block.
#[derive(Debug, Clone)]
pub struct HtmlElement {
    pub name: String,
    pub attrs: Vec<HtmlAttr>,
    pub children: Vec<HtmlNode>,
}

/// Named slot node inside an HTML block.
#[derive(Debug, Clone)]
pub struct HtmlNamedSlot {
    pub name: String,
    pub children: Vec<HtmlNode>,
}

/// HTML attribute inside an HTML element node.
#[derive(Debug, Clone)]
pub struct HtmlAttr {
    pub name: String,
    pub value: Option<HtmlAttrValue>,
}

/// HTML attribute value.
#[derive(Debug, Clone)]
pub enum HtmlAttrValue {
    Text(String),
    Expr(Expr),
}

/// Pattern, optional guard, and body for case-like expressions.
#[derive(Clone)]
pub struct CaseClause {
    pub pattern: Pattern,
    pub pattern_span: Span,
    pub guard: Option<Box<Expr>>,
    pub body_span: Span,
    pub body: Expr,
}

// As with call arguments, source coordinates do not describe expression shape.
impl std::fmt::Debug for CaseClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaseClause")
            .field("pattern", &self.pattern)
            .field("guard", &self.guard)
            .field("body", &self.body)
            .finish()
    }
}

/// Cleanup clause attached to a try expression.
#[derive(Debug, Clone)]
pub struct TryAfterClause {
    pub trigger: Box<Expr>,
    pub body: Box<Expr>,
}

/// One branch in an `if` expression.
#[derive(Clone)]
pub struct IfClause {
    pub condition: Expr,
    pub body_span: Span,
    pub body: Expr,
}

// As with call arguments, source coordinates do not describe expression shape.
impl std::fmt::Debug for IfClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IfClause")
            .field("condition", &self.condition)
            .field("body", &self.body)
            .finish()
    }
}

/// Unary operator kind.
#[derive(Debug, Clone, Copy)]
pub enum UnaryOp {
    Neg,
    Not,
    Bang,
    BitNot,
}

/// Binary operator kind.
#[derive(Debug, Clone, Copy)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    EqEq,
    NotEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    DivRem,
    Rem,
    ShiftLeft,
    ShiftRight,
    BitAnd,
    BitXor,
    BitOr,
    Range,
    In,
    And,
    Or,
}

/// Trait declaration with required and default methods.
#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub params: Vec<String>,
    pub super_traits: Vec<String>,
    pub methods: Vec<TraitMethodDecl>,
    pub constants: Vec<TraitConstDecl>,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Required or defaulted constant declared by a trait contract.
#[derive(Debug, Clone)]
pub struct TraitConstDecl {
    pub name: String,
    pub annotation: TypeExpr,
    pub default: Option<Expr>,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Method signature declared inside a trait.
#[derive(Debug, Clone)]
pub struct TraitMethodDecl {
    pub name: String,
    /// True only for `(receiver: Type) method(...)` declarations.
    pub has_receiver: bool,
    pub generic_params: Vec<String>,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub generic_bounds: Vec<String>,
    pub default_body: Option<Expr>,
    pub is_pure: bool,
    pub docs: Vec<String>,
    pub is_public: bool,
    pub span: Span,
}

/// Explicit trait implementation for a concrete type.
#[derive(Debug, Clone)]
pub struct TraitImplDecl {
    pub trait_ref: TypeExpr,
    pub generic_params: Vec<String>,
    pub for_type: TypeExpr,
    pub methods: Vec<FunctionDecl>,
    pub constants: Vec<ImplConstDecl>,
    pub is_negative: bool,
    pub is_public: bool,
    pub docs: Vec<String>,
    pub span: Span,
}

/// Associated constant value supplied by one trait implementation.
#[derive(Debug, Clone)]
pub struct ImplConstDecl {
    pub docs: Vec<String>,
    pub name: String,
    pub annotation: Option<TypeExpr>,
    pub value: Expr,
    pub span: Span,
}

/// Parsed unsupported declaration preserved for diagnostics.
#[derive(Debug, Clone)]
pub struct UnsupportedDecl {
    pub kind: String,
    pub text: String,
    pub docs: Vec<String>,
    pub span: Span,
}
