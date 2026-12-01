//! Class instances and queried class values share the interface binding contract.
use oxc_ast::{ast::*, Comment};

use super::declarations::*;
use super::types::{parse_optional_type_annotation, parse_type, property_key_name, unsupported};
use crate::commands::bind::ts_type_mapping::TsTypeRef;

pub(super) fn heritage(
    expression: &Expression<'_>,
    arguments: Option<&TSTypeParameterInstantiation<'_>>,
) -> Result<super::super::ts_type_mapping::TsTypeRef, TsParseError> {
    let name = match expression {
        Expression::Identifier(id) => id.name.to_string(),
        Expression::StaticMemberExpression(member) => {
            let TsTypeRef::Named(parent) = heritage(&member.object, None)? else {
                unreachable!()
            };
            format!("{parent}.{}", member.property.name)
        }
        _ => {
            return Err(unsupported(
                "ts_bindgen.unsupported_heritage",
                "base type must be a named declaration",
            ))
        }
    };
    match arguments {
        Some(arguments) => Ok(TsTypeRef::Generic {
            name,
            args: arguments
                .params
                .iter()
                .map(parse_type)
                .collect::<Result<_, _>>()?,
        }),
        None => Ok(TsTypeRef::Named(name)),
    }
}

pub(super) fn parse_class(
    source: &str,
    comments: &[Comment],
    namespace: &str,
    class: &Class<'_>,
) -> Result<Vec<TsDeclaration>, TsParseError> {
    let Some(id) = &class.id else {
        return Err(unsupported(
            "ts_bindgen.unnamed_class",
            "binding classes require a public name",
        ));
    };
    let mut members = Vec::new();
    for element in &class.body.body {
        let label = match element {
            ClassElement::PropertyDefinition(value) => property_key_name(&value.key).ok(),
            ClassElement::MethodDefinition(value) => property_key_name(&value.key).ok(),
            _ => None,
        }
        .unwrap_or_else(|| "class_member".into());
        let parsed = match element {
            ClassElement::PropertyDefinition(property)
                if !property.r#static
                    && matches!(property.accessibility, None | Some(TSAccessibility::Public)) =>
            {
                // ECMAScript #private fields have no externally accessible key.
                if matches!(property.key, PropertyKey::PrivateIdentifier(_)) {
                    continue;
                }
                parse_property(source, comments, property)
            }
            ClassElement::MethodDefinition(method)
                if !method.r#static
                    && matches!(method.accessibility, None | Some(TSAccessibility::Public))
                    && method.kind != MethodDefinitionKind::Constructor =>
            {
                if matches!(method.key, PropertyKey::PrivateIdentifier(_)) {
                    continue;
                }
                parse_method(source, comments, method)
            }
            ClassElement::TSIndexSignature(index) if !index.r#static => {
                super::members::index_signature(source, comments, index)
            }
            ClassElement::TSIndexSignature(_) => Err(unsupported(
                "ts_bindgen.unsupported_class_static_or_constructor",
                "static class index signatures need constructor-side bindings",
            )),
            ClassElement::AccessorProperty(value)
                if matches!(value.accessibility, None | Some(TSAccessibility::Public)) =>
            {
                Err(unsupported(
                    "ts_bindgen.unsupported_class_accessor",
                    "class auto-accessor bindings are not emitted",
                ))
            }
            ClassElement::MethodDefinition(value)
                if matches!(value.accessibility, None | Some(TSAccessibility::Public)) =>
            {
                Err(unsupported(
                    "ts_bindgen.unsupported_class_static_or_constructor",
                    "class constructors and static methods need constructor-side bindings",
                ))
            }
            ClassElement::PropertyDefinition(value)
                if value.r#static
                    && matches!(value.accessibility, None | Some(TSAccessibility::Public)) =>
            {
                Err(unsupported(
                    "ts_bindgen.unsupported_class_static_or_constructor",
                    "static fields need constructor-side bindings",
                ))
            }
            _ => continue,
        };
        members.push(parsed.unwrap_or_else(|error: TsParseError| {
            TsInterfaceMember::Unsupported(TsUnsupportedMember {
                source: label,
                optional_property: false,
                reason: error.reason,
                detail: error.message,
            })
        }));
    }
    let mut parents = Vec::new();
    if let Some(parent) = &class.super_class {
        add_parent(
            parent,
            class.super_type_arguments.as_deref(),
            &mut parents,
            &mut members,
        );
    }
    Ok(vec![TsDeclaration::Interface(Box::new(
        TsInterfaceDeclaration {
            parents,
            plain_record: false,
            implicit_index_signatures: false,
            structural_record: false,
            partial_projection: None,
            constructor_object_bounds: Vec::new(),
            type_constraints: super::declarations::type_parameter_constraints(
                class.type_parameters.as_deref(),
            ),
            raw_record_constructor: false,
            alias: None,
            namespace: namespace.into(),
            name: id.name.to_string(),
            doc: leading_jsdoc(source, comments, class.span),
            type_params: parse_type_parameter_names(class.type_parameters.as_deref()),
            type_defaults: super::declarations::parse_type_parameter_defaults(
                class.type_parameters.as_deref(),
            ),
            members,
        },
    ))])
}

