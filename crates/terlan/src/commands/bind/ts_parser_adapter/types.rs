use std::collections::BTreeSet;

use oxc_ast::{
    ast::{
        BindingPattern, FormalParameter, FormalParameters, PropertyKey, TSConstructorType,
        TSImportType, TSImportTypeQualifier, TSMappedType, TSMappedTypeModifierOperator,
        TSMethodSignatureKind, TSSignature, TSTemplateLiteralType, TSTupleElement, TSTupleType,
        TSType, TSTypeAnnotation, TSTypeOperatorOperator, TSTypePredicate, TSTypePredicateName,
    },
    Comment,
};

use super::super::ts_type_mapping::{
    TsConditionalType, TsConstructorType, TsMappedOptionality, TsPrimitiveType, TsRecordField,
    TsTupleElement, TsTypeRef,
};
use super::declarations::{TsParameterDeclaration, TsParseError};

#[path = "types/literal_types.rs"]
mod literal_types;
use literal_types::{parse_literal_type, type_name};
pub(super) use literal_types::{property_key_name, unsupported};

pub(super) fn unique_symbol(ty: &TSType<'_>) -> bool {
    matches!(ty, TSType::TSTypeOperatorType(operator)
        if operator.operator == TSTypeOperatorOperator::Unique
            && matches!(operator.type_annotation, TSType::TSSymbolKeyword(_)))
}

/// Only records requiring an inaccessible runtime symbol can act as opaque handles.
pub(super) fn symbol_record_keys(ty: &TSType<'_>) -> Option<Vec<String>> {
    let arms = match ty {
        TSType::TSUnionType(union) => union.types.as_slice(),
        _ => std::slice::from_ref(ty),
    };
    let mut keys = BTreeSet::new();
    for arm in arms {
        let TSType::TSTypeLiteral(record) = arm else {
            return None;
        };
        let mut required = false;
        let mut members = BTreeSet::new();
        for field in &record.members {
            let TSSignature::TSPropertySignature(field) = field else {
                return None;
            };
            let PropertyKey::Identifier(key) = &field.key else {
                return None;
            };
            if !field.computed || !field.readonly || !members.insert(key.name.to_string()) {
                return None;
            }
            parse_type(&field.type_annotation.as_ref()?.type_annotation).ok()?;
            required |= !field.optional;
        }
        if !required {
            return None;
        }
        keys.extend(members);
    }
    Some(keys.into_iter().collect())
}

/// Normalizes one raw TypeScript JSDoc comment body.
///
/// Inputs:
/// - `source`: original `.d.ts` source text.
/// - `comment`: Oxc comment known to be a JSDoc comment.
///
/// Output:
/// - Cleaned doc text without `/**`, leading `*`, or closing `*/`.
/// - `None` when normalization removes all content.
///
/// Transformation:
/// - Slices the comment through Oxc spans and converts TypeScript JSDoc into a
///   language-neutral body that the Terlan generator can re-wrap.
pub(super) fn normalize_jsdoc(source: &str, comment: Comment) -> Option<String> {
    let span = comment.content_span();
    let body = source
        .get(span.start as usize..span.end as usize)?
        .strip_prefix('*')?;
    let mut lines = body.lines();
    let first = lines.next()?.trim_start();
    let rest = lines.collect::<Vec<_>>();
    let indentation = rest
        .iter()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('*'))
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut normalized = std::iter::once(first)
        .chain(rest.into_iter().map(|line| {
            let trimmed = line.trim_start();
            if let Some(text) = trimmed.strip_prefix('*') {
                text.strip_prefix([' ', '\t']).unwrap_or(text)
            } else if trimmed.is_empty() {
                ""
            } else {
                &line[indentation..]
            }
        }))
        .collect::<Vec<_>>();
    let start = normalized.iter().position(|line| !line.trim().is_empty())?;
    let end = normalized
        .iter()
        .rposition(|line| !line.trim().is_empty())?;
    if end == normalized.len() - 1 {
        normalized[end] = normalized[end].trim_end();
    }
    Some(normalized[start..=end].join("\n"))
}

/// Builds a source label for an interface member.
///
/// Inputs:
/// - `member`: Oxc interface member signature.
///
/// Output:
/// - Best-effort source member label.
///
/// Transformation:
/// - Reads static property or method keys when available and otherwise falls
///   back to `member` so unsupported skip rows remain deterministic.
pub(super) fn interface_member_source(member: &TSSignature<'_>) -> String {
    match member {
        TSSignature::TSPropertySignature(property) => {
            property_key_name(&property.key).unwrap_or_else(|_| "property".to_string())
        }
        TSSignature::TSMethodSignature(method) => {
            property_key_name(&method.key).unwrap_or_else(|_| "method".to_string())
        }
        TSSignature::TSIndexSignature(_) => "index_signature".to_string(),
        TSSignature::TSCallSignatureDeclaration(_) => "call_signature".to_string(),
        TSSignature::TSConstructSignatureDeclaration(_) => "construct_signature".to_string(),
    }
}

