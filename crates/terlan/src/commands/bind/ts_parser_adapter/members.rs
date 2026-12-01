use super::super::ts_type_mapping::TsTypeRef;
use super::declarations::{
    leading_jsdoc, parse_const_type_parameter_names, parse_type_parameter_defaults,
    parse_type_parameter_names, TsCallKind, TsInterfaceMember, TsMethodDeclaration,
    TsParameterDeclaration, TsParseError, TsPropertyDeclaration, TsUnsupportedMember,
};
use super::types::{
    interface_member_source, parse_optional_type_annotation, parse_parameter,
    parse_predicate_callback, parse_type, property_key_name, unsupported,
};
use oxc_ast::{
    ast::{
        BindingPattern, FormalParameters, PropertyKey, TSIndexSignature, TSMethodSignatureKind,
        TSSignature, TSType, TSTypeAnnotation, TSTypeParameterDeclaration,
    },
    Comment,
};

/// Converts one Oxc interface signature into a neutral member.
///
/// Inputs:
/// - `member`: Oxc TypeScript interface signature.
///
/// Output:
/// - Property or method members for supported signatures.
/// - Unsupported members carrying stable skip metadata for unsupported shapes.
///
/// Transformation:
/// - Locks the first DOM binding slice to named members before broader
///   TypeScript declarations are admitted while allowing large standard libs to
///   keep generating around unsupported members.
pub(super) fn parse_interface_member(
    source: &str,
    comments: &[Comment],
    member: &TSSignature<'_>,
) -> TsInterfaceMember {
    let parsed = (|| match member {
        TSSignature::TSPropertySignature(property) => {
            let computed_key = match &property.key {
                PropertyKey::Identifier(identifier) if property.computed => {
                    Some(identifier.name.to_string())
                }
                _ => None,
            };
            let name = if computed_key.is_some() {
                "property".into()
            } else {
                property_key_name(&property.key)?
            };
            Ok(TsInterfaceMember::Property(TsPropertyDeclaration {
                name,
                computed_key,
                doc: leading_jsdoc(source, comments, property.span),
                readonly: property.readonly,
                optional: property.optional,
                ty: parse_optional_type_annotation(property.type_annotation.as_deref())?,
            }))
        }
        TSSignature::TSMethodSignature(method) if method.kind == TSMethodSignatureKind::Get => {
            Ok(TsInterfaceMember::Property(TsPropertyDeclaration {
                name: property_key_name(&method.key)?,
                computed_key: None,
                doc: leading_jsdoc(source, comments, method.span),
                readonly: true,
                optional: method.optional,
                ty: parse_optional_type_annotation(method.return_type.as_deref())?,
            }))
        }
        TSSignature::TSMethodSignature(method) if method.kind == TSMethodSignatureKind::Set => {
            Err(unsupported(
                "ts_bindgen.unsupported_property_setter",
                "property setter bindings are not emitted yet",
            ))
        }
        TSSignature::TSMethodSignature(method) => {
            let type_parameters = method.type_parameters.as_deref();
            let type_constraints = callable_type_constraints(type_parameters)?;
            let signature = callable_parameters(&method.params).and_then(|params| {
                if let Some(TSType::TSTypePredicate(predicate)) =
                    method.return_type.as_ref().map(|ret| &ret.type_annotation)
                {
                    let TsTypeRef::PredicateCallback {
                        subject, narrowed, ..
                    } = parse_predicate_callback(&method.params, predicate, false)?
                    else {
                        unreachable!("parsed predicate callback");
                    };
                    return Ok((TsCallKind::Predicate { subject }, params, *narrowed));
                }
                parse_optional_type_annotation(method.return_type.as_deref())
                    .map(|result| (TsCallKind::Method, params, result))
            });
            let (call_kind, params, return_type) = signature.map_err(|error| {
                // Preserve the original diagnostic when the fuller bound
                // still does not yield a usable declaration signature.
                parse_callable_constraints(type_parameters, false)
                    .err()
                    .unwrap_or(error)
            })?;
            Ok(TsInterfaceMember::Method(TsMethodDeclaration {
                fixed_key: None,
                fixed_key_prefix: Vec::new(),
                partial: false,
                call_kind,
                explicit_this: method.this_param.is_some(),
                const_type_params: parse_const_type_parameter_names(type_parameters),
                type_params: parse_type_parameter_names(type_parameters),
                type_constraints,
                type_defaults: parse_type_parameter_defaults(type_parameters),
                name: property_key_name(&method.key)?,
                doc: leading_jsdoc(source, comments, method.span),
                optional: method.optional,
                params,
                return_type,
            }))
        }
        TSSignature::TSCallSignatureDeclaration(call) if call.this_param.is_some() => {
            Err(unsupported(
                "ts_bindgen.unsupported_call_receiver",
                "call signatures with an explicit this parameter require a receiver adapter",
            ))
        }
        TSSignature::TSCallSignatureDeclaration(call) => call_signature(
            TsCallKind::Call,
            call.type_parameters.as_deref(),
            &call.params,
            call.return_type.as_deref(),
            leading_jsdoc(source, comments, call.span),
        ),
        TSSignature::TSConstructSignatureDeclaration(call) => call_signature(
            TsCallKind::Construct,
            call.type_parameters.as_deref(),
            &call.params,
            call.return_type.as_deref(),
            leading_jsdoc(source, comments, call.span),
        ),
        TSSignature::TSIndexSignature(index) => index_signature(source, comments, index),
    })();

    parsed.unwrap_or_else(|error| {
        TsInterfaceMember::Unsupported(TsUnsupportedMember {
            source: interface_member_source(member),
            optional_property: matches!(member, TSSignature::TSPropertySignature(property) if property.optional),
            reason: error.reason,
            detail: error.message,
        })
    })
}