pub(super) fn class_value_members(
    source: &str,
    comments: &[Comment],
    class: &Class<'_>,
    name: &str,
) -> Vec<TsInterfaceMember> {
    let mut members = Vec::new();
    let mut declared_constructor = false;
    for element in &class.body.body {
        let (key, result) = match element {
            ClassElement::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                declared_constructor = true;
                if class.r#abstract || !public_member(&method.key, method.accessibility) {
                    continue;
                }
                let doc = leading_jsdoc(source, comments, method.span);
                (
                    &method.key,
                    class_constructor(class, name, Some(method), doc),
                )
            }
            ClassElement::MethodDefinition(method)
                if method.r#static && public_member(&method.key, method.accessibility) =>
            {
                (&method.key, parse_method(source, comments, method))
            }
            ClassElement::PropertyDefinition(property)
                if property.r#static && public_member(&property.key, property.accessibility) =>
            {
                (&property.key, parse_property(source, comments, property))
            }
            _ => continue,
        };
        members.push(result.unwrap_or_else(|error| {
            TsInterfaceMember::Unsupported(TsUnsupportedMember {
                source: property_key_name(key).unwrap_or_else(|_| "class_member".into()),
                optional_property: false,
                reason: error.reason,
                detail: error.message,
            })
        }));
    }
    if !class.r#abstract && !declared_constructor && class.super_class.is_none() {
        if let Ok(constructor) = class_constructor(class, name, None, None) {
            members.push(constructor);
        }
    }
    members
}

fn public_member(key: &PropertyKey<'_>, accessibility: Option<TSAccessibility>) -> bool {
    matches!(accessibility, None | Some(TSAccessibility::Public))
        && !matches!(key, PropertyKey::PrivateIdentifier(_))
}

fn parse_property(
    source: &str,
    comments: &[Comment],
    property: &PropertyDefinition<'_>,
) -> Result<TsInterfaceMember, TsParseError> {
    Ok(TsInterfaceMember::Property(TsPropertyDeclaration {
        name: property_key_name(&property.key)?,
        computed_key: None,
        doc: leading_jsdoc(source, comments, property.span),
        readonly: property.readonly,
        optional: property.optional,
        ty: parse_optional_type_annotation(property.type_annotation.as_deref())?,
    }))
}

fn parse_method(
    source: &str,
    comments: &[Comment],
    method: &MethodDefinition<'_>,
) -> Result<TsInterfaceMember, TsParseError> {
    let name = property_key_name(&method.key)?;
    let doc = leading_jsdoc(source, comments, method.span);
    let return_type = parse_optional_type_annotation(method.value.return_type.as_deref())?;
    match method.kind {
        MethodDefinitionKind::Get => Ok(TsInterfaceMember::Property(TsPropertyDeclaration {
            name,
            computed_key: None,
            doc,
            readonly: true,
            optional: method.optional,
            ty: return_type,
        })),
        MethodDefinitionKind::Set => Err(unsupported(
            "ts_bindgen.unsupported_property_setter",
            "standalone class setters are not emitted",
        )),
        _ => {
            let parameters = method.value.type_parameters.as_deref();
            Ok(TsInterfaceMember::Method(TsMethodDeclaration {
                name,
                doc,
                call_kind: TsCallKind::Method,
                explicit_this: method.value.this_param.is_some(),
                const_type_params: parse_const_type_parameter_names(parameters),
                fixed_key: None,
                fixed_key_prefix: Vec::new(),
                partial: false,
                optional: method.optional,
                type_params: parse_type_parameter_names(parameters),
                type_defaults: parse_type_parameter_defaults(parameters),
                type_constraints: super::members::callable_type_constraints(parameters)?,
                params: super::members::callable_parameters(&method.value.params)?,
                return_type,
            }))
        }
    }
}

fn class_constructor(
    class: &Class<'_>,
    name: &str,
    method: Option<&MethodDefinition<'_>>,
    doc: Option<String>,
) -> Result<TsInterfaceMember, TsParseError> {
    let parameters = class.type_parameters.as_deref();
    let type_params = parse_type_parameter_names(parameters);
    let return_type = if type_params.is_empty() {
        TsTypeRef::Named(name.into())
    } else {
        TsTypeRef::Generic {
            name: name.into(),
            args: type_params.iter().cloned().map(TsTypeRef::Named).collect(),
        }
    };
    Ok(TsInterfaceMember::Method(TsMethodDeclaration {
        name: "construct_signature".into(),
        doc,
        call_kind: TsCallKind::Construct,
        explicit_this: false,
        const_type_params: parse_const_type_parameter_names(parameters),
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        partial: false,
        optional: false,
        type_params,
        type_defaults: parse_type_parameter_defaults(parameters),
        type_constraints: super::members::callable_type_constraints(parameters)?,
        params: method
            .map(|method| super::members::callable_parameters(&method.value.params))
            .transpose()?
            .unwrap_or_default(),
        return_type,
    }))
}

pub(super) fn add_parent(
    expression: &Expression<'_>,
    arguments: Option<&TSTypeParameterInstantiation<'_>>,
    parents: &mut Vec<super::super::ts_type_mapping::TsTypeRef>,
    members: &mut Vec<TsInterfaceMember>,
) {
    match heritage(expression, arguments) {
        Ok(parent) => parents.push(parent),
        Err(error) => members.push(TsInterfaceMember::Unsupported(TsUnsupportedMember {
            source: "extends".into(),
            optional_property: false,
            reason: "ts_bindgen.unsupported_heritage",
            detail: format!("{}: {}", error.reason, error.message),
        })),
    }
}