/// Converts one Oxc TypeScript signature parameter.
///
/// Inputs:
/// - `parameter`: Oxc formal parameter from a method signature.
///
/// Output:
/// - `Ok(TsParameterDeclaration)` for simple identifier parameters.
/// - `Err(TsParseError)` for destructuring or missing type annotations.
///
/// Transformation:
/// - Preserves parameter names and optionality for later wrapper generation.
pub(super) fn parse_parameter(
    parameter: &FormalParameter<'_>,
) -> Result<TsParameterDeclaration, TsParseError> {
    let name = match &parameter.pattern {
        BindingPattern::BindingIdentifier(binding) => binding.name.to_string(),
        BindingPattern::ObjectPattern(_)
        | BindingPattern::ArrayPattern(_)
        | BindingPattern::AssignmentPattern(_) => {
            return Err(unsupported(
                "ts_bindgen.unsupported_parameter_pattern",
                "only identifier parameters are supported",
            ));
        }
    };

    Ok(TsParameterDeclaration {
        name,
        optional: parameter.optional,
        rest: false,
        ty: parse_optional_type_annotation(parameter.type_annotation.as_deref())?,
    })
}

/// Converts an optional Oxc type annotation.
///
/// Inputs:
/// - `annotation`: optional Oxc TypeScript annotation.
///
/// Output:
/// - `Ok(TsTypeRef)` for supported annotations.
/// - `Err(TsParseError)` when the annotation is missing.
///
/// Transformation:
/// - Treats missing declarations as unsupported instead of broadening them to
///   `Any`, keeping generated bindings explicit.
pub(super) fn parse_optional_type_annotation(
    annotation: Option<&TSTypeAnnotation<'_>>,
) -> Result<TsTypeRef, TsParseError> {
    annotation
        .map(|annotation| parse_type(&annotation.type_annotation))
        .unwrap_or_else(|| {
            Err(unsupported(
                "ts_bindgen.missing_type_annotation",
                "generated bindings require explicit TypeScript annotations",
            ))
        })
}

