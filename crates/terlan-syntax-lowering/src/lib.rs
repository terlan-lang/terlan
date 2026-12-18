//! Semantic conversion from EBNF concrete syntax into compiler syntax nodes.
//! Recognition belongs entirely to the generated parser. Unsupported conversion
//! is an explicit error; this crate never reparses source or invokes a fallback.
use terlan_grammar::tree::{NodeKind, SyntaxNode};
use terlan_grammar::Rule;
use terlan_syntax_types::lalrpop_syntax::{
    LalrpopPostfixSyntax as Postfix, LalrpopSyntaxNode as Output, LalrpopSyntaxNodeKind as Kind,
};

/// Syntax-conversion failure carrying the production name and source byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringError {
    pub rule: String,
    pub start: usize,
    pub end: usize,
    pub message: String,
}

mod declarations;
pub use declarations::{lower_declaration, lower_interface_module, lower_module};
mod scripts;
pub use scripts::{lower_script, lower_script_body};
mod patterns;
pub use patterns::lower_pattern;
mod types;
pub use types::lower_type;

type Result<T> = std::result::Result<T, LoweringError>;

fn rule(node: &SyntaxNode) -> Option<Rule<'static>> {
    match node.kind {
        NodeKind::Rule(name) => Some(name),
        _ => None,
    }
}

fn error(node: &SyntaxNode, message: &str) -> LoweringError {
    LoweringError {
        rule: rule(node).map(Rule::as_str).unwrap_or("terminal").into(),
        start: node.start,
        end: node.end,
        message: message.into(),
    }
}

fn spelling<'a>(source: &'a str, node: &SyntaxNode) -> Result<&'a str> {
    source
        .get(node.start..node.end)
        .ok_or_else(|| error(node, "invalid source span"))
}

fn branch(node: &SyntaxNode, kind: Kind, text: Option<String>, children: Vec<Output>) -> Output {
    // Optional/empty CST tails can end at the next token's start, including
    // trivia. Undelimited semantic nodes end at their final semantic child.
    let end = if matches!(
        kind,
        Kind::Clause
            | Kind::Let
            | Kind::Sequence
            | Kind::Refutable
            | Kind::Lambda
            | Kind::Quote
            | Kind::MapField
            | Kind::PatternField
            | Kind::Generator
    ) {
        children.last().map_or(node.end, |child| child.span.end)
    } else {
        node.end
    };
    Output::branch(kind, node.start, end, text, children)
}

fn leaf(source: &str, node: &SyntaxNode, kind: Kind) -> Result<Output> {
    Ok(branch(
        node,
        kind,
        Some(spelling(source, node)?.into()),
        vec![],
    ))
}

fn rules(node: &SyntaxNode) -> impl Iterator<Item = &SyntaxNode> {
    node.children.iter().filter(|child| rule(child).is_some())
}

fn transparent(source: &str, node: &SyntaxNode) -> Result<Output> {
    let mut children = rules(node);
    let child = children
        .next()
        .ok_or_else(|| error(node, "missing expression child"))?;
    if children.next().is_some() {
        return Err(error(node, "unexpected expression children"));
    }
    lower_expression(source, child)
}

// A sequence of let bindings is flat source, even though its CST and AST are
// nested. Build the continuation from the tail without growing the call stack.
fn lower_let_chain(source: &str, mut node: &SyntaxNode) -> Result<Output> {
    let mut bindings = Vec::new();
    loop {
        while let Some(child) = transparent_expression_child(node) {
            node = child;
        }
        if !matches!(
            rule(node),
            Some(Rule::LetExpr | Rule::LambdaLetExpr | Rule::ListLambdaLetExpr)
        ) {
            break;
        }
        let children = rules(node).collect::<Vec<_>>();
        if children.len() != 3 {
            return Err(error(node, "invalid let structure"));
        }
        bindings.push((
            node,
            lower_pattern(source, children[0])?,
            lower_expression(source, children[1])?,
        ));
        node = children[2];
    }
    let mut body = lower_expression(source, node)?;
    for (node, pattern, value) in bindings.into_iter().rev() {
        body = branch(node, Kind::Let, None, vec![pattern, value, body]);
    }
    Ok(body)
}

