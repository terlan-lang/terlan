use super::*;

/// Converts a recognized pattern; recognition remains in the EBNF parser.
pub fn lower_pattern(source: &str, node: &SyntaxNode) -> Result<Output> {
    spelling(source, node)?;
    let children = rules(node).collect::<Vec<_>>();
    match rule(node) {
        Some("BinaryLayout") => binary_layout(source, node),
        Some("StructuralParameterPattern") => {
            let Some(first) = children.first() else {
                return leaf(source, node, Kind::Pattern);
            };
            if rule(first) != Some("ConstructorAtom") {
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
        Some("Pattern" | "LetBindingPattern") => {
            let child = children
                .first()
                .ok_or_else(|| error(node, "missing pattern"))?;
            lower_pattern(source, child)
        }
        Some("PrimaryPattern" | "BindingSubpattern") => {
            let Some(child) = children.first() else {
                return leaf(source, node, Kind::Pattern);
            };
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
        Some(
            "Binding"
            | "ConfigBool"
            | "Int"
            | "Float"
            | "StringLiteral"
            | "QualifiedConstantPattern",
        ) => leaf(source, node, Kind::Pattern),
        Some("AtomLiteralExpr") => {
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
        Some("TuplePattern" | "BindingTuplePattern" | "ListPattern") => {
            let kind = if rule(node) != Some("ListPattern") {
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
        Some("KeyedContainerPattern" | "StructPattern") => {
            let nominal = rule(node) == Some("StructPattern");
            let mut name = None;
            let mut fields = Vec::new();
            for child in children {
                match rule(child) {
                    Some("TypeName") => name = Some(spelling(source, child)?.into()),
                    Some("NominalKeyedOpen") => {}
                    Some("PatternKeyedField" | "StructPatternField") => {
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
        Some("PatternKeyedField" | "StructPatternField") => {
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
        Some("ConstructorPattern") => {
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