/// Converts an Oxc TypeScript type into the neutral type mapper model.
///
/// Inputs:
/// - `ty`: Oxc TypeScript type node.
///
/// Output:
/// - `Ok(TsTypeRef)` for the supported first DOM slice.
/// - `Err(TsParseError)` for unsupported shapes.
///
/// Transformation:
/// - Reuses the existing neutral `TsTypeRef` vocabulary so parsing and Terlan
///   type mapping share one generator-owned contract.
pub(super) fn parse_type(ty: &TSType<'_>) -> Result<TsTypeRef, TsParseError> {
    match ty {
        TSType::TSStringKeyword(_) => Ok(TsTypeRef::Primitive(TsPrimitiveType::String)),
        TSType::TSNumberKeyword(_) => Ok(TsTypeRef::Primitive(TsPrimitiveType::Number)),
        TSType::TSBooleanKeyword(_) => Ok(TsTypeRef::Primitive(TsPrimitiveType::Boolean)),
        TSType::TSVoidKeyword(_) => Ok(TsTypeRef::Primitive(TsPrimitiveType::Void)),
        TSType::TSNullKeyword(_) => Ok(TsTypeRef::Null),
        TSType::TSUndefinedKeyword(_) => Ok(TsTypeRef::Undefined),
        TSType::TSNeverKeyword(_) => Ok(TsTypeRef::Never),
        TSType::TSAnyKeyword(_) => Ok(TsTypeRef::Any),
        TSType::TSUnknownKeyword(_) => Ok(TsTypeRef::Unknown),
        TSType::TSObjectKeyword(_) => Ok(TsTypeRef::Object),
        TSType::TSThisType(_) => Ok(TsTypeRef::Named("$this".into())),
        TSType::TSFunctionType(function) => {
            if function.type_parameters.is_none() && function.this_param.is_none() {
                if let TSType::TSTypePredicate(predicate) = &function.return_type.type_annotation {
                    return parse_predicate_callback(&function.params, predicate, false);
                }
            }
            if function.type_parameters.is_some()
                || (function.params.rest.is_some()
                    && (function.this_param.is_none() || !function.params.items.is_empty()))
            {
                return Err(unsupported(
                    "ts_bindgen.unsupported_callback_parameters",
                    "generic, variadic, and receiver callbacks require an explicit adapter",
                ));
            }
            let params = function
                .params
                .items
                .iter()
                .map(parse_parameter)
                .collect::<Result<Vec<_>, _>>()?;
            let return_type = Box::new(parse_type(&function.return_type.type_annotation)?);
            if let Some(receiver) = &function.this_param {
                if params.iter().any(|param| param.optional) {
                    return Err(unsupported(
                        "ts_bindgen.unsupported_callback_parameters",
                        "generic, variadic, and receiver callbacks require an explicit adapter",
                    ));
                }
                return Ok(TsTypeRef::ReceiverCallback {
                    receiver: Box::new(parse_optional_type_annotation(
                        receiver.type_annotation.as_deref(),
                    )?),
                    params: params.into_iter().map(|param| param.ty).collect(),
                    rest: function
                        .params
                        .rest
                        .as_ref()
                        .map(|rest| {
                            parse_optional_type_annotation(rest.type_annotation.as_deref())
                                .map(Box::new)
                        })
                        .transpose()?,
                    return_type,
                });
            }
            if params.iter().any(|param| param.optional) {
                Ok(TsTypeRef::RestCallback {
                    rest: Box::new(TsTypeRef::Tuple(tuple_parameters(params))),
                    return_type,
                    bivariant: false,
                })
            } else {
                Ok(TsTypeRef::Callback {
                    params: params.into_iter().map(|param| param.ty).collect(),
                    return_type,
                })
            }
        }
        TSType::TSArrayType(array) => {
            Ok(TsTypeRef::Array(Box::new(parse_type(&array.element_type)?)))
        }
        TSType::TSTupleType(tuple) => Ok(TsTypeRef::Tuple(parse_tuple_elements(tuple, false)?)),
        TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Keyof =>
        {
            Ok(TsTypeRef::KeyOf(Box::new(parse_type(
                &operator.type_annotation,
            )?)))
        }
        TSType::TSIntersectionType(intersection) => Ok(TsTypeRef::Intersection(
            intersection
                .types
                .iter()
                .map(parse_intersection_part)
                .collect::<Result<_, _>>()?,
        )),
        TSType::TSIndexedAccessType(indexed) => {
            let index = parse_type(&indexed.index_type)?;
            let record = match &index {
                TsTypeRef::StringLiteral(key) => indexed_method_record(&indexed.object_type, key)?,
                _ => None,
            };
            Ok(TsTypeRef::Indexed {
                object: Box::new(match record {
                    Some(record) => record,
                    None => parse_type(&indexed.object_type)?,
                }),
                index: Box::new(index),
            })
        }
        TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Readonly =>
        {
            match &operator.type_annotation {
                TSType::TSArrayType(array) => Ok(TsTypeRef::ReadonlyArray(Box::new(parse_type(
                    &array.element_type,
                )?))),
                TSType::TSTupleType(tuple) => Ok(TsTypeRef::ReadonlyTuple(parse_tuple_elements(
                    tuple, false,
                )?)),
                _ => Err(unsupported(
                    "ts_bindgen.unsupported_type",
                    "TypeScript type shape is outside the first DOM binding slice",
                )),
            }
        }
        TSType::TSUnionType(union) => {
            let items = union
                .types
                .iter()
                .map(parse_type_argument)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(TsTypeRef::Union(items))
        }
        TSType::TSLiteralType(literal) => parse_literal_type(&literal.literal),
        TSType::TSImportType(import) => parse_import_type(import),
        TSType::TSTypeReference(reference) => parse_type_reference(reference),
        TSType::TSParenthesizedType(parenthesized) => parse_type(&parenthesized.type_annotation),
        TSType::TSTypeLiteral(_) => parse_type_literal(ty, false, false),
        TSType::TSMappedType(mapped) => parse_mapped_type(mapped),
        TSType::TSTemplateLiteralType(template) => parse_template_literal(template, false),
        TSType::TSConditionalType(conditional) => {
            Ok(TsTypeRef::Conditional(Box::new(TsConditionalType {
                check: parse_type_operand(&conditional.check_type),
                constraint: parse_conditional_constraint(&conditional.extends_type),
                then_type: parse_type_operand(&conditional.true_type),
                else_type: parse_type_operand(&conditional.false_type),
                distribute_over: None,
            })))
        }
        TSType::TSTypeQuery(query) if query.type_arguments.is_some() => {
            let path = query
                .expr_name
                .as_ts_type_name()
                .map(type_name)
                .transpose()?;
            let Some(path) = path.as_deref() else {
                return Err(unsupported(
                    "ts_bindgen.unsupported_type_query",
                    "instantiation queries need an annotated local value",
                ));
            };
            let (receiver, member) = match path.split_once('.') {
                Some((receiver, member)) => (receiver, Some(member)),
                None => (path, None),
            };
            if member.is_some_and(|member| member.contains('.')) {
                return Err(unsupported(
                    "ts_bindgen.unsupported_type_query",
                    "nested receiver paths are unsupported",
                ));
            }
            let args = query
                .type_arguments
                .as_ref()
                .unwrap()
                .params
                .iter()
                .map(parse_type_argument)
                .collect::<Result<_, _>>()?;
            Ok(TsTypeRef::MethodQuery {
                receiver: Box::new(TsTypeRef::Named(receiver.into())),
                member: member.map(str::to_owned),
                args,
            })
        }
        TSType::TSBigIntKeyword(_) => Ok(TsTypeRef::Primitive(TsPrimitiveType::BigInt)),
        TSType::TSSymbolKeyword(_) => Ok(TsTypeRef::Named("std.js.Symbol".into())),
        TSType::TSTypeQuery(query) => query
            .expr_name
            .as_ts_type_name()
            .ok_or_else(|| {
                unsupported(
                    "ts_bindgen.unsupported_type_query",
                    "module value queries require a checked value binding",
                )
            })
            .and_then(type_name)
            .map(TsTypeRef::ValueQuery),
        TSType::TSIntrinsicKeyword(_)
        | TSType::TSConstructorType(_)
        | TSType::TSInferType(_)
        | TSType::TSNamedTupleMember(_)
        | TSType::TSTypeOperatorType(_)
        | TSType::TSTypePredicate(_)
        | TSType::JSDocNullableType(_)
        | TSType::JSDocNonNullableType(_)
        | TSType::JSDocUnknownType(_) => Err(unsupported(
            "ts_bindgen.unsupported_type",
            "TypeScript type shape is outside the first DOM binding slice",
        )),
    }
}

