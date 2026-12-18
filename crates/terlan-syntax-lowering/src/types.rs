use super::*;

/// Converts recognized type structure without parsing type text a second time.
pub fn lower_type(source: &str, node: &SyntaxNode) -> Result<Output> {
    spelling(source, node)?;
    let children = rules(node).collect::<Vec<_>>();
    let lower_children = || {
        children
            .iter()
            .map(|child| lower_type(source, child))
            .collect::<Result<Vec<_>>>()
    };
    match rule(node) {
        Some(Rule::TypeExpr | Rule::ReceiverType | Rule::TypeLiteral | Rule::TraitRef) => {
            let child = children
                .first()
                .ok_or_else(|| error(node, "missing type"))?;
            lower_type(source, child)
        }
        Some(Rule::TypePrimary) => {
            let child = children
                .first()
                .ok_or_else(|| error(node, "missing type primary"))?;
            let value = lower_type(source, child)?;
            if node
                .children
                .first()
                .is_some_and(|child| child.kind == NodeKind::Terminal("("))
            {
                Ok(branch(node, Kind::Type, Some("group".into()), vec![value]))
            } else {
                Ok(value)
            }
        }
        Some(Rule::TypeArrow | Rule::TypeUnion) => {
            let mut values = Vec::new();
            for child in &children {
                if rule(child) != Some(Rule::LambdaOpen) {
                    values.push(lower_type(source, child)?);
                }
            }
            let arrow = rule(node) == Some(Rule::TypeArrow)
                && children
                    .first()
                    .is_some_and(|child| rule(child) == Some(Rule::LambdaOpen));
            if !arrow && values.len() == 1 {
                return Ok(values.remove(0));
            }
            Ok(branch(
                node,
                if arrow {
                    Kind::TypeArrow
                } else {
                    Kind::TypeUnion
                },
                Some(if arrow { "->" } else { "|" }.into()),
                values,
            ))
        }
        Some(Rule::TypeArgument) => {
            let mut values = lower_children()?;
            if values.len() == 1 {
                Ok(values.remove(0))
            } else {
                Ok(branch(
                    node,
                    Kind::Type,
                    Some(spelling(source, node)?.into()),
                    values,
                ))
            }
        }
        Some(Rule::AppliedTypeRef) => {
            let mut args = Vec::new();
            for child in &children {
                if rule(child) == Some(Rule::TypeArgs) {
                    for list in rules(child) {
                        for arg in rules(list) {
                            args.push(lower_type(source, arg)?);
                        }
                    }
                }
            }
            Ok(branch(
                node,
                Kind::Type,
                Some(spelling(source, node)?.into()),
                args,
            ))
        }
        Some(Rule::NamedType) => {
            let fields = children
                .iter()
                .skip(1)
                .map(|child| lower_type(source, child))
                .collect::<Result<Vec<_>>>()?;
            let named = rule(children[0]) == Some(Rule::TypeName)
                || children
                    .iter()
                    .skip(1)
                    .any(|child| rule(child) == Some(Rule::TypeKeyedField));
            Ok(branch(
                node,
                if named { Kind::TypeTuple } else { Kind::Type },
                Some(if named {
                    "named".into()
                } else {
                    spelling(source, node)?.into()
                }),
                fields,
            ))
        }
        Some(Rule::CastTypePrimary) => {
            let child = children
                .first()
                .ok_or_else(|| error(node, "missing cast type"))?;
            if rule(child) == Some(Rule::CastTypePrimary) {
                Ok(branch(
                    node,
                    Kind::TypeList,
                    Some("list".into()),
                    vec![lower_type(source, child)?],
                ))
            } else {
                let args = children
                    .iter()
                    .skip(1)
                    .flat_map(|list| rules(list))
                    .map(|child| lower_type(source, child))
                    .collect::<Result<_>>()?;
                Ok(branch(
                    node,
                    Kind::Type,
                    Some(spelling(source, node)?.into()),
                    args,
                ))
            }
        }
        Some(Rule::TypeList) => Ok(branch(
            node,
            Kind::TypeList,
            Some("list".into()),
            lower_children()?,
        )),
        Some(Rule::TypeTuple) => {
            let mut values = Vec::new();
            for child in &children {
                if rule(child) == Some(Rule::TypeTupleTail) {
                    for item in rules(child) {
                        values.push(lower_type(source, item)?);
                    }
                } else {
                    values.push(lower_type(source, child)?);
                }
            }
            Ok(branch(node, Kind::TypeTuple, None, values))
        }
        Some(Rule::TypeKeyedContainer) => Ok(branch(node, Kind::TypeMap, None, lower_children()?)),
        Some(Rule::TypeKeyedField) => {
            if children.len() != 2 {
                return Err(error(node, "invalid type field"));
            }
            Ok(branch(
                node,
                Kind::TypeField,
                Some(spelling(source, children[0])?.into()),
                vec![lower_type(source, children[1])?],
            ))
        }
        Some(Rule::ExistentialType) => Ok(branch(
            node,
            Kind::TypeExistential,
            Some("exists".into()),
            children
                .iter()
                .filter(|child| rule(child) != Some(Rule::SelectorDot))
                .map(|child| lower_type(source, child))
                .collect::<Result<_>>()?,
        )),
        Some(Rule::AtomTypeLiteral) => Ok(branch(
            node,
            Kind::Type,
            Some(spelling(source, node)?.into()),
            lower_children()?,
        )),
        Some(
            Rule::TypeVar
            | Rule::TypeName
            | Rule::TypeRef
            | Rule::TypePlaceholder
            | Rule::Int
            | Rule::Float
            | Rule::StringLiteral,
        ) => leaf(source, node, Kind::Type),
        _ => Err(error(node, "type conversion is not implemented yet")),
    }
}
