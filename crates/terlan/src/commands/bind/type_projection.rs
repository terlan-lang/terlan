//! Applies generated TypeScript type programs to Terlan types.

use super::ts_dom_module_mapping::record_shapes;
use super::ts_parser_adapter::{
    parse_ts_declaration_file, MethodProgram, TsCallKind, TsDeclaration, TsInterfaceMember,
    TypeProgram,
};
use super::ts_type_mapping::{
    TsNumberLiteral, TsPrimitiveType, TsRecordField, TsTupleElement, TsTypeRef,
};
use crate::support::js_binding_registry::{self, IndexedReceiverLookup, TypeScriptValueShape};
use crate::terlan_typeck::{CoreTupleTypeElem, CoreType, Type};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// Checks Boolean's declared fields together with the inherited Object fields.
pub(crate) fn boolean_excludes_field(key: &str) -> bool {
    object_excludes_field(key)
        && standard_record_fields().is_some_and(|fields| !fields["Boolean"].contains(key))
}

pub(crate) fn object_excludes_field(key: &str) -> bool {
    standard_record_fields().is_some_and(|fields| !fields["Object"].contains(key))
}

fn standard_record_fields() -> Option<&'static BTreeMap<String, BTreeSet<String>>> {
    static FIELDS: OnceLock<Option<BTreeMap<String, BTreeSet<String>>>> = OnceLock::new();
    FIELDS
        .get_or_init(|| {
            let source = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../std/js/fixtures/lib.es5.d.ts"
            ));
            let source = parse_ts_declaration_file(source).ok()?;
            let records =
                source
                    .declarations
                    .into_iter()
                    .filter_map(|declaration| match declaration {
                        TsDeclaration::Interface(interface)
                            if interface.namespace.is_empty()
                                && matches!(interface.name.as_str(), "Boolean" | "Object") =>
                        {
                            Some(interface)
                        }
                        _ => None,
                    });
            let mut fields = BTreeMap::new();
            for record in records {
                let members = record
                    .members
                    .into_iter()
                    .map(|member| match member {
                        TsInterfaceMember::Method(method)
                            if matches!(method.call_kind, TsCallKind::Method) =>
                        {
                            Some(method.name)
                        }
                        TsInterfaceMember::Property(property)
                            if property.computed_key.is_none() =>
                        {
                            Some(property.name)
                        }
                        _ => None,
                    })
                    .collect::<Option<BTreeSet<_>>>()?;
                if !record.parents.is_empty() || fields.insert(record.name, members).is_some() {
                    return None;
                }
            }
            if fields.len() != 2 {
                return None;
            }
            Some(fields)
        })
        .as_ref()
}

pub(crate) fn evaluate(arguments: &[Type]) -> Option<TypeScriptValueShape> {
    let [Type::LiteralAtom(name), Type::Tuple(values)] = arguments else {
        return None;
    };
    project(name, values.iter().map(|value| from_type(value, 0)))
}

pub(crate) fn evaluate_core(arguments: &[CoreType]) -> Option<TypeScriptValueShape> {
    let [CoreType::AtomLiteral(name), CoreType::Tuple(values)] = arguments else {
        return None;
    };
    project(
        name,
        values.iter().map(|value| match value {
            CoreTupleTypeElem::Type(value) => from_core(value, 0),
            CoreTupleTypeElem::Field { .. } => None,
        }),
    )
}

pub(crate) fn evaluate_indexed_result(
    rule: &IndexedReceiverLookup,
    selected: &Type,
) -> Option<TypeScriptValueShape> {
    indexed_result(rule, from_type(selected, 0)?)
}

pub(crate) fn evaluate_core_indexed_result(
    rule: &IndexedReceiverLookup,
    selected: &CoreType,
) -> Option<TypeScriptValueShape> {
    indexed_result(rule, from_core(selected, 0)?)
}