fn parse_import_type(import: &TSImportType<'_>) -> Result<TsTypeRef, TsParseError> {
    fn qualifier_name(qualifier: &TSImportTypeQualifier<'_>) -> String {
        match qualifier {
            TSImportTypeQualifier::Identifier(name) => name.name.to_string(),
            TSImportTypeQualifier::QualifiedName(name) => {
                format!("{}.{}", qualifier_name(&name.left), name.right.name)
            }
        }
    }

    let Some(qualifier) = import
        .qualifier
        .as_ref()
        .filter(|_| import.options.is_none() && !import.source.lone_surrogates)
    else {
        return Err(unsupported(
            "ts_bindgen.unsupported_import_type",
            "inline type imports require an exported name and a module path without attributes",
        ));
    };
    let args = import
        .type_arguments
        .iter()
        .flat_map(|arguments| &arguments.params)
        .map(parse_type_argument)
        .collect::<Result<_, _>>()?;
    Ok(TsTypeRef::ImportType {
        specifier: import.source.value.to_string(),
        name: qualifier_name(qualifier),
        args,
    })
}

/// Retains the callable type in a one-member method projection without treating
/// method-bearing records as constructible JavaScript dictionaries.
fn indexed_method_record(
    object: &TSType<'_>,
    key: &str,
) -> Result<Option<TsTypeRef>, TsParseError> {
    if let TSType::TSParenthesizedType(object) = object {
        return indexed_method_record(&object.type_annotation, key);
    }
    let TSType::TSTypeLiteral(object) = object else {
        return Ok(None);
    };
    let [TSSignature::TSMethodSignature(method)] = object.members.as_slice() else {
        return Ok(None);
    };
    if method.kind != TSMethodSignatureKind::Method
        || method.computed
        || method.type_parameters.is_some()
        || method.this_param.is_some()
        || method.optional
        || property_key_name(&method.key)? != key
    {
        return Ok(None);
    }
    let return_type = Box::new(parse_optional_type_annotation(
        method.return_type.as_deref(),
    )?);
    let parameters = super::members::callable_parameters(&method.params)?;
    let callback = match parameters.as_slice() {
        [parameter] if parameter.rest => TsTypeRef::RestCallback {
            rest: Box::new(parameter.ty.clone()),
            return_type,
            bivariant: true,
        },
        parameters if parameters.iter().any(|parameter| parameter.rest) => return Ok(None),
        _ => TsTypeRef::MethodCallback {
            params: parameters
                .into_iter()
                .map(|parameter| {
                    if parameter.optional {
                        TsTypeRef::Union(vec![parameter.ty, TsTypeRef::Undefined])
                    } else {
                        parameter.ty
                    }
                })
                .collect(),
            return_type,
        },
    };
    Ok(Some(TsTypeRef::Record(vec![TsRecordField {
        private_symbol: false,
        name: key.into(),
        optional: false,
        readonly: false,
        ty: callback,
    }])))
}

