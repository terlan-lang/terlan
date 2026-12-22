use super::*;

/// Converts a recognized pattern; recognition remains in the EBNF parser.
pub fn lower_pattern(source: &str, node: &SyntaxNode) -> Result<Output> {
    spelling(source, node)?;
    let children = rules(node).collect::<Vec<_>>();
    match rule(node) {
        Some(Rule::BinaryLayout) => binary_layout(source, node),
        Some(Rule::StructuralParameterPattern) => {
            let Some(first) = children.first() else {
                return leaf(source, node, Kind::Pattern);
            };
            if rule(first) != Some(Rule::ConstructorAtom) {
                return lower_pattern(source, first);
            }
            let mut arguments = Vec::new();
            for list in children.iter().skip(1) {
                for argument in rules(list) {
                    arguments.push(lower_pattern(source, argument)?);
                }
            }
            Ok(branch(
                node,
                Kind::PatternConstructor,
                Some(spelling(source, first)?.into()),
                arguments,
            ))
        }
        Some(Rule::Pattern | Rule::LetBindingPattern) => {
            let child = children
                .first()
                .ok_or_else(|| error(node, "missing pattern"))?;
            lower_pattern(source, child)
        }
        Some(Rule::PrimaryPattern | Rule::BindingSubpattern) => {
            let Some(child) = children.first() else {
                return leaf(source, node, Kind::Pattern);
            };
            if rule(child) == Some(Rule::Int)
                && node
                    .children
                    .first()
                    .is_some_and(|part| part.kind == NodeKind::Terminal("-"))
            {
                return Ok(branch(
                    node,
                    Kind::Int,
                    Some(format!("-{}", spelling(source, child)?)),
                    vec![],
                ));
            }
            let value = lower_pattern(source, child)?;
            if node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("("))
            {
                Ok(branch(
                    node,
                    Kind::Pattern,
                    Some("group".into()),
                    vec![value],
                ))
            } else {
                Ok(value)
            }
        }
        Some(Rule::Int) => leaf(source, node, Kind::Int),
        Some(
            Rule::Binding
            | Rule::ConfigBool
            | Rule::Float
            | Rule::StringLiteral
            | Rule::QualifiedConstantPattern,
        ) => leaf(source, node, Kind::Pattern),
        Some(Rule::AtomLiteralExpr) => {
            let value = children
                .first()
                .ok_or_else(|| error(node, "missing atom spelling"))?;
            Ok(branch(
                node,
                Kind::Pattern,
                Some(spelling(source, value)?.into()),
                vec![],
            ))
        }
        Some(Rule::TuplePattern | Rule::BindingTuplePattern | Rule::ListPattern) => {
            let kind = if rule(node) != Some(Rule::ListPattern) {
                Kind::PatternTuple
            } else if node
                .children
                .iter()
                .any(|child| child.kind == NodeKind::Terminal("|"))
            {
                Kind::PatternListCons
            } else {
                Kind::PatternList
            };
            let values = children
                .into_iter()
                .map(|child| lower_pattern(source, child))
                .collect::<Result<_>>()?;
            Ok(branch(node, kind, None, values))
        }
        Some(Rule::KeyedContainerPattern | Rule::StructPattern) => {
            let nominal = rule(node) == Some(Rule::StructPattern);
            let mut name = None;
            let mut fields = Vec::new();
            for child in children {
                match rule(child) {
                    Some(Rule::TypeName) => name = Some(spelling(source, child)?.into()),
                    Some(Rule::NominalKeyedOpen) => {}
                    Some(Rule::PatternKeyedField | Rule::StructPatternField) => {
                        fields.push(lower_pattern(source, child)?)
                    }
                    _ => return Err(error(child, "unexpected keyed pattern child")),
                }
            }
            Ok(branch(
                node,
                if nominal {
                    Kind::PatternConstructor
                } else {
                    Kind::PatternMap
                },
                name,
                fields,
            ))
        }
        Some(Rule::PatternKeyedField | Rule::StructPatternField) => {
            if children.len() != 2 {
                return Err(error(node, "invalid pattern field"));
            }
            let private = node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("#"));
            Ok(branch(
                node,
                Kind::PatternField,
                Some(format!(
                    "{}{}",
                    if private { "#" } else { "" },
                    spelling(source, children[0])?
                )),
                vec![lower_pattern(source, children[1])?],
            ))
        }
        Some(Rule::ConstructorPattern) => {
            let name = children
                .first()
                .ok_or_else(|| error(node, "missing constructor name"))?;
            let args = node
                .children
                .iter()
                .any(|child| child.kind == NodeKind::Terminal("("));
            let mut values = Vec::new();
            for list in children.iter().skip(1) {
                for arg in rules(list) {
                    values.push(lower_pattern(source, arg)?);
                }
            }
            Ok(branch(
                node,
                if args {
                    Kind::PatternConstructor
                } else {
                    Kind::Pattern
                },
                Some(spelling(source, name)?.into()),
                values,
            ))
        }
        _ => Err(error(node, "pattern conversion is not implemented yet")),
    }
}