fn indexed_result(
    rule: &IndexedReceiverLookup,
    selected: TsTypeRef,
) -> Option<TypeScriptValueShape> {
    // TypeScript simplifies unknown | T before distributing a conditional.
    fn includes_unknown(ty: &TsTypeRef) -> bool {
        match ty {
            TsTypeRef::Unknown => true,
            TsTypeRef::Union(arms) => arms.iter().any(includes_unknown),
            _ => false,
        }
    }
    let selected = if includes_unknown(&selected) {
        TsTypeRef::Unknown
    } else {
        selected
    };
    let result = program(rule.result_program.as_deref()?)?.evaluate(vec![selected])?;
    if !indexed_result_uses_host_interfaces(&result, rule) {
        return None;
    }
    signature_value(&result, record_shapes::runtime_value)
}

fn indexed_result_uses_host_interfaces(result: &TsTypeRef, rule: &IndexedReceiverLookup) -> bool {
    match result {
        TsTypeRef::Named(name) | TsTypeRef::Generic { name, .. } => {
            rule.result_cases.iter().any(|case| &case.output == name)
        }
        TsTypeRef::Union(arms) => arms
            .iter()
            .all(|arm| indexed_result_uses_host_interfaces(arm, rule)),
        TsTypeRef::Never => true,
        _ => false,
    }
}

pub(crate) fn proves_argument(actual: &Type, arguments: &[Type]) -> bool {
    let [Type::LiteralAtom(name), Type::LiteralAtom(parameter), Type::Tuple(values)] = arguments
    else {
        return false;
    };
    let Some((program, actual)) = program(name).zip(from_type(actual, 0)) else {
        return false;
    };
    let closed = values
        .iter()
        .map(|value| from_type(value, 0))
        .collect::<Option<Vec<_>>>();
    if let Some(closed) = closed {
        return program.proves_argument(parameter, actual, closed) == Some(true);
    }
    let Some((argument, receiver_types)) = values.split_last() else {
        return false;
    };
    from_type(argument, 0).is_some()
        && receiver_types.iter().any(|ty| matches!(ty, Type::Var(_)))
        && receiver_types
            .iter()
            .all(|ty| matches!(ty, Type::Var(_)) || from_type(ty, 0).is_some())
        && program.proves_argument_for_open_receiver(parameter, actual, values.len()) == Some(true)
}

pub(crate) fn evaluate_method(
    operation: &str,
    receiver: &Type,
    input: &Type,
) -> Option<TypeScriptValueShape> {
    method_result(
        operation,
        from_type(receiver, 0)?,
        from_type_with_values(input, 0, true)?,
    )
}

pub(crate) fn evaluate_core_method(
    operation: &str,
    receiver: &CoreType,
    input: &CoreType,
) -> Option<TypeScriptValueShape> {
    method_result(
        operation,
        from_core(receiver, 0)?,
        from_core_with_values(input, 0, true)?,
    )
}

pub(crate) fn evaluate_keyed_method(
    operation: &str,
    receiver: &Type,
    keys: &[BTreeSet<String>],
    supplied: usize,
) -> Option<(TypeScriptValueShape, Vec<TypeScriptValueShape>)> {
    let program: MethodProgram =
        serde_json::from_value(js_binding_registry::typescript_method_program(operation)?.clone())
            .ok()?;
    let keys = keys
        .iter()
        .map(|keys| match keys.len() {
            0 => None,
            1 => Some(TsTypeRef::StringLiteral(keys.first()?.clone())),
            _ => Some(TsTypeRef::Union(
                keys.iter().cloned().map(TsTypeRef::StringLiteral).collect(),
            )),
        })
        .collect::<Option<Vec<_>>>()?;
    let TsTypeRef::Tuple(signature) = program.evaluate_keyed(from_type(receiver, 0)?, keys)? else {
        return None;
    };
    let [result, parameters @ ..] = signature.as_slice() else {
        return None;
    };
    let (present, omitted) = parameters.split_at_checked(supplied)?;
    if omitted
        .iter()
        .any(|parameter| !parameter.optional || parameter.rest)
    {
        return None;
    }
    let convert = |slot: &TsTupleElement| {
        if slot.rest {
            return None;
        }
        let value = signature_value(&slot.ty, record_shapes::value)?;
        Some(if slot.optional {
            TypeScriptValueShape::Application {
                constructor: "std.core.Option.Option".into(),
                arguments: vec![value],
            }
        } else {
            value
        })
    };
    Some((
        convert(result)?,
        present.iter().map(convert).collect::<Option<_>>()?,
    ))
}