/// Recognizes a named primitive intersection carrying only readonly symbol markers.
pub(super) fn parse_branded_primitive(ty: &TSType<'_>, name: &str) -> Option<TsTypeRef> {
    if let TSType::TSParenthesizedType(parenthesized) = ty {
        return parse_branded_primitive(&parenthesized.type_annotation, name);
    }
    let TSType::TSIntersectionType(intersection) = ty else {
        return None;
    };
    let [left, right] = intersection.types.as_slice() else {
        return None;
    };
    let primitive = |ty: &TSType<'_>| match ty {
        TSType::TSStringKeyword(_) => Some(TsPrimitiveType::String),
        TSType::TSNumberKeyword(_) => Some(TsPrimitiveType::Number),
        TSType::TSBooleanKeyword(_) => Some(TsPrimitiveType::Boolean),
        _ => None,
    };
    let (primitive, marker) = if let Some(base) = primitive(left) {
        (base, right)
    } else {
        (primitive(right)?, left)
    };
    let TSType::TSTypeLiteral(marker) = marker else {
        return None;
    };
    if marker.members.is_empty()
        || !marker.members.iter().all(|member| {
            let TSSignature::TSPropertySignature(property) = member else {
                return false;
            };
            property.readonly
                && !property.optional
                && !property.computed
                && property_key_name(&property.key).is_ok()
                && matches!(property.type_annotation.as_ref().map(|ty| &ty.type_annotation),
                Some(TSType::TSTypeOperatorType(operator))
                    if operator.operator == TSTypeOperatorOperator::Unique
                        && matches!(operator.type_annotation, TSType::TSSymbolKeyword(_)))
        })
    {
        return None;
    }
    Some(TsTypeRef::BrandedPrimitive {
        name: name.into(),
        primitive,
    })
}

fn parse_tuple_elements(
    tuple: &TSTupleType<'_>,
    pattern: bool,
) -> Result<Vec<TsTupleElement>, TsParseError> {
    tuple
        .element_types
        .iter()
        .map(|element| parse_tuple_element(element, pattern))
        .collect()
}

fn parse_tuple_element(
    element: &TSTupleElement<'_>,
    pattern: bool,
) -> Result<TsTupleElement, TsParseError> {
    let (ty, optional, rest) = match element {
        TSTupleElement::TSNamedTupleMember(named) => {
            let mut element = parse_tuple_element(&named.element_type, pattern)?;
            element.label = Some(named.label.name.to_string());
            element.optional |= named.optional;
            return Ok(element);
        }
        TSTupleElement::TSOptionalType(value) => (&value.type_annotation, true, false),
        TSTupleElement::TSRestType(value) => (&value.type_annotation, false, true),
        other => (other.to_ts_type(), false, false),
    };
    if let TSType::TSNamedTupleMember(named) = ty {
        let mut element = parse_tuple_element(&named.element_type, pattern)?;
        element.label = Some(named.label.name.to_string());
        element.optional |= named.optional || optional;
        element.rest |= rest;
        return Ok(element);
    }
    Ok(TsTupleElement {
        label: None,
        ty: if pattern {
            parse_conditional_constraint(ty)
        } else {
            parse_type(ty)?
        },
        optional,
        rest,
    })
}

pub(super) fn parse_type_operand(ty: &TSType<'_>) -> TsTypeRef {
    match ty {
        TSType::TSParenthesizedType(ty) => parse_type_operand(&ty.type_annotation),
        TSType::TSConstructorType(constructor) => parse_constructor_type(constructor),
        TSType::TSUnionType(union) => {
            TsTypeRef::Union(union.types.iter().map(parse_type_operand).collect())
        }
        TSType::TSFunctionType(function) if is_rest_only(function) => {
            let rest = function.params.rest.as_ref().unwrap();
            match &rest.type_annotation {
                Some(rest) => TsTypeRef::RestCallback {
                    rest: Box::new(parse_type_operand(&rest.type_annotation)),
                    return_type: Box::new(parse_type_operand(
                        &function.return_type.type_annotation,
                    )),
                    bivariant: false,
                },
                None => TsTypeRef::Deferred {
                    reason: "ts_bindgen.missing_type_annotation",
                    detail: "rest parameter requires an explicit annotation".into(),
                },
            }
        }
        _ => parse_type(ty).unwrap_or_else(|error| TsTypeRef::Deferred {
            reason: error.reason,
            detail: error.message,
        }),
    }
}

pub(super) fn parse_constructor_type(constructor: &TSConstructorType<'_>) -> TsTypeRef {
    if constructor.type_parameters.is_some() {
        return TsTypeRef::ConstructorType;
    }
    let Ok(params) = super::members::callable_parameters(&constructor.params) else {
        return TsTypeRef::ConstructorType;
    };
    TsTypeRef::Constructor(Box::new(TsConstructorType {
        is_abstract: constructor.r#abstract,
        params: tuple_parameters(params),
        instance: parse_type_operand(&constructor.return_type.type_annotation),
    }))
}

pub(super) fn tuple_parameters(params: Vec<TsParameterDeclaration>) -> Vec<TsTupleElement> {
    params
        .into_iter()
        .map(|parameter| TsTupleElement {
            label: Some(parameter.name),
            ty: parameter.ty,
            optional: parameter.optional,
            rest: parameter.rest,
        })
        .collect()
}

