use super::*;

/// Constructs the script module directly from recognized source. Synthetic
/// declarations have empty spans; user declarations retain original offsets.
pub fn lower_script(source: &str, node: &SyntaxNode, module_name: &str) -> Result<Output> {
    if rule(node) != Some(Rule::SyntaxSpec) {
        return Err(error(node, "expected complete source"));
    }
    let synthetic = |kind, text: &str| Output::branch(kind, 0, 0, Some(text.into()), vec![]);
    let mut values = vec![
        synthetic(Kind::ModuleDeclaration, module_name),
        synthetic(
            Kind::ImportDeclaration,
            "std.test.Test.{assert, assert_equal, assert_false, assert_not_equal, assert_true, fail}",
        ),
        synthetic(
            Kind::ImportDeclaration,
            "std.vm.Process.{exit_reason as __script_exit_reason, fail as __script_fail}",
        ),
    ];
    let mut sequence = rules(node)
        .find(|part| rule(part) == Some(Rule::SourceSequence))
        .ok_or_else(|| error(node, "missing source sequence"))?;
    let mut prelude_end = 0;
    let script = loop {
        for declaration in rules(sequence).filter(|part| rule(part) == Some(Rule::Declaration)) {
            let value = lower_declaration(source, declaration)?;
            declarations::reject_source_export(declaration, &value)?;
            if value.kind == Kind::ModuleDeclaration {
                return Err(error(declaration, "scripts cannot declare module"));
            }
            if value.kind == Kind::FunctionDeclaration
                && (value.text.as_deref().is_some_and(|text| {
                    text.split(';')
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .last()
                        == Some("main")
                }) || value.children.iter().any(|clause| {
                    clause.kind == Kind::Clause
                        && clause
                            .text
                            .as_deref()
                            .is_some_and(|text| text.split(';').next() == Some("main"))
                }))
            {
                return Err(error(declaration, "scripts cannot define main"));
            }
            prelude_end = declaration.end;
            values.push(value);
        }
        if let Some(script) = rules(sequence).find(|part| rule(part) == Some(Rule::ScriptBody)) {
            break script;
        }
        sequence = rules(sequence)
            .find(|part| rule(part) == Some(Rule::SourceSequence))
            .ok_or_else(|| error(sequence, "script is missing its executable expression"))?;
    };
    // The entrypoint owns leading comments after the declaration prelude.
    // Whitespace alone is excluded, as in the canonical lexer. Expression
    // spans still begin at their own tokens.
    let prefix = source
        .get(prelude_end..script.start)
        .ok_or_else(|| error(script, "invalid script prelude span"))?;
    let body_start = prelude_end + prefix.len() - prefix.trim_start().len();
    values.push(Output::branch(
        Kind::FunctionDeclaration,
        body_start,
        source.len(),
        Some(
            "pub main;generics:0;head_constraints:0;params:0;constraints:0;body:true;script:true"
                .into(),
        ),
        vec![
            Output::branch(
                Kind::Type,
                body_start,
                body_start,
                Some("Unit".into()),
                vec![],
            ),
            lower_script_body(source, script)?,
        ],
    ));
    Ok(Output::branch(Kind::Module, 0, source.len(), None, values))
}

/// Lowers authored script expressions directly, without synthetic source or
/// reparsing. An implicit binding scopes over the remaining script expressions.
pub fn lower_script_body(source: &str, node: &SyntaxNode) -> Result<Output> {
    if rule(node) != Some(Rule::ScriptBody) {
        return Err(error(node, "expected ScriptBody"));
    }
    let expressions = rules(node).collect::<Vec<_>>();
    let mut rest: Option<Output> = None;
    for expression in expressions.into_iter().rev() {
        let value = rules(expression)
            .next()
            .ok_or_else(|| error(expression, "missing script expression"))?;
        if rule(value) == Some(Rule::ScriptBinding) {
            let parts = rules(value).collect::<Vec<_>>();
            if parts.len() != 2 || rule(parts[0]) != Some(Rule::Binding) {
                return Err(error(value, "invalid script binding"));
            }
            let binding = lower_expression(source, parts[0])?;
            let initializer = lower_expression(source, parts[1])?;
            let mut pattern = binding.clone();
            pattern.kind = Kind::Pattern;
            let body = rest.take().unwrap_or(binding);
            rest = Some(Output::branch(
                Kind::Let,
                value.start,
                body.span.end,
                None,
                vec![pattern, initializer, body],
            ));
        } else {
            let first = lower_expression(source, value)?;
            rest = Some(match rest.take() {
                None => first,
                Some(tail) => {
                    let start = first.span.start;
                    let end = tail.span.end;
                    let mut children = vec![first];
                    if tail.kind == Kind::Sequence {
                        children.extend(tail.children);
                    } else {
                        children.push(tail);
                    }
                    Output::branch(Kind::Sequence, start, end, None, children)
                }
            });
        }
    }
    rest.ok_or_else(|| error(node, "script is missing its executable expression"))
}