fn signature_value(
    ty: &TsTypeRef,
    convert: fn(&TsTypeRef) -> Option<TypeScriptValueShape>,
) -> Option<TypeScriptValueShape> {
    use TypeScriptValueShape::{Application, Function, Type, Union};
    let signature = |ty: &TsTypeRef| signature_value(ty, convert);
    Some(match ty {
        TsTypeRef::Primitive(TsPrimitiveType::Void) => Type("std.core.Unit".into()),
        TsTypeRef::Callback {
            params,
            return_type,
        }
        | TsTypeRef::MethodCallback {
            params,
            return_type,
        } => Function {
            parameters: params.iter().map(signature).collect::<Option<_>>()?,
            result: Box::new(signature(return_type)?),
        },
        TsTypeRef::Generic { name, args } if name.contains('.') => {
            let Type(constructor) = convert(&TsTypeRef::Named(name.clone()))? else {
                return None;
            };
            Application {
                constructor,
                arguments: args.iter().map(signature).collect::<Option<_>>()?,
            }
        }
        TsTypeRef::Union(arms) => Union(arms.iter().map(signature).collect::<Option<_>>()?),
        _ => return convert(ty),
    })
}

fn method_result(
    operation: &str,
    receiver: TsTypeRef,
    input: TsTypeRef,
) -> Option<TypeScriptValueShape> {
    let program: MethodProgram =
        serde_json::from_value(js_binding_registry::typescript_method_program(operation)?.clone())
            .ok()?;
    record_shapes::value(&program.evaluate(receiver, input)?)
}

fn project(
    name: &str,
    values: impl Iterator<Item = Option<TsTypeRef>>,
) -> Option<TypeScriptValueShape> {
    let program = program(name)?;
    let runtime_result = program.runtime_result();
    let result = program.evaluate(values.collect::<Option<Vec<_>>>()?)?;
    if runtime_result {
        record_shapes::runtime_value(&result)
    } else {
        record_shapes::value(&result)
    }
}

fn program(name: &str) -> Option<TypeProgram> {
    let program = js_binding_registry::typescript_type_program(name)?;
    serde_json::from_value(program.clone()).ok()
}

fn from_type(ty: &Type, depth: usize) -> Option<TsTypeRef> {
    from_type_with_values(ty, depth, false)
}

fn from_type_with_values(ty: &Type, depth: usize, runtime: bool) -> Option<TsTypeRef> {
    let next = depth + 1;
    if next > 64 {
        return None;
    }
    if let Some(value) = crate::terlan_typeck::type_system::js_string_literal(ty) {
        return Some(TsTypeRef::StringLiteral(value.into()));
    }
    let child = |ty: &Type| from_type_with_values(ty, next, runtime);
    Some(match ty {
        Type::Int | Type::Float | Type::Number => TsTypeRef::Primitive(TsPrimitiveType::Number),
        Type::Binary => TsTypeRef::Primitive(TsPrimitiveType::String),
        Type::Bool => TsTypeRef::Primitive(TsPrimitiveType::Boolean),
        Type::LiteralAtom(name) => literal_atom(name, runtime),
        Type::LiteralInt(value) => numeric_literal(*value)?,
        Type::LiteralBool(value) => TsTypeRef::BooleanLiteral(*value),
        Type::Never => TsTypeRef::Never,
        Type::Named {
            module: Some(module),
            name,
            args,
        } => named(
            &crate::terlan_hir::public_type_path(module, name),
            args.iter().map(child).collect::<Option<Vec<_>>>()?,
            next,
        )?,
        Type::List(element) | Type::Array { elem: element, .. } => {
            TsTypeRef::Array(Box::new(child(element)?))
        }
        Type::Tuple(values) => tuple(values.iter().map(child))?,
        Type::Union(values) => TsTypeRef::Union(values.iter().map(child).collect::<Option<_>>()?),
        Type::Map(fields) => TsTypeRef::Record(
            fields
                .iter()
                .map(|f| record_field(&f.key, f.required, f.readonly, child(&f.value)))
                .collect::<Option<_>>()?,
        ),
        Type::Function { params, ret } => TsTypeRef::Callback {
            params: params.iter().map(child).collect::<Option<_>>()?,
            return_type: Box::new(child(ret)?),
        },
        _ => return None,
    })
}