fn parse_type_argument(ty: &TSType<'_>) -> Result<TsTypeRef, TsParseError> {
    match ty {
        TSType::TSParenthesizedType(ty) => parse_type_argument(&ty.type_annotation),
        TSType::TSConstructorType(constructor) => Ok(parse_constructor_type(constructor)),
        TSType::TSFunctionType(function) if is_rest_only(function) => Ok(parse_type_operand(ty)),
        _ => parse_type(ty),
    }
}

fn parse_intersection_part(ty: &TSType<'_>) -> Result<TsTypeRef, TsParseError> {
    match ty {
        TSType::TSParenthesizedType(ty) => parse_intersection_part(&ty.type_annotation),
        TSType::TSTypeLiteral(_) if symbol_record_keys(ty).is_some() => {
            parse_type_literal(ty, false, true)
        }
        _ => parse_type_argument(ty),
    }
}

fn is_rest_only(function: &oxc_ast::ast::TSFunctionType<'_>) -> bool {
    function.this_param.is_none()
        && function.type_parameters.is_none()
        && function.params.items.is_empty()
        && function.params.rest.is_some()
}

/// Converts an Oxc TypeScript type reference into named or generic form.
///
/// Inputs:
/// - `reference`: Oxc TypeScript type reference.
///
/// Output:
/// - `Ok(TsTypeRef::Named)` when no type arguments exist.
/// - `Ok(TsTypeRef::Generic)` when type arguments are present.
/// - `Err(TsParseError)` when any argument is unsupported.
///
/// Transformation:
/// - Preserves the source constructor name while lowering each type argument
///   through the same neutral type mapper vocabulary.
fn parse_type_reference(
    reference: &oxc_ast::ast::TSTypeReference<'_>,
) -> Result<TsTypeRef, TsParseError> {
    let name = type_name(&reference.type_name)?;
    let Some(type_arguments) = reference.type_arguments.as_deref() else {
        return Ok(TsTypeRef::Named(name));
    };
    if name == "ReturnType" {
        if let [TSType::TSTypeQuery(query)] = type_arguments.params.as_slice() {
            if query.type_arguments.is_none()
                && query
                    .expr_name
                    .as_ts_type_name()
                    .and_then(|name| type_name(name).ok())
                    .as_deref()
                    == Some("JSON.parse")
            {
                return Ok(TsTypeRef::JsonParseResult);
            }
        }
    }
    let args = type_arguments
        .params
        .iter()
        .map(parse_type_argument)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(TsTypeRef::Generic { name, args })
}

/// Preserves inference binders in supported conditional patterns.
fn parse_conditional_constraint(ty: &TSType<'_>) -> TsTypeRef {
    let parsed = match ty {
        TSType::TSParenthesizedType(ty) => {
            return parse_conditional_constraint(&ty.type_annotation)
        }
        TSType::TSUnionType(union) => {
            return TsTypeRef::Union(
                union
                    .types
                    .iter()
                    .map(parse_conditional_constraint)
                    .collect(),
            )
        }
        TSType::TSInferType(infer) => {
            return TsTypeRef::Infer {
                name: infer.type_parameter.name.name.to_string(),
                bound: infer
                    .type_parameter
                    .constraint
                    .as_ref()
                    .map(|bound| Box::new(parse_type_operand(bound))),
            }
        }
        TSType::TSTypeLiteral(_) => parse_type_literal(ty, true, false),
        TSType::TSTypeReference(reference)
            if reference.type_arguments.as_ref().is_some_and(|arguments| {
                arguments
                    .params
                    .iter()
                    .any(|arg| matches!(arg, TSType::TSInferType(_)))
            }) =>
        {
            type_name(&reference.type_name).map(|name| TsTypeRef::Generic {
                name,
                args: reference
                    .type_arguments
                    .as_ref()
                    .unwrap()
                    .params
                    .iter()
                    .map(parse_conditional_constraint)
                    .collect(),
            })
        }
        TSType::TSTupleType(tuple) => parse_tuple_elements(tuple, true).map(TsTypeRef::Tuple),
        TSType::TSArrayType(array) => {
            return TsTypeRef::Array(Box::new(parse_conditional_constraint(&array.element_type)))
        }
        TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Readonly =>
        {
            match &operator.type_annotation {
                TSType::TSTupleType(tuple) => {
                    parse_tuple_elements(tuple, true).map(TsTypeRef::ReadonlyTuple)
                }
                TSType::TSArrayType(array) => {
                    return TsTypeRef::ReadonlyArray(Box::new(parse_conditional_constraint(
                        &array.element_type,
                    )))
                }
                _ => return parse_type_operand(ty),
            }
        }
        TSType::TSTemplateLiteralType(template) => parse_template_literal(template, true),
        TSType::TSFunctionType(function)
            if function.type_parameters.is_none()
                && function.this_param.is_none()
                && matches!(
                    function.return_type.type_annotation,
                    TSType::TSTypePredicate(_)
                ) =>
        {
            let TSType::TSTypePredicate(predicate) = &function.return_type.type_annotation else {
                unreachable!();
            };
            parse_predicate_callback(&function.params, predicate, true)
        }
        TSType::TSFunctionType(function) if is_rest_only(function) => {
            if let Some(rest) = function
                .params
                .rest
                .as_ref()
                .and_then(|rest| rest.type_annotation.as_ref())
            {
                return TsTypeRef::RestCallback {
                    rest: Box::new(parse_type_operand(&rest.type_annotation)),
                    return_type: Box::new(parse_conditional_constraint(
                        &function.return_type.type_annotation,
                    )),
                    bivariant: false,
                };
            }
            return parse_type_operand(ty);
        }
        TSType::TSFunctionType(function)
            if function.type_parameters.is_none()
                && function.this_param.is_none()
                && function.params.rest.is_none() =>
        {
            let params = function
                .params
                .items
                .iter()
                .map(|parameter| {
                    if parameter.optional
                        || !matches!(parameter.pattern, BindingPattern::BindingIdentifier(_))
                    {
                        return None;
                    }
                    let annotation = parameter.type_annotation.as_ref()?;
                    Some(parse_conditional_constraint(&annotation.type_annotation))
                })
                .collect::<Option<Vec<_>>>();
            return match params {
                Some(params) => TsTypeRef::Callback {
                    params,
                    return_type: Box::new(parse_conditional_constraint(
                        &function.return_type.type_annotation,
                    )),
                },
                None => parse_type_operand(ty),
            };
        }
        _ => return parse_type_operand(ty),
    };
    parsed.unwrap_or_else(|error| TsTypeRef::Deferred {
        reason: error.reason,
        detail: error.message,
    })
}