pub(super) fn index_signature(
    source: &str,
    comments: &[Comment],
    index: &TSIndexSignature<'_>,
) -> Result<TsInterfaceMember, TsParseError> {
    use oxc_span::GetSpan;

    let [parameter] = index.parameters.as_slice() else {
        return Err(unsupported(
            "ts_bindgen.unsupported_interface_signature",
            "an index signature requires one key",
        ));
    };
    let key = &parameter.type_annotation.type_annotation;
    let span = key.span();
    let name = format!("[{}]", &source[span.start as usize..span.end as usize]);
    Ok(TsInterfaceMember::Method(TsMethodDeclaration::index(
        name,
        index_key_type(key),
        super::types::parse_type_operand(&index.type_annotation.type_annotation),
        index.readonly,
        leading_jsdoc(source, comments, index.span),
    )))
}

fn index_key_type(key: &TSType<'_>) -> TsTypeRef {
    match key {
        TSType::TSSymbolKeyword(_) => TsTypeRef::Named("std.js.Symbol".into()),
        TSType::TSUnionType(union) => {
            TsTypeRef::Union(union.types.iter().map(index_key_type).collect())
        }
        TSType::TSParenthesizedType(group) => index_key_type(&group.type_annotation),
        _ => super::types::parse_type_operand(key),
    }
}

pub(super) fn call_signature(
    kind: TsCallKind,
    type_parameters: Option<&TSTypeParameterDeclaration<'_>>,
    parameters: &FormalParameters<'_>,
    return_type: Option<&TSTypeAnnotation<'_>>,
    doc: Option<String>,
) -> Result<TsInterfaceMember, TsParseError> {
    Ok(TsInterfaceMember::Method(TsMethodDeclaration {
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        partial: false,
        call_kind: kind,
        explicit_this: false,
        const_type_params: parse_const_type_parameter_names(type_parameters),
        type_params: parse_type_parameter_names(type_parameters),
        type_constraints: callable_type_constraints(type_parameters)?,
        type_defaults: parse_type_parameter_defaults(type_parameters),
        name: match kind {
            TsCallKind::Call => "call_signature",
            TsCallKind::Construct => "construct_signature",
            TsCallKind::Method
            | TsCallKind::GuardedCall
            | TsCallKind::NonconstructibleCall
            | TsCallKind::ClassConstruct
            | TsCallKind::UnionCall
            | TsCallKind::ModuleFunction
            | TsCallKind::ModuleValue
            | TsCallKind::Predicate { .. }
            | TsCallKind::Index { .. }
            | TsCallKind::IndexSet
            | TsCallKind::TuplePack
            | TsCallKind::RecordEntries
            | TsCallKind::ReceiverFactory { .. }
            | TsCallKind::ReceiverCall { .. }
            | TsCallKind::RecordNarrow
            | TsCallKind::RecordKeyNarrow
            | TsCallKind::StringNarrow
            | TsCallKind::PrimitiveNarrow
            | TsCallKind::ArrayNarrow
            | TsCallKind::Identity => {
                unreachable!("not a call signature")
            }
        }
        .into(),
        doc,
        optional: false,
        params: callable_parameters(parameters)?,
        return_type: parse_optional_type_annotation(return_type)?,
    }))
}