fn from_core(ty: &CoreType, depth: usize) -> Option<TsTypeRef> {
    from_core_with_values(ty, depth, false)
}

fn from_core_with_values(ty: &CoreType, depth: usize, runtime: bool) -> Option<TsTypeRef> {
    let next = depth + 1;
    if next > 64 {
        return None;
    }
    if let Some(value) = ty.js_string_literal() {
        return Some(TsTypeRef::StringLiteral(value.into()));
    }
    let child = |ty: &CoreType| from_core_with_values(ty, next, runtime);
    Some(match ty {
        CoreType::IntLiteral(value) => numeric_literal(*value)?,
        CoreType::Int | CoreType::Float | CoreType::Number => {
            TsTypeRef::Primitive(TsPrimitiveType::Number)
        }
        CoreType::String | CoreType::Binary => TsTypeRef::Primitive(TsPrimitiveType::String),
        CoreType::Bool => TsTypeRef::Primitive(TsPrimitiveType::Boolean),
        CoreType::AtomLiteral(name) => literal_atom(name, runtime),
        CoreType::Never => TsTypeRef::Never,
        CoreType::Named(name) => named(name, Vec::new(), next)?,
        CoreType::Apply { constructor, args } => named(
            constructor,
            args.iter().map(child).collect::<Option<Vec<_>>>()?,
            next,
        )?,
        CoreType::List(element) => TsTypeRef::Array(Box::new(child(element)?)),
        CoreType::Tuple(values) => tuple(values.iter().map(|item| match item {
            CoreTupleTypeElem::Type(ty) => child(ty),
            CoreTupleTypeElem::Field { .. } => None,
        }))?,
        CoreType::Union(values) => {
            TsTypeRef::Union(values.iter().map(child).collect::<Option<_>>()?)
        }
        CoreType::Map(fields) => TsTypeRef::Record(
            fields
                .iter()
                .map(|f| record_field(&f.key, f.operator == ":", f.readonly, child(&f.value)))
                .collect::<Option<_>>()?,
        ),
        CoreType::Arrow {
            params,
            return_type,
        } => TsTypeRef::Callback {
            params: params.iter().map(child).collect::<Option<_>>()?,
            return_type: Box::new(child(return_type)?),
        },
        _ => return None,
    })
}

fn literal_atom(name: &str, runtime: bool) -> TsTypeRef {
    match (runtime, name) {
        (true, "true" | "false") => TsTypeRef::BooleanLiteral(name == "true"),
        (true, "Unit") => TsTypeRef::StringLiteral("unit".into()),
        _ => TsTypeRef::StringLiteral(name.into()),
    }
}

fn numeric_literal(value: i64) -> Option<TsTypeRef> {
    (value.unsigned_abs() <= 9_007_199_254_740_991)
        .then(|| TsTypeRef::NumberLiteral(TsNumberLiteral::new(value as f64, value.to_string())))
}

fn tuple(values: impl Iterator<Item = Option<TsTypeRef>>) -> Option<TsTypeRef> {
    let values = values
        .map(|value| {
            Some(TsTupleElement {
                label: None,
                ty: value?,
                optional: false,
                rest: false,
            })
        })
        .collect::<Option<_>>()?;
    Some(TsTypeRef::ReadonlyTuple(values))
}

fn record_field(
    name: &str,
    required: bool,
    readonly: bool,
    ty: Option<TsTypeRef>,
) -> Option<TsRecordField> {
    Some(TsRecordField {
        name: serde_json::from_str(name).unwrap_or_else(|_| name.into()),
        private_symbol: false,
        optional: !required,
        readonly,
        ty: ty?,
    })
}