pub(super) fn parse_predicate_callback(
    params: &FormalParameters<'_>,
    predicate: &TSTypePredicate<'_>,
    pattern: bool,
) -> Result<TsTypeRef, TsParseError> {
    let unsupported_predicate = || {
        unsupported(
            "ts_bindgen.unsupported_type_predicate",
            "predicate requires a typed, fixed parameter and a narrowed type",
        )
    };
    let (false, TSTypePredicateName::Identifier(name), Some(narrowed)) = (
        predicate.asserts,
        &predicate.parameter_name,
        &predicate.type_annotation,
    ) else {
        return Err(unsupported_predicate());
    };
    let fixed = params
        .items
        .iter()
        .map(parse_parameter)
        .collect::<Result<Vec<_>, _>>()?;
    if fixed.iter().any(|param| param.optional) {
        return Err(unsupported_predicate());
    }
    let subject = fixed
        .iter()
        .position(|param| param.name == name.name.as_str())
        .ok_or_else(unsupported_predicate)?;
    let rest = params
        .rest
        .as_ref()
        .map(|rest| {
            rest.type_annotation
                .as_ref()
                .map(|ty| Box::new(parse_type_operand(&ty.type_annotation)))
                .ok_or_else(unsupported_predicate)
        })
        .transpose()?;
    let narrowed = if pattern {
        parse_conditional_constraint(&narrowed.type_annotation)
    } else {
        parse_type(&narrowed.type_annotation)?
    };
    Ok(TsTypeRef::PredicateCallback {
        params: fixed.into_iter().map(|param| param.ty).collect(),
        rest,
        subject,
        narrowed: Box::new(narrowed),
    })
}

