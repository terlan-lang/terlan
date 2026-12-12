use super::*;

fn child<'a>(node: &'a SyntaxNode, name: &str) -> Result<&'a SyntaxNode> {
    rules(node)
        .find(|child| rule(child) == Some(name))
        .ok_or_else(|| error(node, &format!("missing {name}")))
}
fn terminal(node: &SyntaxNode, name: &'static str) -> bool {
    node.children
        .iter()
        .any(|child| child.kind == NodeKind::Terminal(name))
}
fn public(node: &SyntaxNode) -> &'static str {
    if terminal(node, "pub") {
        "pub "
    } else {
        ""
    }
}

/// Converts a recognized module. Script dispatch is handled separately.
pub fn lower_module(source: &str, node: &SyntaxNode) -> Result<Output> {
    lower_module_with_mode(source, node, false)
}

/// Converts an interface summary using the same recognized source tree.
pub fn lower_interface_module(source: &str, node: &SyntaxNode) -> Result<Output> {
    lower_module_with_mode(source, node, true)
}

fn lower_module_with_mode(source: &str, node: &SyntaxNode, interface: bool) -> Result<Output> {
    let values = match rule(node) {
        Some("SyntaxSpec") => {
            let mut sequence = child(node, "SourceSequence")?;
            let mut values = Vec::new();
            loop {
                if rules(sequence).any(|part| rule(part) == Some("ScriptBody")) {
                    return Err(error(sequence, "module cannot contain a script body"));
                }
                if let Some(declaration) =
                    rules(sequence).find(|part| rule(part) == Some("Declaration"))
                {
                    let value = lower_declaration(source, declaration)?;
                    if !interface {
                        reject_source_export(declaration, &value)?;
                    }
                    values.push(value);
                }
                match rules(sequence).find(|part| rule(part) == Some("SourceSequence")) {
                    Some(next) => sequence = next,
                    None => break,
                }
            }
            values
        }
        _ => return Err(error(node, "expected complete source")),
    };
    let first = values
        .first()
        .ok_or_else(|| error(node, "missing module declaration"))?;
    if first.kind != Kind::ModuleDeclaration
        || values
            .iter()
            .skip(1)
            .any(|child| child.kind == Kind::ModuleDeclaration)
    {
        return Err(error(
            node,
            "expected exactly one leading module declaration",
        ));
    }
    Ok(Output::branch(
        Kind::Module,
        first.span.start,
        values.last().unwrap().span.end,
        None,
        values,
    ))
}

pub(super) fn reject_source_export(node: &SyntaxNode, value: &Output) -> Result<()> {
    if value.kind == Kind::ExportDeclaration {
        return Err(error(node, "source export declarations are not part of canonical Terlan; use declaration-site `pub`"));
    }
    Ok(())
}