fn named(name: &str, mut args: Vec<TsTypeRef>, depth: usize) -> Option<TsTypeRef> {
    let name = primary_name(name);
    Some(match (name, args.as_slice()) {
        ("std.js.String.JsString" | "std.js.JsString", []) => {
            TsTypeRef::Primitive(TsPrimitiveType::String)
        }
        ("std.js.Number.JsNumber" | "std.js.JsNumber", []) => {
            TsTypeRef::Primitive(TsPrimitiveType::Number)
        }
        ("std.js.BigInt", []) => TsTypeRef::Primitive(TsPrimitiveType::BigInt),
        ("std.core.Unit" | "Unit", []) => TsTypeRef::Primitive(TsPrimitiveType::Void),
        ("std.js.Unknown", []) => TsTypeRef::Unknown,
        ("std.js.Undefined", []) => TsTypeRef::Undefined,
        ("std.js.Null", []) => TsTypeRef::Null,
        ("std.js.Object", []) => TsTypeRef::Object,
        ("std.js.Array", [_]) => TsTypeRef::Array(Box::new(args.pop()?)),
        ("std.js.ReadonlyArray", [_]) => TsTypeRef::ReadonlyArray(Box::new(args.pop()?)),
        ("std.js.Record", [_]) => TsTypeRef::StringRecord(Box::new(args.pop()?)),
        ("std.js.Intersection", [_, _]) => TsTypeRef::Intersection(args),
        (_, []) => {
            if let Some(domain) = js_binding_registry::string_literal_domain(name) {
                match domain {
                    [value] => TsTypeRef::StringLiteral(value.clone()),
                    values => TsTypeRef::Union(
                        values
                            .iter()
                            .cloned()
                            .map(TsTypeRef::StringLiteral)
                            .collect(),
                    ),
                }
            } else if js_binding_registry::typescript_type_program(name).is_some() {
                TsTypeRef::Named(name.into())
            } else if let Some(dictionary) = js_binding_registry::typescript_dictionary_shape(name)
            {
                declared(dictionary, depth + 1)?
            } else if let Some(fields) = js_binding_registry::typescript_record_shape(name) {
                TsTypeRef::Record(
                    fields
                        .iter()
                        .map(|f| {
                            record_field(
                                &f.key,
                                f.required,
                                f.readonly,
                                declared(&f.value, depth + 1),
                            )
                        })
                        .collect::<Option<_>>()?,
                )
            } else if name.contains('.') {
                TsTypeRef::Named(name.into())
            } else {
                return None;
            }
        }
        _ => TsTypeRef::Generic {
            name: name.into(),
            args,
        },
    })
}

fn primary_name(name: &str) -> &str {
    if let Some((parent, leaf)) = name.rsplit_once('.') {
        if parent
            .rsplit_once('.')
            .is_some_and(|(_, local)| leaf == local)
        {
            return parent;
        }
    }
    name
}

fn declared(value: &TypeScriptValueShape, depth: usize) -> Option<TsTypeRef> {
    if depth > 64 {
        return None;
    }
    Some(match value {
        TypeScriptValueShape::Type(text) => {
            from_core(&crate::terlan_typeck::core_type_from_text(text)?, depth)?
        }
        TypeScriptValueShape::Application {
            constructor,
            arguments,
        } => named(
            constructor,
            arguments
                .iter()
                .map(|value| declared(value, depth + 1))
                .collect::<Option<_>>()?,
            depth + 1,
        )?,
        TypeScriptValueShape::Function { parameters, result } => TsTypeRef::Callback {
            params: parameters
                .iter()
                .map(|parameter| declared(parameter, depth + 1))
                .collect::<Option<_>>()?,
            return_type: Box::new(declared(result, depth + 1)?),
        },
        TypeScriptValueShape::Record(fields) => TsTypeRef::Record(
            fields
                .iter()
                .map(|f| {
                    record_field(
                        &f.key,
                        f.required,
                        f.readonly,
                        declared(&f.value, depth + 1),
                    )
                })
                .collect::<Option<_>>()?,
        ),
        TypeScriptValueShape::Dictionary(value) => {
            TsTypeRef::StringRecord(Box::new(declared(value, depth + 1)?))
        }
        TypeScriptValueShape::ReadonlyDictionary(value) => TsTypeRef::Generic {
            name: "std.js.ReadonlyRecord".into(),
            args: vec![declared(value, depth + 1)?],
        },
        TypeScriptValueShape::Union(values) => TsTypeRef::Union(
            values
                .iter()
                .map(|value| declared(value, depth + 1))
                .collect::<Option<_>>()?,
        ),
    })
}