fn parse_template_literal(
    template: &TSTemplateLiteralType<'_>,
    allow_infer: bool,
) -> Result<TsTypeRef, TsParseError> {
    let unsupported_template = || {
        unsupported(
            "ts_bindgen.unsupported_type",
            "TypeScript type shape is outside the first DOM binding slice",
        )
    };
    let strings = template
        .quasis
        .iter()
        .map(|element| match element.value.cooked {
            Some(cooked) if !element.lone_surrogates => Ok(cooked.to_string()),
            _ => Err(unsupported_template()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let holes =
        template
            .types
            .iter()
            .map(|ty| match ty {
                TSType::TSInferType(inferred)
                    if allow_infer
                        && inferred.type_parameter.constraint.as_ref().is_none_or(
                            |constraint| matches!(constraint, TSType::TSStringKeyword(_)),
                        ) =>
                {
                    Ok(TsTypeRef::InferString(
                        inferred.type_parameter.name.name.to_string(),
                    ))
                }
                _ => parse_type(ty),
            })
            .collect::<Result<_, _>>()?;
    Ok(TsTypeRef::TemplateLiteral { strings, holes })
}

fn parse_mapped_type(mapped: &TSMappedType<'_>) -> Result<TsTypeRef, TsParseError> {
    let unsupported_mapped = || {
        unsupported(
            "ts_bindgen.unsupported_type",
            "TypeScript type shape is outside the first DOM binding slice",
        )
    };
    let Some(value) = &mapped.type_annotation else {
        return Err(unsupported_mapped());
    };
    Ok(TsTypeRef::MappedRecord {
        key: mapped.key.name.to_string(),
        keys: Box::new(parse_type(&mapped.constraint)?),
        remap: mapped
            .name_type
            .as_ref()
            .map(|ty| parse_type(ty).map(Box::new))
            .transpose()?,
        value: Box::new(parse_type(value)?),
        inherits_optional: matches!(&mapped.constraint, TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Keyof),
        optionality: match mapped.optional {
            None => TsMappedOptionality::Preserve,
            Some(TSMappedTypeModifierOperator::Minus) => TsMappedOptionality::Remove,
            Some(_) => TsMappedOptionality::Add,
        },
        readonly: mapped
            .readonly
            .map(|op| op != TSMappedTypeModifierOperator::Minus),
    })
}

/// Preserves named object fields for structural matching and binding generation.
fn parse_type_literal(
    ty: &TSType<'_>,
    pattern: bool,
    symbol_brand: bool,
) -> Result<TsTypeRef, TsParseError> {
    let TSType::TSTypeLiteral(type_literal) = ty else {
        return Err(unsupported(
            "ts_bindgen.internal_type_literal_mismatch",
            "expected a TypeScript type literal",
        ));
    };

    let fields = type_literal
        .members
        .iter()
        .map(|field| parse_type_literal_field(field, pattern, symbol_brand))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TsTypeRef::Record(fields))
}

/// Converts one TypeScript object-literal member into a neutral record field.
///
/// Inputs:
/// - `member`: Oxc TypeScript type-literal signature.
///
/// Output:
/// - `Ok(TsRecordField)` for named property signatures.
/// - `Err(TsParseError)` for callable or indexed object members.
///
/// Transformation:
/// - Preserves field names, optionality, and field type references for record
///   mapping.
fn parse_type_literal_field(
    member: &TSSignature<'_>,
    pattern: bool,
    symbol_brand: bool,
) -> Result<TsRecordField, TsParseError> {
    match member {
        TSSignature::TSPropertySignature(property) => {
            let (name, private_symbol) = match &property.key {
                PropertyKey::Identifier(key)
                    if property.computed
                        && property.readonly
                        && (property.optional || symbol_brand) =>
                {
                    (key.name.to_string(), true)
                }
                key => (property_key_name(key)?, false),
            };
            Ok(TsRecordField {
                name,
                private_symbol,
                optional: property.optional,
                readonly: property.readonly,
                ty: match property.type_annotation.as_deref() {
                    Some(annotation) if pattern => {
                        parse_conditional_constraint(&annotation.type_annotation)
                    }
                    annotation => parse_optional_type_annotation(annotation)?,
                },
            })
        }
        TSSignature::TSMethodSignature(method)
            if method.type_parameters.is_none()
                && method.this_param.is_none()
                && matches!(
                    method.return_type.as_ref().map(|ret| &ret.type_annotation),
                    Some(TSType::TSTypePredicate(_))
                ) =>
        {
            let Some(TSType::TSTypePredicate(predicate)) =
                method.return_type.as_ref().map(|ret| &ret.type_annotation)
            else {
                unreachable!();
            };
            Ok(TsRecordField {
                private_symbol: false,
                name: property_key_name(&method.key)?,
                optional: method.optional,
                readonly: false,
                ty: parse_predicate_callback(&method.params, predicate, pattern)?,
            })
        }
        TSSignature::TSMethodSignature(method)
            if method.kind == TSMethodSignatureKind::Method
                && (pattern || method.optional)
                && !method.computed
                && method.type_parameters.is_none()
                && method.this_param.is_none()
                && method.params.rest.is_none() =>
        {
            let params = method
                .params
                .items
                .iter()
                .map(parse_parameter)
                .collect::<Result<Vec<_>, _>>()?;
            let return_type = Box::new(match method.return_type.as_deref() {
                Some(annotation) if pattern => {
                    parse_conditional_constraint(&annotation.type_annotation)
                }
                annotation => parse_optional_type_annotation(annotation)?,
            });
            let ty = if params.iter().any(|param| param.optional) {
                TsTypeRef::RestCallback {
                    rest: Box::new(TsTypeRef::Tuple(tuple_parameters(params))),
                    return_type,
                    bivariant: true,
                }
            } else {
                TsTypeRef::MethodCallback {
                    params: params.into_iter().map(|param| param.ty).collect(),
                    return_type,
                }
            };
            Ok(TsRecordField {
                name: property_key_name(&method.key)?,
                private_symbol: false,
                optional: method.optional,
                readonly: false,
                ty,
            })
        }
        TSSignature::TSIndexSignature(_)
        | TSSignature::TSCallSignatureDeclaration(_)
        | TSSignature::TSConstructSignatureDeclaration(_)
        | TSSignature::TSMethodSignature(_) => Err(unsupported(
            "ts_bindgen.unsupported_record_member",
            "only property members are supported in record type literals",
        )),
    }
}