/// Converts an expression subtree, retaining byte spans and operator grouping.
pub fn lower_expression(source: &str, mut node: &SyntaxNode) -> Result<Output> {
    // Precedence rules form long single-child chains. They carry no semantic
    // node and must not multiply recursive stack use for every nested operand.
    while let Some(child) = transparent_expression_child(node) {
        node = child;
    }
    spelling(source, node)?;
    match rule(node) {
        Some(Rule::BinaryLayout) => binary_layout(source, node),
        Some(
            Rule::RefutableExpr
            | Rule::LambdaRefutableExpr
            | Rule::ListLambdaRefutableExpr
            | Rule::RefutableBinding
            | Rule::Generator,
        ) => {
            let values = rules(node)
                .filter(|child| rule(child) != Some(Rule::ClosingSemicolon))
                .map(|child| {
                    if rule(child) == Some(Rule::RefutablePrefix) {
                        let pattern = rules(child)
                            .find(|item| rule(item) == Some(Rule::Pattern))
                            .ok_or_else(|| {
                                error(child, "refutable pattern island has not been recognized")
                            })?;
                        lower_pattern(source, pattern)
                    } else {
                        lower_expression(source, child)
                    }
                })
                .collect::<Result<_>>()?;
            Ok(branch(
                node,
                if rule(node) == Some(Rule::Generator) {
                    Kind::Generator
                } else {
                    Kind::Refutable
                },
                None,
                values,
            ))
        }
        Some(Rule::CallArg) => {
            let children = rules(node).collect::<Vec<_>>();
            match children.as_slice() {
                [value] => lower_expression(source, value),
                [name, value] => {
                    let left = leaf(source, name, Kind::Binding)?;
                    let right = lower_expression(source, value)?;
                    Ok(Output::branch(
                        Kind::IndexAssign,
                        left.span.start,
                        right.span.end,
                        Some("=".into()),
                        vec![left, right],
                    ))
                }
                _ => Err(error(node, "invalid call argument structure")),
            }
        }
        Some(Rule::TryExpr) => {
            let mut values = Vec::new();
            let mut of_count = 0;
            let mut catch_count = 0;
            let mut has_after = false;
            for child in &node.children {
                match rule(child) {
                    Some(Rule::ClosingSemicolon) => {}
                    Some(Rule::Clause) => {
                        of_count += 1;
                        values.push(lower_expression(source, child)?);
                    }
                    Some(Rule::CatchClause) => {
                        catch_count += 1;
                        values.push(lower_expression(source, child)?);
                    }
                    Some(_) => values.push(lower_expression(source, child)?),
                    None => {
                        if child.kind == NodeKind::Terminal("after") {
                            has_after = true;
                        }
                    }
                }
            }
            Ok(branch(
                node,
                Kind::Try,
                Some(format!(
                    "of:{of_count};catch:{catch_count};after:{has_after}"
                )),
                values,
            ))
        }
        Some(Rule::IndexAssignExpr | Rule::ListLambdaIndexAssignExpr) => {
            let mut children = rules(node);
            let primary = children
                .next()
                .ok_or_else(|| error(node, "missing assignment target"))?;
            let mut value = lower_expression(source, primary)?;
            let mut tail = children
                .next()
                .ok_or_else(|| error(node, "missing assignment tail"))?;
            loop {
                let parts = rules(tail).collect::<Vec<_>>();
                if parts.len() != 2 {
                    return Err(error(tail, "invalid indexed assignment"));
                }
                if rule(parts[0]) == Some(Rule::IndexSuffix) {
                    value = Output::apply_postfix(value, vec![lower_suffix(source, parts[0])?]);
                    let right = lower_expression(source, parts[1])?;
                    return Ok(Output::branch(
                        Kind::IndexAssign,
                        value.span.start,
                        right.span.end,
                        Some("=".into()),
                        vec![value, right],
                    ));
                }
                let suffix = rules(parts[0])
                    .next()
                    .ok_or_else(|| error(parts[0], "missing assignment postfix"))?;
                value = Output::apply_postfix(value, vec![lower_suffix(source, suffix)?]);
                tail = parts[1];
            }
        }
        Some(Rule::LambdaExpr | Rule::ListLambdaExpr) => {
            let mut values = Vec::new();
            for child in rules(node) {
                match rule(child) {
                    Some(Rule::LambdaOpen) => {}
                    Some(Rule::LambdaParameterList) => {
                        for param in rules(child) {
                            let children = rules(param).collect::<Vec<_>>();
                            match children.as_slice() {
                                [pattern] => values.push(lower_pattern(source, pattern)?),
                                [name, ty] => {
                                    let mut ty = lower_type(source, ty)?;
                                    // Preserve the compiler AST's annotation span,
                                    // which starts immediately after the colon.
                                    let colon = param
                                        .children
                                        .iter()
                                        .find(|child| child.kind == NodeKind::Terminal(":"))
                                        .ok_or_else(|| error(param, "missing parameter colon"))?;
                                    ty.span.start = colon.end;
                                    values.push(branch(
                                        param,
                                        Kind::Pattern,
                                        Some(spelling(source, name)?.into()),
                                        vec![ty],
                                    ));
                                }
                                _ => {
                                    return Err(error(param, "invalid lambda parameter structure"))
                                }
                            }
                        }
                    }
                    Some(Rule::LambdaBody | Rule::ListLambdaBody) => {
                        values.push(lower_expression(source, child)?)
                    }
                    _ => return Err(error(child, "unsupported lambda structure")),
                }
            }
            Ok(branch(node, Kind::Lambda, None, values))
        }
        Some(Rule::QuoteExpr | Rule::ListLambdaQuoteExpr) => Ok(branch(
            node,
            Kind::Quote,
            None,
            vec![transparent(source, node)?],
        )),
        Some(Rule::KeyedContainerExpr | Rule::NominalKeyedExpr) => {
            let nominal = rule(node) == Some(Rule::NominalKeyedExpr);
            let mut name = None;
            let mut fields = Vec::new();
            for child in rules(node) {
                match rule(child) {
                    Some(Rule::TypeName) => name = Some(spelling(source, child)?.into()),
                    Some(Rule::NominalKeyedOpen) => {}
                    Some(Rule::KeyedField) => fields.push(lower_expression(source, child)?),
                    _ => return Err(error(child, "unexpected keyed container child")),
                }
            }
            Ok(branch(
                node,
                if nominal {
                    Kind::PatternConstructor
                } else {
                    Kind::Map
                },
                name,
                fields,
            ))
        }
        Some(Rule::KeyedField) => {
            let children = rules(node).collect::<Vec<_>>();
            if children.len() != 2 {
                return Err(error(node, "invalid keyed field"));
            }
            let private = node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("#"));
            Ok(branch(
                node,
                Kind::MapField,
                Some(format!(
                    "{}{}",
                    if private { "#" } else { "" },
                    spelling(source, children[0])?
                )),
                vec![lower_expression(source, children[1])?],
            ))
        }
        Some(Rule::ConsListExpr) => Ok(branch(
            node,
            Kind::ListCons,
            None,
            rules(node)
                .map(|child| lower_expression(source, child))
                .collect::<Result<_>>()?,
        )),
        Some(Rule::LetExpr | Rule::LambdaLetExpr | Rule::ListLambdaLetExpr) => {
            lower_let_chain(source, node)
        }
        Some(Rule::CaseExpr | Rule::IfExpr) => {
            let children = rules(node)
                .filter(|child| {
                    !matches!(
                        rule(child),
                        Some(Rule::ClosingSemicolon | Rule::IfClauseSemicolon)
                    )
                })
                .map(|child| lower_expression(source, child))
                .collect::<Result<_>>()?;
            Ok(branch(
                node,
                if rule(node) == Some(Rule::CaseExpr) {
                    Kind::Case
                } else {
                    Kind::If
                },
                None,
                children,
            ))
        }
        Some(Rule::Clause | Rule::CatchClause) => {
            let mut children = rules(node);
            let patterns = children
                .next()
                .ok_or_else(|| error(node, "missing clause patterns"))?;
            let mut values = rules(patterns)
                .map(|pattern| lower_pattern(source, pattern))
                .collect::<Result<Vec<_>>>()?;
            let count = values.len();
            let expressions = children
                .map(|child| lower_expression(source, child))
                .collect::<Result<Vec<_>>>()?;
            let guard = expressions.len() == 2;
            values.extend(expressions);
            Ok(branch(
                node,
                Kind::Clause,
                Some(format!("patterns:{count};guard:{guard}")),
                values,
            ))
        }
        Some(Rule::IfClause) => {
            let mut values = Vec::new();
            for child in &node.children {
                if child.kind == NodeKind::Terminal("_") {
                    values.push(leaf(source, child, Kind::Binding)?);
                } else if rule(child).is_some() {
                    values.push(lower_expression(source, child)?);
                }
            }
            Ok(branch(node, Kind::Clause, Some("if".into()), values))
        }
        Some(Rule::Int) => leaf(source, node, Kind::Int),
        Some(Rule::Float) => leaf(source, node, Kind::Float),
        Some(Rule::StringLiteral) => leaf(source, node, Kind::String),
        Some(Rule::AtomLiteralExpr) => {
            let value = rules(node)
                .next()
                .ok_or_else(|| error(node, "missing atom spelling"))?;
            Ok(branch(
                node,
                Kind::AtomLiteral,
                Some(spelling(source, value)?.into()),
                vec![],
            ))
        }
        Some(Rule::MacroExpr) => {
            let name = rules(node)
                .next()
                .ok_or_else(|| error(node, "missing macro name"))?;
            Ok(branch(
                node,
                Kind::MacroCall,
                Some(spelling(source, name)?.into()),
                vec![],
            ))
        }
        Some(Rule::UnquoteExpr) => Ok(branch(
            node,
            Kind::Unquote,
            None,
            vec![transparent(source, node)?],
        )),
        Some(Rule::RawMacroExpr) => leaf(source, node, Kind::RawMacro),
        Some(Rule::HtmlBlockExpr) => Ok(branch(node, Kind::RawMacro, Some("html".into()), vec![])),
        Some(Rule::ComprehensionQualifier | Rule::ComprehensionFilter) => transparent(source, node),
        Some(Rule::ListGeneratorExpr) => Ok(branch(
            node,
            Kind::ListComprehension,
            None,
            rules(node)
                .map(|child| lower_expression(source, child))
                .collect::<Result<_>>()?,
        )),
        Some(Rule::Binding | Rule::UpperIdent | Rule::LocalName | Rule::ConfigBool) => {
            leaf(source, node, Kind::Binding)
        }
        Some(
            Rule::AssignmentExpr
            | Rule::AssignExpr
            | Rule::LambdaLeadingBody
            | Rule::LambdaBody
            | Rule::ListLambdaLeadingBody
            | Rule::ListLambdaBody,
        ) => transparent(source, node),
        Some(Rule::Expr | Rule::LambdaConstructorBody | Rule::ListLambdaConstructorBody) => {
            let children = rules(node)
                .filter(|child| !matches!(rule(child), Some(Rule::LambdaSequenceSemicolon)))
                .map(|child| lower_expression(source, child))
                .collect::<Result<Vec<_>>>()?;
            match children.len() {
                0 => Err(error(node, "empty expression sequence")),
                1 => Ok(children.into_iter().next().unwrap()),
                _ => Ok(branch(node, Kind::Sequence, None, children)),
            }
        }
        Some(Rule::PrimaryExpr) => {
            let value = transparent(source, node)?;
            if node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("("))
            {
                Ok(branch(node, Kind::Group, None, vec![value]))
            } else {
                Ok(value)
            }
        }
        Some(Rule::TupleExpr | Rule::ArrayExpr | Rule::ListExpr) => {
            let kind = match rule(node) {
                Some(Rule::TupleExpr) => Kind::Tuple,
                Some(Rule::ArrayExpr) => Kind::Array,
                _ => Kind::List,
            };
            let children = rules(node)
                .map(|child| lower_expression(source, child))
                .collect::<Result<_>>()?;
            Ok(branch(node, kind, None, children))
        }
        Some(Rule::UnaryExpr) => {
            let children = rules(node).collect::<Vec<_>>();
            if children.len() == 1 {
                return lower_expression(source, children[0]);
            }
            if children.len() != 2 || rule(children[0]) != Some(Rule::UnaryOp) {
                return Err(error(node, "invalid unary expression"));
            }
            Ok(branch(
                node,
                Kind::Unary,
                Some(spelling(source, children[0])?.into()),
                vec![lower_expression(source, children[1])?],
            ))
        }
        Some(
            Rule::OrExpr
            | Rule::AndExpr
            | Rule::CmpExpr
            | Rule::BitOrExpr
            | Rule::BitXorExpr
            | Rule::BitAndExpr
            | Rule::ShiftExpr
            | Rule::AddExpr
            | Rule::MulExpr
            | Rule::ListElementOrExpr
            | Rule::ListElementAndExpr
            | Rule::ListElementCmpExpr,
        ) => {
            let mut children = node.children.iter();
            let first = children
                .next()
                .ok_or_else(|| error(node, "missing operator operand"))?;
            let mut value = lower_expression(source, first)?;
            while let Some(operator) = children.next() {
                let right = children
                    .next()
                    .ok_or_else(|| error(node, "missing right operand"))?;
                let right = lower_expression(source, right)?;
                value = Output::branch(
                    Kind::Binary,
                    value.span.start,
                    right.span.end,
                    Some(spelling(source, operator)?.into()),
                    vec![value, right],
                );
            }
            Ok(value)
        }
        Some(Rule::ConstructorChainExpr | Rule::ListElementExpr | Rule::ListElementChain) => {
            let mut values = rules(node)
                .map(|child| lower_expression(source, child))
                .collect::<Result<Vec<_>>>()?;
            if values.len() == 1 {
                return Ok(values.remove(0));
            }
            let first = values
                .first()
                .ok_or_else(|| error(node, "missing constructor operand"))?;
            let end = values.last().unwrap().span.end;
            Ok(Output::branch(
                Kind::ConstructorChain,
                first.span.start,
                end,
                Some("with".into()),
                values,
            ))
        }
        Some(Rule::ListElementBitwiseExpr) => {
            let mut children = node.children.iter();
            let first = children
                .next()
                .ok_or_else(|| error(node, "missing bitwise operand"))?;
            let left = lower_expression(source, first)?;
            let mut tail = Vec::new();
            while let Some(operator) = children.next() {
                let right = children
                    .next()
                    .ok_or_else(|| error(node, "missing bitwise right operand"))?;
                tail.push((
                    spelling(source, operator)?.into(),
                    lower_expression(source, right)?,
                ));
            }
            Ok(Output::fold_bitwise(left, tail))
        }
        Some(Rule::CastExpr) => {
            let mut children = rules(node);
            let first = children
                .next()
                .ok_or_else(|| error(node, "missing cast operand"))?;
            let mut value = lower_expression(source, first)?;
            for target in children {
                let target = lower_type(source, target)?;
                value = Output::branch(
                    Kind::Cast,
                    value.span.start,
                    target.span.end,
                    Some("as".into()),
                    vec![value, target],
                );
            }
            Ok(value)
        }
        Some(Rule::PostfixExpr) => {
            let mut children = rules(node);
            let primary = children
                .next()
                .ok_or_else(|| error(node, "missing postfix base"))?;
            let tail = children
                .next()
                .ok_or_else(|| error(node, "missing postfix tail"))?;
            let value = lower_expression(source, primary)?;
            let mut suffixes = Vec::new();
            lower_postfix(source, tail, &mut suffixes)?;
            Ok(Output::apply_postfix(value, suffixes))
        }
        _ => Err(error(node, "expression conversion is not implemented yet")),
    }
}