pub(super) fn callable_type_constraints(
    parameters: Option<&TSTypeParameterDeclaration<'_>>,
) -> Result<Vec<Option<TsTypeRef>>, TsParseError> {
    parse_callable_constraints(parameters, true)
}

fn parse_callable_constraints(
    parameters: Option<&TSTypeParameterDeclaration<'_>>,
    preserve_named: bool,
) -> Result<Vec<Option<TsTypeRef>>, TsParseError> {
    parameters
        .into_iter()
        .flat_map(|parameters| &parameters.params)
        .map(|parameter| {
            let Some(constraint) = &parameter.constraint else {
                return Ok(None);
            };
            if let Ok(ty) = parse_type(constraint) {
                if matches!(ty, TsTypeRef::Record(_)) && supported_shape(&ty) {
                    return Ok(Some(ty));
                }
                if ty.is_key_constraint() {
                    return Ok(Some(ty));
                }
                if (preserve_named && named_constraint(&ty))
                    || (parameter.default.is_some()
                        && matches!(ty, TsTypeRef::Named(_) | TsTypeRef::Generic { .. }))
                {
                    return Ok(Some(ty));
                }
            }
            Err(unsupported(
            "ts_bindgen.unsupported_generic_constraint",
            "only closed required-field constraints can be represented as structural implications",
        ))
        })
        .collect()
}

pub(super) fn named_constraint_requires_graph(ty: &TsTypeRef, has_default: bool) -> bool {
    named_constraint(ty)
        && !(has_default && matches!(ty, TsTypeRef::Named(_) | TsTypeRef::Generic { .. }))
}

fn named_constraint(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Named(_) | TsTypeRef::Generic { .. } | TsTypeRef::Object => true,
        TsTypeRef::Array(item) | TsTypeRef::ReadonlyArray(item) => named_constraint(item),
        TsTypeRef::Union(parts) => parts.iter().all(|part| {
            matches!(part, TsTypeRef::Primitive(_) | TsTypeRef::StringRecord(_))
                || named_constraint(part)
        }),
        _ => false,
    }
}

fn supported_shape(ty: &TsTypeRef) -> bool {
    match ty {
        TsTypeRef::Record(fields) => {
            !fields.is_empty()
                && fields.iter().all(|field| {
                    !field.optional
                        && crate::terlan_hir::source_name_to_terlan_identifier(&field.name)
                            == field.name
                        && supported_shape(&field.ty)
                })
        }
        TsTypeRef::Primitive(_) | TsTypeRef::Named(_) => true,
        _ => false,
    }
}

pub(super) fn callable_parameters(
    formal: &FormalParameters<'_>,
) -> Result<Vec<TsParameterDeclaration>, TsParseError> {
    let mut parameters = formal
        .items
        .iter()
        .map(parse_parameter)
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(rest) = &formal.rest {
        let BindingPattern::BindingIdentifier(binding) = &rest.rest.argument else {
            return Err(unsupported(
                "ts_bindgen.unsupported_rest_pattern",
                "rest arguments must use an identifier",
            ));
        };
        parameters.push(TsParameterDeclaration {
            name: binding.name.to_string(),
            optional: false,
            rest: true,
            ty: parse_optional_type_annotation(rest.type_annotation.as_deref())?,
        });
    }
    Ok(parameters)
}
