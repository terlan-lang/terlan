//! Production EBNF recognition and explicit syntax conversion. No parser retry.
use super::super::lalrpop_syntax::{
    LALRPOP_MODULE_OUTPUT_SCHEMA, LALRPOP_PATTERN_OUTPUT_SCHEMA, LALRPOP_TYPE_OUTPUT_SCHEMA,
};
use super::*;

fn recognition(error: terlan_source_parser::ParseError) -> LalrpopBoundaryError {
    LalrpopBoundaryError {
        message: error.message,
        span: error.span,
    }
}
fn conversion(error: terlan_syntax_lowering::LoweringError) -> LalrpopBoundaryError {
    LalrpopBoundaryError {
        message: error.message,
        span: Span::new(error.start, error.end),
    }
}
fn validate(
    root: super::super::lalrpop_syntax::LalrpopSyntaxNode,
) -> LalrpopBoundaryResult<super::super::lalrpop_syntax::LalrpopSyntaxNode> {
    let root = normalize_lalrpop_expression(root);
    validate_lalrpop_expression(&root)
        .map_err(|(message, span)| LalrpopBoundaryError { message, span })?;
    Ok(root)
}

/// Recognizes, lowers, and validates an expression with its source identity.
pub fn parse_lalrpop_expression(input: &str) -> LalrpopBoundaryResult<LalrpopExpressionOutput> {
    let (_, identity) = lex_fragment(input)?;
    let tree = terlan_source_parser::parse_expression(input).map_err(recognition)?;
    let root = terlan_syntax_lowering::lower_expression(input, &tree).map_err(conversion)?;
    Ok(LalrpopExpressionOutput::new(&identity, validate(root)?))
}
/// Recognizes and lowers a type expression into a schema-tagged boundary result.
pub fn parse_lalrpop_type(input: &str) -> LalrpopBoundaryResult<LalrpopFragmentOutput> {
    let (_, identity) = lex_fragment(input)?;
    let tree = terlan_source_parser::parse_type(input).map_err(recognition)?;
    let root = terlan_syntax_lowering::lower_type(input, &tree).map_err(conversion)?;
    Ok(LalrpopFragmentOutput::new(
        LALRPOP_TYPE_OUTPUT_SCHEMA,
        &identity,
        root,
    ))
}
/// Recognizes and lowers a pattern into a schema-tagged boundary result.
pub fn parse_lalrpop_pattern(input: &str) -> LalrpopBoundaryResult<LalrpopFragmentOutput> {
    let (_, identity) = lex_fragment(input)?;
    let tree = terlan_source_parser::parse_pattern(input).map_err(recognition)?;
    let root = terlan_syntax_lowering::lower_pattern(input, &tree).map_err(conversion)?;
    Ok(LalrpopFragmentOutput::new(
        LALRPOP_PATTERN_OUTPUT_SCHEMA,
        &identity,
        root,
    ))
}
/// Recognizes and lowers a module under ordinary source declaration policy.
pub fn parse_lalrpop_module_syntax(
    input: &str,
) -> LalrpopBoundaryResult<LalrpopModuleSyntaxOutput> {
    module(input, false)
}
/// Recognizes and lowers an interface module under interface declaration policy.
pub fn parse_lalrpop_interface_syntax(
    input: &str,
) -> LalrpopBoundaryResult<LalrpopModuleSyntaxOutput> {
    module(input, true)
}
fn module(input: &str, interface: bool) -> LalrpopBoundaryResult<LalrpopModuleSyntaxOutput> {
    let (_, identity) = lex_fragment(input)?;
    let tree = terlan_source_parser::parse_source(input).map_err(recognition)?;
    let convert = if interface {
        terlan_syntax_lowering::lower_interface_module
    } else {
        terlan_syntax_lowering::lower_module
    };
    let root = validate(convert(input, &tree).map_err(conversion)?)?;
    Ok(envelope(&identity, root))
}
/// Recognizes and lowers a script under the supplied synthetic module name.
/// Validates the resulting syntax tree and retains the original source identity.
pub fn parse_script_syntax(
    input: &str,
    module_name: &str,
) -> LalrpopBoundaryResult<LalrpopModuleSyntaxOutput> {
    let (_, identity) = lex_fragment(input)?;
    let tree = terlan_source_parser::parse_source(input).map_err(recognition)?;
    let root = validate(
        terlan_syntax_lowering::lower_script(input, &tree, module_name).map_err(conversion)?,
    )?;
    Ok(envelope(&identity, root))
}
fn envelope(
    identity: &str,
    root: super::super::lalrpop_syntax::LalrpopSyntaxNode,
) -> LalrpopModuleSyntaxOutput {
    LalrpopModuleSyntaxOutput {
        schema: LALRPOP_MODULE_OUTPUT_SCHEMA,
        grammar_identity: identity.to_owned(),
        module_name: root.children[0]
            .text
            .clone()
            .expect("converted module has an identity"),
        root,
    }
}

/// Recognizes only the module declaration, preserving the header API's policy
/// of lexing the complete input while leaving body syntax to the module parser.
pub fn parse_lalrpop_module_header(
    input: &str,
) -> LalrpopBoundaryResult<LalrpopModuleHeaderOutput> {
    let tokens = lex(input).map_err(|errors| {
        let error = errors
            .into_iter()
            .next()
            .expect("lexer failure has a diagnostic");
        LalrpopBoundaryError {
            message: error.message,
            span: error.span,
        }
    })?;
    parse_module_header_tokens(input, tokens)
}

pub(crate) fn parse_module_header_tokens(
    input: &str,
    tokens: Vec<Token>,
) -> LalrpopBoundaryResult<LalrpopModuleHeaderOutput> {
    let first = tokens
        .iter()
        .find(|token| !is_trivia(&token.kind) && token.kind != TokenKind::EOF);
    if first.is_none_or(|token| !matches!(token.kind, TokenKind::Module | TokenKind::Import)) {
        return Err(LalrpopBoundaryError {
            message: if first.is_some() {
                "unexpected token; expected `module`"
            } else {
                "unexpected end of input; expected `module`"
            }
            .into(),
            span: first.map_or(Span::new(input.len(), input.len()), |token| token.span()),
        });
    }
    let header_tokens = module_header_tokens(tokens);
    let end = header_tokens
        .iter()
        .rev()
        .find(|token| !is_trivia(&token.kind) && token.kind != TokenKind::EOF)
        .map_or(input.len(), |token| token.end);
    let source = &input[..end];
    let tree = terlan_source_parser::parse_source(source).map_err(|error| {
        let mut error = recognition(error);
        if error.message == "expected `.` after this declaration" {
            error.message = "unexpected end of input; expected `.`".into();
        }
        error
    })?;
    let root = terlan_syntax_lowering::lower_module(source, &tree).map_err(conversion)?;
    let header = &root.children[0];
    Ok(LalrpopModuleHeaderOutput {
        module_name: header.text.clone().expect("module declaration has a name"),
        span: header.span,
    })
}