fn lower_postfix(source: &str, tail: &SyntaxNode, suffixes: &mut Vec<Postfix>) -> Result<()> {
    let mut current = tail;
    while !current.children.is_empty() {
        let mut children = rules(current);
        let wrapper = children
            .next()
            .ok_or_else(|| error(current, "missing postfix suffix"))?;
        let suffix = rules(wrapper)
            .next()
            .ok_or_else(|| error(wrapper, "missing postfix operation"))?;
        suffixes.push(lower_suffix(source, suffix)?);
        current = children
            .next()
            .ok_or_else(|| error(current, "missing postfix continuation"))?;
    }
    Ok(())
}

fn lower_suffix(source: &str, suffix: &SyntaxNode) -> Result<Postfix> {
    let end = suffix.end;
    Ok(match rule(suffix) {
        Some(Rule::SqlSuffix) => {
            let query = rules(suffix)
                .find(|node| rule(node) == Some(Rule::TypedSqlExpr))
                .ok_or_else(|| error(suffix, "missing SQL block"))?;
            Postfix::Sql(leaf(source, query, Kind::RawMacro)?)
        }
        Some(Rule::FieldSuffix) => {
            let name = rules(suffix)
                .find(|child| rule(child) == Some(Rule::NameRef))
                .ok_or_else(|| error(suffix, "missing field name"))?;
            let private = suffix
                .children
                .iter()
                .any(|child| child.kind == NodeKind::Terminal("#"));
            Postfix::Field {
                field: format!(
                    "{}{}",
                    if private { "#" } else { "" },
                    spelling(source, name)?
                ),
                end,
            }
        }
        Some(Rule::IndexSuffix) => {
            let index = rules(suffix)
                .next()
                .ok_or_else(|| error(suffix, "missing index"))?;
            Postfix::Index {
                index: lower_expression(source, index)?,
                end,
            }
        }
        Some(Rule::FunCallSuffix) => {
            let mut args = Vec::new();
            let mut type_args = None;
            for child in rules(suffix) {
                match rule(child) {
                    Some(Rule::GenericCallTypeArgs) => {
                        let mut values = Vec::new();
                        for list in
                            rules(child).filter(|item| rule(item) == Some(Rule::TypeExprList))
                        {
                            for arg in rules(list) {
                                values.push(lower_type(source, arg)?);
                            }
                        }
                        type_args = Some(values);
                    }
                    Some(Rule::CallArgList) => {
                        for arg in rules(child) {
                            args.push(lower_expression(source, arg)?);
                        }
                    }
                    _ => return Err(error(child, "unsupported call argument structure")),
                }
            }
            match type_args {
                Some(type_args) => Postfix::GenericCall {
                    type_args,
                    args,
                    end,
                },
                None => Postfix::Call { args, end },
            }
        }
        _ => return Err(error(suffix, "unsupported postfix operation")),
    })
}

