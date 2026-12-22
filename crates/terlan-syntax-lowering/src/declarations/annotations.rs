//! Lower annotation definitions and uses from typed grammar nodes.
use super::*;
use terlan_syntax_types::annotation::AnnotationKind;

pub(super) fn annotation_schema(source: &str, node: &SyntaxNode) -> Result<Output> {
    let mut entries = Vec::new();
    for entry in rules(node).filter(|part| rule(part) == Some(Rule::AnnotationSchemaEntry)) {
        let entry = child(entry, Rule::AnnotationKeySchema)?;
        let name = child(entry, Rule::AnnotationPath)?;
        let value_type = child(entry, Rule::AnnotationValueType)?;
        let mut values = vec![annotation(
            source,
            child(value_type, Rule::AnnotationValue)?,
        )?];
        let mut end = values[0].span.end;
        if let Some(options) =
            rules(entry).find(|part| rule(part) == Some(Rule::AnnotationKeyOptions))
        {
            end = options.end;
            for item in rules(options).filter(|part| rule(part) == Some(Rule::AnnotationItem)) {
                values.push(annotation(source, item)?);
            }
        }
        entries.push(Output::branch(
            Kind::AnnotationValue,
            name.start,
            end,
            Some(spelling(source, name)?.into()),
            values,
        ));
    }
    Ok(branch(
        node,
        Kind::Annotation,
        Some(format!(
            "{}schema {}",
            public(node),
            spelling(source, child(node, Rule::AnnotationPath)?)?
        )),
        entries,
    ))
}

pub(super) fn annotation(source: &str, node: &SyntaxNode) -> Result<Output> {
    match rule(node) {
        Some(Rule::Annotation) => {
            let path_node = child(node, Rule::AnnotationPath)?;
            let path = spelling(source, path_node)?;
            // Check before nested declarations can discard their annotations.
            if AnnotationKind::classify(path.split('.')) == AnnotationKind::UnknownReserved {
                return Err(error(
                    node,
                    &format!("unknown reserved annotation `@{path}`"),
                ));
            }
            let mut values = Vec::new();
            let mut end = path_node.end;
            if let Some(block) =
                rules(node).find(|child| rule(child) == Some(Rule::AnnotationBlock))
            {
                end = block.end;
                for item in rules(block).filter(|child| rule(child) != Some(Rule::ClosingSemicolon))
                {
                    values.push(annotation(source, item)?);
                }
            }
            Ok(Output::branch(
                Kind::Annotation,
                node.start,
                end,
                Some(path.into()),
                values,
            ))
        }
        Some(Rule::AnnotationItem) => {
            let value = rules(node)
                .next()
                .ok_or_else(|| error(node, "empty annotation item"))?;
            if rule(value) == Some(Rule::AnnotationEntry) {
                annotation(source, value)
            } else {
                let value = annotation(source, value)?;
                Ok(Output::branch(
                    Kind::AnnotationValue,
                    node.start,
                    value.span.end,
                    Some("value".into()),
                    vec![value],
                ))
            }
        }
        Some(Rule::AnnotationEntry) => {
            let values = rules(node)
                .map(|child| annotation(source, child))
                .collect::<Result<Vec<_>>>()?;
            Ok(Output::branch(
                Kind::AnnotationValue,
                node.start,
                values.last().unwrap().span.end,
                Some("entry".into()),
                values,
            ))
        }
        Some(Rule::AnnotationValue | Rule::AnnotationKey) => annotation(
            source,
            rules(node)
                .next()
                .ok_or_else(|| error(node, "missing annotation value"))?,
        ),
        Some(Rule::AnnotationList | Rule::AnnotationObject) => Ok(branch(
            node,
            Kind::AnnotationValue,
            Some(
                if rule(node) == Some(Rule::AnnotationList) {
                    "list"
                } else {
                    "object"
                }
                .into(),
            ),
            rules(node)
                .filter(|child| rule(child) != Some(Rule::ClosingSemicolon))
                .map(|child| annotation(source, child))
                .collect::<Result<_>>()?,
        )),
        Some(Rule::AnnotationQualifiedName | Rule::Int | Rule::Float | Rule::StringLiteral) => {
            leaf(source, node, Kind::AnnotationValue)
        }
        _ => Err(error(node, "annotation conversion is not implemented yet")),
    }
}