/// Lowers a recognized declaration into the semantic syntax representation.
/// Preserves annotations and source spans; unsupported productions return an error.
pub fn lower_declaration(source: &str, node: &SyntaxNode) -> Result<Output> {
    match rule(node) {
        Some("Declaration") => {
            let core = child(node, "DeclarationCore")?;
            let mut value = lower_declaration(source, core)?;
            let mut annotations = rules(node)
                .filter(|child| rule(child) == Some("Annotation"))
                .map(|child| annotation(source, child))
                .collect::<Result<Vec<_>>>()?;
            if let Some(first) = annotations.first() {
                value.span.start = first.span.start;
            }
            annotations.append(&mut value.children);
            value.children = annotations;
            Ok(value)
        }
        Some("DeclarationCore") => {
            let inner = rules(node)
                .next()
                .ok_or_else(|| error(node, "empty declaration"))?;
            let mut value = lower_declaration(source, inner)?;
            value.span.end = node.end;
            Ok(value)
        }
        Some("ModuleDecl") => Ok(branch(
            node,
            Kind::ModuleDeclaration,
            Some(spelling(source, child(node, "ModulePath")?)?.into()),
            vec![],
        )),
        Some("ImportDecl") => Ok(branch(
            node,
            Kind::ImportDeclaration,
            Some(
                spelling(source, child(node, "ImportItem")?)?
                    .trim_end()
                    .into(),
            ),
            vec![],
        )),
        Some("InterfaceExportDecl") => {
            let items = rules(node)
                .filter(|item| rule(item) == Some("InterfaceExportItem"))
                .map(|item| {
                    Ok(branch(
                        item,
                        Kind::ExportItem,
                        Some(format!(
                            "{}/{}",
                            spelling(source, child(item, "InterfaceExportName")?)?,
                            spelling(source, child(item, "Int")?)?
                        )),
                        vec![],
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(branch(
                node,
                Kind::ExportDeclaration,
                terminal(node, "type").then(|| "type".into()),
                items,
            ))
        }
        Some("ConstantDecl") => Ok(branch(
            node,
            Kind::ConstantDeclaration,
            Some(format!(
                "{}{}",
                public(node),
                spelling(source, child(node, "ConstName")?)?
            )),
            vec![
                lower_type(source, child(node, "TypeExpr")?)?,
                lower_expression(source, child(node, "Expr")?)?,
            ],
        )),
        Some("FunctionDecl") => {
            if let Some(clauses) = rules(node).find(|part| rule(part) == Some("ClauseFunction")) {
                clause_function(source, node, clauses)
            } else {
                callable(source, node, child(node, "TypedFunction")?, None, false)
            }
        }
        Some("MethodDecl") => callable(
            source,
            node,
            child(node, "MethodFunction")?,
            Some(child(node, "Receiver")?),
            false,
        ),
        Some("TypeDecl" | "OpaqueTypeDecl" | "StructDecl" | "ConstructorDecl") => {
            data_declaration(source, node)
        }
        Some("TraitDecl" | "TraitImplDecl") => trait_declaration(source, node),
        Some("TraitImplMethod") => lower_declaration(
            source,
            rules(node)
                .next()
                .ok_or_else(|| error(node, "missing impl method"))?,
        ),
        Some("TemplateDecl") => {
            let values = rules(node)
                .filter(|part| rule(part) == Some("TemplateProp"))
                .map(|part| struct_field(source, part))
                .collect::<Result<_>>()?;
            Ok(branch(
                node,
                Kind::TemplateDeclaration,
                Some(format!(
                    "{} from {}",
                    spelling(source, child(node, "TypeName")?)?,
                    spelling(source, child(node, "StringLiteral")?)?
                )),
                values,
            ))
        }
        Some("ConstFunctionDecl") => callable(source, node, node, None, true),
        Some("AnnotationSchemaDecl") => annotation_schema(source, node),
        Some("ShapeDecl") => shape_declaration(source, node),
        Some("ConfigDecl") => leaf(source, node, Kind::ConfigDeclaration),
        Some("StaticDecl") => {
            let mut children = Vec::new();
            if let Some(annotation) = rules(node).find(|part| rule(part) == Some("TypeExpr")) {
                children.push(lower_type(source, annotation)?);
            }
            children.push(lower_expression(source, child(node, "AssignmentExpr")?)?);
            Ok(branch(
                node,
                Kind::RawMacro,
                Some("static".into()),
                children,
            ))
        }
        _ => Err(error(node, "declaration conversion is not implemented yet")),
    }
}

fn clause_function(source: &str, outer: &SyntaxNode, node: &SyntaxNode) -> Result<Output> {
    let mut clauses = Vec::new();
    for parts in node
        .children
        .split(|part| part.kind == NodeKind::Terminal(";"))
    {
        let name = parts
            .iter()
            .find(|part| rule(part) == Some("NameRef"))
            .ok_or_else(|| error(node, "missing clause name"))?;
        let mut children = Vec::new();
        if let Some(patterns) = parts.iter().find(|part| rule(part) == Some("PatternList")) {
            children = rules(patterns)
                .map(|pattern| lower_pattern(source, pattern))
                .collect::<Result<_>>()?;
        }
        let pattern_count = children.len();
        let guard = parts
            .iter()
            .any(|part| part.kind == NodeKind::Terminal("where"));
        let expressions = parts
            .iter()
            .filter(|part| rule(part) == Some("AssignmentExpr"))
            .collect::<Vec<_>>();
        if expressions.len() != 1 + usize::from(guard) {
            return Err(error(node, "invalid clause guard/body structure"));
        }
        for expression in expressions {
            children.push(lower_expression(source, expression)?);
        }
        clauses.push(Output::branch(
            Kind::Clause,
            name.start,
            children.last().unwrap().span.end,
            Some(format!(
                "{};patterns:{pattern_count};guard:{guard}",
                spelling(source, name)?
            )),
            children,
        ));
    }
    Ok(branch(
        outer,
        Kind::FunctionDeclaration,
        Some(format!("{}clauses", public(outer))),
        clauses,
    ))
}

fn callable(
    source: &str,
    outer: &SyntaxNode,
    node: &SyntaxNode,
    receiver: Option<&SyntaxNode>,
    constant: bool,
) -> Result<Output> {
    let name = spelling(source, child(node, "NameRef")?)?;
    let mut values = Vec::new();
    if let Some(receiver) = receiver {
        let name = child(receiver, "NameRef")?;
        let ty = lower_type(source, child(receiver, "ReceiverType")?)?;
        values.push(Output::branch(
            Kind::Receiver,
            name.start,
            ty.span.end,
            Some(format!(
                "{}{}",
                if terminal(receiver, "mut") {
                    "mut "
                } else {
                    ""
                },
                spelling(source, name)?
            )),
            vec![ty],
        ));
    }
    let mut generic_count = 0;
    let mut head_constraint_count = 0;
    let mut parameter_count = 0;
    let mut constraint_count = 0;
    let mut body = false;
    // The semantic ABI orders generic parameters, parameters, constraints,
    // return type and optional body in source order, after the receiver.
    for part in rules(node) {
        match rule(part) {
            Some("CallableTypeParams") => {
                let mut parameters = Vec::new();
                let mut constraints = Vec::new();
                for part in rules(part) {
                    if rule(part) == Some("TypeParams") {
                        for param in rules(part) {
                            parameters.push(type_parameter(source, param)?);
                        }
                    } else if rule(part) == Some("CallableHeadConstraints") {
                        constraints.push(leaf(source, part, Kind::Type)?);
                    } else if rule(part) == Some("AngleTypeParam") {
                        let name = child(part, "TypeName")?;
                        parameters.push(leaf(source, name, Kind::Type)?);
                        if rules(part).any(|child| rule(child) == Some("AngleTypeBounds")) {
                            constraints.push(leaf(source, part, Kind::Type)?);
                        }
                    } else {
                        parameters.push(type_parameter(source, part)?);
                    }
                }
                generic_count += parameters.len();
                head_constraint_count += constraints.len();
                values.extend(parameters);
                values.extend(constraints);
            }
            Some("ParamList") => {
                for param in rules(part) {
                    values.push(parameter(source, param)?);
                    parameter_count += 1;
                }
            }
            Some("ConstraintList") => {
                for constraint in rules(part) {
                    values.push(lower_type(source, constraint)?);
                    constraint_count += 1;
                }
            }
            Some("TypeExpr") => values.push(lower_type(source, part)?),
            Some("Expr") => {
                values.push(lower_expression(source, part)?);
                body = true;
            }
            Some(
                "NameRef" | "NamedCallableStart" | "FunctionBodyArrow" | "Receiver" | "Annotation",
            ) => {}
            _ => return Err(error(part, "unexpected callable child")),
        }
    }
    let text = if constant {
        format!("{}const {name};params:{parameter_count}", public(outer))
    } else {
        format!("{}{}{name};generics:{generic_count};head_constraints:{head_constraint_count};params:{parameter_count};constraints:{constraint_count};body:{body}", public(outer), if terminal(outer, "macro") { "macro " } else { "" })
    };
    Ok(branch(
        outer,
        if receiver.is_some() {
            Kind::MethodDeclaration
        } else {
            Kind::FunctionDeclaration
        },
        Some(text),
        values,
    ))
}

fn parameter(source: &str, node: &SyntaxNode) -> Result<Output> {
    if rule(node) == Some("Param") {
        return parameter(
            source,
            rules(node)
                .next()
                .ok_or_else(|| error(node, "missing parameter"))?,
        );
    }
    if matches!(rule(node), Some("PatternParam" | "AliasedPatternParam")) {
        let pattern = child(node, "StructuralParameterPattern")?;
        let mut values = vec![lower_pattern(source, pattern)?];
        if let Some(annotation) = rules(node).find(|part| rule(part) == Some("TypeExpr")) {
            values.push(lower_type(source, annotation)?);
        }
        if let Some(default) = rules(node).find(|part| rule(part) == Some("AssignmentExpr")) {
            values.push(lower_expression(source, default)?);
        }
        let name = if rule(node) == Some("AliasedPatternParam") {
            spelling(source, child(node, "LocalName")?)?
        } else {
            source
                .get(values[0].span.start..values[0].span.end)
                .ok_or_else(|| error(pattern, "invalid parameter pattern span"))?
        };
        return Ok(Output::branch(
            Kind::Parameter,
            node.start,
            values.last().unwrap().span.end,
            Some(name.into()),
            values,
        ));
    }
    if !matches!(rule(node), Some("FixedParam" | "VarargsParam")) {
        return Err(error(node, "unknown parameter form"));
    }
    let name = rules(node)
        .find(|child| matches!(rule(child), Some("NameRef" | "LocalName")))
        .ok_or_else(|| error(node, "missing parameter name"))?;
    let mut values = vec![lower_type(source, child(node, "TypeExpr")?)?];
    if let Some(default) = rules(node).find(|child| rule(child) == Some("AssignmentExpr")) {
        values.push(lower_expression(source, default)?);
    }
    let end = values.last().unwrap().span.end;
    Ok(Output::branch(
        Kind::Parameter,
        node.start,
        end,
        Some(format!(
            "{}{}{}",
            if rule(node) == Some("VarargsParam") {
                "..."
            } else {
                ""
            },
            if terminal(node, "mut") { "mut " } else { "" },
            spelling(source, name)?
        )),
        values,
    ))
}

fn type_parameter(source: &str, node: &SyntaxNode) -> Result<Output> {
    if rule(node) == Some("AngleTypeParam") {
        let bounds = rules(node)
            .filter(|part| rule(part) == Some("AngleTypeBounds"))
            .flat_map(rules)
            .map(|bound| lower_type(source, bound))
            .collect::<Result<_>>()?;
        return Ok(branch(
            node,
            Kind::Type,
            Some(spelling(source, node)?.into()),
            bounds,
        ));
    }

    let mut variance = None;
    let mut values = Vec::new();
    let mut end = node.start;
    for part in rules(node) {
        end = part.end;
        match rule(part) {
            Some("ConstTypeParam") => return leaf(source, part, Kind::Type),
            Some("Variance") => variance = Some(spelling(source, part)?.into()),
            Some("TypeVar") => {}
            Some("ImplicationConstraint") => values.push(evidence(source, part)?),
            Some("HigherKindArity") => {
                for slot in rules(part) {
                    let variance = rules(slot)
                        .find(|child| rule(child) == Some("Variance"))
                        .map(|child| spelling(source, child).map(str::to_owned))
                        .transpose()?;
                    values.push(branch(slot, Kind::Type, variance, vec![]));
                }
            }
            _ => {
                return Err(error(
                    part,
                    "type parameter evidence conversion is not implemented yet",
                ))
            }
        }
    }
    Ok(Output::branch(
        Kind::Type,
        node.start,
        end,
        variance,
        values,
    ))
}

fn annotation_schema(source: &str, node: &SyntaxNode) -> Result<Output> {
    let mut entries = Vec::new();
    for entry in rules(node).filter(|part| rule(part) == Some("AnnotationSchemaEntry")) {
        let entry = child(entry, "AnnotationKeySchema")?;
        let name = child(entry, "AnnotationPath")?;
        let value_type = child(entry, "AnnotationValueType")?;
        let mut values = vec![annotation(source, child(value_type, "AnnotationValue")?)?];
        let mut end = values[0].span.end;
        if let Some(options) = rules(entry).find(|part| rule(part) == Some("AnnotationKeyOptions"))
        {
            end = options.end;
            for item in rules(options).filter(|part| rule(part) == Some("AnnotationItem")) {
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
            spelling(source, child(node, "AnnotationPath")?)?
        )),
        entries,
    ))
}

fn shape_declaration(source: &str, node: &SyntaxNode) -> Result<Output> {
    let mut values = Vec::new();
    if let Some(parameters) = rules(node).find(|part| rule(part) == Some("PatternList")) {
        values = rules(parameters)
            .map(|part| lower_pattern(source, part))
            .collect::<Result<_>>()?;
    }
    let parameter_count = values.len();
    values.push(lower_pattern(source, child(node, "Pattern")?)?);
    let guard = rules(node).find(|part| rule(part) == Some("Expr"));
    if let Some(guard) = guard {
        values.push(lower_expression(source, guard)?);
    }
    Ok(branch(
        node,
        Kind::ShapeDeclaration,
        Some(format!(
            "{}{};params:{parameter_count};guard:{}",
            public(node),
            spelling(source, child(node, "TypeName")?)?,
            guard.is_some()
        )),
        values,
    ))
}

fn annotation(source: &str, node: &SyntaxNode) -> Result<Output> {
    match rule(node) {
        Some("Annotation") => {
            let path = child(node, "AnnotationPath")?;
            let mut values = Vec::new();
            let mut end = path.end;
            if let Some(block) = rules(node).find(|child| rule(child) == Some("AnnotationBlock")) {
                end = block.end;
                for item in rules(block).filter(|child| rule(child) != Some("ClosingSemicolon")) {
                    values.push(annotation(source, item)?);
                }
            }
            Ok(Output::branch(
                Kind::Annotation,
                node.start,
                end,
                Some(spelling(source, path)?.into()),
                values,
            ))
        }
        Some("AnnotationItem") => {
            let value = rules(node)
                .next()
                .ok_or_else(|| error(node, "empty annotation item"))?;
            if rule(value) == Some("AnnotationEntry") {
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
        Some("AnnotationEntry") => {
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
        Some("AnnotationValue" | "AnnotationKey") => annotation(
            source,
            rules(node)
                .next()
                .ok_or_else(|| error(node, "missing annotation value"))?,
        ),
        Some("AnnotationList" | "AnnotationObject") => Ok(branch(
            node,
            Kind::AnnotationValue,
            Some(
                if rule(node) == Some("AnnotationList") {
                    "list"
                } else {
                    "object"
                }
                .into(),
            ),
            rules(node)
                .filter(|child| rule(child) != Some("ClosingSemicolon"))
                .map(|child| annotation(source, child))
                .collect::<Result<_>>()?,
        )),
        Some("AnnotationQualifiedName" | "Int" | "Float" | "StringLiteral") => {
            leaf(source, node, Kind::AnnotationValue)
        }
        _ => Err(error(node, "annotation conversion is not implemented yet")),
    }
}

fn data_declaration(source: &str, node: &SyntaxNode) -> Result<Output> {
    let name = spelling(source, child(node, "TypeName")?)?;
    let mut values = Vec::new();
    let mut params = 0;
    let mut implements = 0;
    let mut includes = 0;
    let mut fields = 0;
    let mut clauses = 0;
    let mut arms = None;
    let mut representation = false;
    for part in rules(node) {
        match rule(part) {
            Some("TypeName") => {}
            Some("TypeParams") => {
                for param in rules(part) {
                    values.push(type_parameter(source, param)?);
                    params += 1;
                }
            }
            Some("ImplementsClause") => {
                for ty in rules(part) {
                    values.push(lower_type(source, ty)?);
                    implements += 1;
                }
            }
            Some("StructIncludes") => {
                for ty in rules(part) {
                    values.push(lower_type(source, ty)?);
                    includes += 1;
                }
            }
            Some("TypeExpr") => {
                values.push(lower_type(source, part)?);
                representation = true;
            }
            Some("StructBody") => {
                for field in rules(part) {
                    values.push(struct_field(source, field)?);
                    fields += 1;
                }
            }
            Some("ConstructorClause") => {
                let mut items = Vec::new();
                let mut count = 0;
                for item in rules(part) {
                    match rule(item) {
                        Some("ParamList") => {
                            for param in rules(item) {
                                items.push(parameter(source, param)?);
                                count += 1;
                            }
                        }
                        Some("TypeExpr") => items.push(lower_type(source, item)?),
                        Some("AssignmentExpr") => items.push(lower_expression(source, item)?),
                        Some("FunctionBodyArrow") => {}
                        _ => return Err(error(item, "unexpected constructor clause child")),
                    }
                }
                let end = items
                    .last()
                    .ok_or_else(|| error(part, "empty constructor clause"))?
                    .span
                    .end;
                values.push(Output::branch(
                    Kind::ConstructorClause,
                    part.start,
                    end,
                    Some(format!("params:{count}")),
                    items,
                ));
                clauses += 1;
            }
            Some("ValuedUnionBody") => {
                let mut count = 0;
                for item in rules(part) {
                    if rule(item) == Some("TypeExpr") {
                        values.push(lower_type(source, item)?);
                    } else {
                        let value = lower_expression(source, child(item, "ListElementExpr")?)?;
                        values.push(Output::branch(
                            Kind::ValuedUnionArm,
                            item.start,
                            value.span.end,
                            Some(spelling(source, child(item, "ConstName")?)?.into()),
                            vec![value],
                        ));
                        count += 1;
                    }
                }
                arms = Some(count);
            }
            _ => return Err(error(part, "unexpected data declaration child")),
        }
    }
    let (kind, text) = match rule(node) {
        Some("StructDecl") => (Kind::StructDeclaration, format!("{}{name};params:{params};includes:{includes};implements:{implements};fields:{fields}", public(node))),
        Some("ConstructorDecl") => (Kind::ConstructorDeclaration, format!("{}{name};params:{params};clauses:{clauses}", public(node))),
        Some("OpaqueTypeDecl") if implements == 0 => (Kind::TypeDeclaration, format!("{}opaque {name};params:{params};representation:{representation}", public(node))),
        Some("OpaqueTypeDecl") => return Err(error(node, "opaque implements metadata has no production ABI yet")),
        _ => (Kind::TypeDeclaration, if let Some(arms) = arms { format!("{}valued {name};params:{params};arms:{arms}", public(node)) }
            else { format!("{}{name};params:{params};implements:{implements};representation:{representation}", public(node)) }),
    };
    Ok(branch(node, kind, Some(text), values))
}

fn struct_field(source: &str, node: &SyntaxNode) -> Result<Output> {
    let name = spelling(source, child(node, "StructFieldName")?)?;
    let mut values = vec![lower_type(source, child(node, "TypeExpr")?)?];
    if let Some(value) = rules(node).find(|child| rule(child) == Some("AssignmentExpr")) {
        values.push(lower_expression(source, value)?);
    }
    Ok(Output::branch(
        Kind::StructField,
        node.start,
        values.last().unwrap().span.end,
        Some(name.into()),
        values,
    ))
}

fn evidence(source: &str, node: &SyntaxNode) -> Result<Output> {
    if let Some(shape) = rules(node).find(|part| rule(part) == Some("StructuralEvidenceShape")) {
        let mut fields = Vec::new();
        for field in rules(shape) {
            let name = child(field, "LocalName")?;
            let ty = lower_type(source, child(field, "TypeExpr")?)?;
            fields.push(Output::branch(
                Kind::TypeField,
                field.start,
                ty.span.end,
                Some(spelling(source, name)?.into()),
                vec![ty],
            ));
        }
        return Ok(branch(
            shape,
            Kind::TypeMap,
            Some("structural_evidence".into()),
            fields,
        ));
    }
    let parts = rules(node).collect::<Vec<_>>();
    let start = parts
        .first()
        .ok_or_else(|| error(node, "missing type evidence"))?
        .start;
    let end = parts.last().unwrap().end;
    let mut args = Vec::new();
    for part in parts.iter().filter(|part| rule(part) == Some("TypeArgs")) {
        for list in rules(part) {
            for ty in rules(list) {
                args.push(lower_type(source, ty)?);
            }
        }
    }
    Ok(Output::branch(
        Kind::Type,
        start,
        end,
        Some(source[start..end].into()),
        args,
    ))
}

fn trait_declaration(source: &str, node: &SyntaxNode) -> Result<Output> {
    let implementation = rule(node) == Some("TraitImplDecl");
    let mut values = Vec::new();
    let mut params = 0;
    let mut supers = 0;
    let mut body = false;
    for part in rules(node) {
        match rule(part) {
            Some("TypeName") => {}
            Some("TypeParams") => {
                for param in rules(part) {
                    values.push(type_parameter(source, param)?);
                    params += 1;
                }
            }
            Some("TraitRef") => {
                values.push(lower_type(source, part)?);
                supers += 1;
            }
            Some("TraitMember") => values.push(trait_member(
                source,
                rules(part)
                    .next()
                    .ok_or_else(|| error(part, "empty trait member"))?,
            )?),
            Some("TraitImplRef") => {
                let mut args = Vec::new();
                for arg in rules(part).filter(|arg| rule(arg) == Some("TraitImplArg")) {
                    if let Some(ty) = rules(arg).find(|ty| rule(ty) == Some("TypeExpr")) {
                        args.push(lower_type(source, ty)?);
                    } else {
                        args.push(branch(
                            arg,
                            Kind::Type,
                            Some(spelling(source, arg)?.into()),
                            vec![evidence(source, child(arg, "ImplicationConstraint")?)?],
                        ));
                    }
                }
                values.push(branch(
                    part,
                    Kind::Type,
                    Some(spelling(source, part)?.trim_end().into()),
                    args,
                ));
            }
            Some("TypeExpr") => {
                values.push(lower_type(source, part)?);
                body = true;
            }
            Some("TraitImplMember") => {
                let mut annotations = rules(part)
                    .filter(|part| rule(part) == Some("Annotation"))
                    .map(|part| annotation(source, part))
                    .collect::<Result<Vec<_>>>()?;
                let member = rules(part)
                    .find(|part| rule(part) != Some("Annotation"))
                    .ok_or_else(|| error(part, "empty impl member"))?;
                let mut value = if rule(member) == Some("TraitImplConst") {
                    trait_member(source, member)?
                } else {
                    lower_declaration(source, member)?
                };
                value.span.end = part.end;
                if let Some(first) = annotations.first() {
                    value.span.start = first.span.start;
                }
                annotations.append(&mut value.children);
                value.children = annotations;
                values.push(value);
            }
            _ => return Err(error(part, "unexpected trait declaration child")),
        }
    }
    let text = if implementation {
        format!(
            "{}{}impl;body:{body}",
            public(node),
            if terminal(node, "not") { "not " } else { "" }
        )
    } else {
        format!(
            "{}{};params:{params};supers:{supers}",
            public(node),
            spelling(source, child(node, "TypeName")?)?
        )
    };
    Ok(branch(
        node,
        if implementation {
            Kind::TraitImplementationDeclaration
        } else {
            Kind::TraitDeclaration
        },
        Some(text),
        values,
    ))
}

fn trait_member(source: &str, node: &SyntaxNode) -> Result<Output> {
    if matches!(rule(node), Some("TraitConstDecl" | "TraitImplConst")) {
        let mut values = Vec::new();
        for part in rules(node) {
            match rule(part) {
                Some("TypeExpr") => values.push(lower_type(source, part)?),
                Some("Expr") => values.push(lower_expression(source, part)?),
                Some("ConstName") => {}
                _ => return Err(error(part, "unexpected trait constant child")),
            }
        }
        let end = if rule(node) == Some("TraitImplConst") {
            node.end
        } else {
            values.last().unwrap().span.end
        };
        return Ok(Output::branch(
            Kind::ConstantDeclaration,
            node.start,
            end,
            Some(spelling(source, child(node, "ConstName")?)?.into()),
            values,
        ));
    }
    let receiver = rules(node).find(|part| rule(part) == Some("Receiver"));
    let mut value = callable(source, node, node, receiver, false)?;
    let mut annotations = rules(node)
        .filter(|part| rule(part) == Some("Annotation"))
        .map(|part| annotation(source, part))
        .collect::<Result<Vec<_>>>()?;
    let text = value.text.take().unwrap();
    let (name, counts) = text
        .split_once(';')
        .ok_or_else(|| error(node, "missing callable metadata"))?;
    value.text = Some(format!(
        "{name};{}annotations:{};{counts}",
        if receiver.is_some() {
            "receiver:true;"
        } else {
            ""
        },
        annotations.len()
    ));
    value.kind = Kind::FunctionDeclaration;
    value.span.start = receiver.map_or(child(node, "NameRef")?.start, |receiver| receiver.start);
    value.span.end = value.children.last().unwrap().span.end;
    annotations.append(&mut value.children);
    value.children = annotations;
    Ok(value)
}