fn transparent_expression_child(node: &SyntaxNode) -> Option<&SyntaxNode> {
    match rule(node)? {
        Rule::PrimaryExpr
            if node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("(")) =>
        {
            None
        }
        Rule::PostfixExpr => {
            let mut children = rules(node);
            let primary = children.next()?;
            let tail = children.next()?;
            (tail.children.is_empty() && children.next().is_none()).then_some(primary)
        }
        Rule::AssignmentExpr
        | Rule::AssignExpr
        | Rule::LambdaLeadingBody
        | Rule::ListLambdaLeadingBody
        | Rule::ListLambdaBody
        | Rule::ListLambdaConstructorBody
        | Rule::ListElementChain
        | Rule::LambdaBody
        | Rule::Expr
        | Rule::LambdaConstructorBody
        | Rule::PrimaryExpr
        | Rule::UnaryExpr
        | Rule::ConstructorChainExpr
        | Rule::ListElementExpr
        | Rule::OrExpr
        | Rule::AndExpr
        | Rule::CmpExpr
        | Rule::BitOrExpr
        | Rule::BitXorExpr
        | Rule::BitAndExpr
        | Rule::ShiftExpr
        | Rule::AddExpr
        | Rule::MulExpr
        | Rule::ListElementOrExpr
        | Rule::ListElementAndExpr
        | Rule::ListElementCmpExpr
        | Rule::ListElementBitwiseExpr
        | Rule::CastExpr
        | Rule::ComprehensionQualifier
        | Rule::ComprehensionFilter
        | Rule::CallArg => {
            let mut children = rules(node);
            let child = children.next()?;
            children.next().is_none().then_some(child)
        }
        _ => None,
    }
}

fn binary_layout(source: &str, node: &SyntaxNode) -> Result<Output> {
    let names = rules(node)
        .filter(|part| rule(part) == Some(Rule::NameRef))
        .collect::<Vec<_>>();
    if names.len() != 1 {
        return Err(error(node, "invalid binary layout header"));
    }
    let mut fields = Vec::new();
    for field in rules(node).filter(|part| rule(part) == Some(Rule::BinaryLayoutField)) {
        let key = rules(field)
            .find(|part| rule(part) == Some(Rule::BinaryLayoutKey))
            .ok_or_else(|| error(field, "missing binary field key"))?;
        let descriptor = rules(field)
            .find(|part| rule(part) == Some(Rule::TypeExpr))
            .ok_or_else(|| error(field, "missing binary field descriptor"))?;
        let descriptor = lower_type(source, descriptor)?;
        fields.push(Output::branch(
            Kind::BinaryLayoutField,
            field.start,
            descriptor.span.end,
            Some(spelling(source, key)?.into()),
            vec![descriptor],
        ));
    }
    Ok(branch(
        node,
        Kind::BinaryLayout,
        Some(format!("Binary[{}]", spelling(source, names[0])?)),
        fields,
    ))
}

mod configuration;
pub use configuration::lower_metadata;
pub use terlan_syntax_types::configuration::{SyntaxConfigEntryOutput, SyntaxConfigValueOutput};
