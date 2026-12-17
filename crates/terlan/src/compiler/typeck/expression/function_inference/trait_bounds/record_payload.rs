use super::*;

pub(super) fn check(
    kind: JsRecordPayloadBound,
    bound: &FunctionBound,
    operation: &str,
    ctx: &ExprInferContext<'_>,
    subst: &HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let [argument] = bound.trait_args.as_slice() else {
        return Err(format!(
            "unproven record payload: `{operation}` requires a payload type"
        ));
    };
    let argument = structural_evidence_type(argument, ctx, subst);
    let forwarded = ctx.current_bounds.iter().any(|candidate| {
        js_record_payload_bound(&candidate.trait_name, ctx).is_some_and(|candidate| {
            candidate == kind
                || (kind == JsRecordPayloadBound::RawValue
                    && candidate == JsRecordPayloadBound::Omittable)
        }) && matches!(candidate.trait_args.as_slice(), [value]
            if structural_evidence_type(value, ctx, subst) == argument)
    });
    let proved = match kind {
        JsRecordPayloadBound::RawValue => raw_value(&argument, ctx),
        JsRecordPayloadBound::Omittable => raw_value(&argument, ctx) && admits_undefined(&argument),
        JsRecordPayloadBound::NoRequiredFields => {
            record_shape_bound::has_no_required_fields(&argument, ctx)
        }
    };
    if forwarded || proved {
        return Ok(());
    }
    let required = match kind {
        JsRecordPayloadBound::RawValue => "a raw JavaScript payload",
        JsRecordPayloadBound::Omittable => "a payload that permits JavaScript undefined",
        JsRecordPayloadBound::NoRequiredFields => "a JavaScript record with no required fields",
    };
    // A concrete record failed the shape constraint after its key and
    // payload were resolved. Keep that evidence across overload selection.
    let failure = if kind == JsRecordPayloadBound::NoRequiredFields
        && (matches!(argument, Type::Map(_))
            || record_shape_bound::declared_shape(&argument, ctx).is_some())
    {
        "unproven_implication"
    } else {
        "unproven record payload"
    };
    Err(format!(
        "{failure}: `{operation}` requires {required}, found {}",
        pretty_type(&argument)
    ))
}

fn admits_undefined(ty: &Type) -> bool {
    match ty {
        Type::Union(arms) => arms.iter().any(admits_undefined),
        Type::Named {
            module: Some(module),
            name,
            args,
        } if args.is_empty() => {
            matches!(
                (module.as_str(), name.as_str()),
                ("std.js.Undefined", "Undefined") | ("std.js.Unknown", "Unknown")
            )
        }
        _ => false,
    }
}

pub(super) fn raw_value(ty: &Type, ctx: &ExprInferContext<'_>) -> bool {
    match ty {
        Type::Int
        | Type::Float
        | Type::Number
        | Type::Bool
        | Type::Binary
        | Type::Atom
        | Type::LiteralInt(_)
        | Type::LiteralBool(_)
        | Type::LiteralAtom(_)
        | Type::Never => true,
        Type::Tuple(elements) => elements.iter().all(|element| raw_value(element, ctx)),
        Type::Map(fields) => fields.iter().all(|field| raw_value(&field.value, ctx)),
        Type::Union(arms) => {
            let portable_option = arms.contains(&Type::LiteralAtom("none".into()))
                && arms.iter().any(|arm| {
                    matches!(arm, Type::Tuple(fields)
                    if matches!(fields.first(), Some(Type::LiteralAtom(tag)) if tag == "some"))
                });
            !portable_option && arms.iter().all(|arm| raw_value(arm, ctx))
        }
        Type::Named {
            module: Some(module),
            name,
            args,
        } => {
            if js_record_bounds::has_property_key_record_identity(Some(module), name, ctx) {
                return args.iter().all(|arg| raw_value(arg, ctx));
            }
            matches!(
                (module.as_str(), name.as_str()),
                ("std.js.Null", "Null")
                    | ("std.js.Undefined", "Undefined")
                    | ("std.js.Unknown", "Unknown")
                    | ("std.js.Number", "JsNumber")
                    | ("std.js.String", "JsString")
                    | ("std.js.Symbol", "Symbol")
                    | ("std.js.Object", "Object")
                    | ("std.js.Array", "Array")
                    | ("std.js.ReadonlyArray", "ReadonlyArray")
                    | ("std.js.ReadonlyRecord", "ReadonlyRecord")
                    | ("std.js.Record", "Record")
            ) && args.iter().all(|arg| raw_value(arg, ctx))
                || js_record_bounds::has_object_identity(ty, ctx)
                || js_record_bounds::has_string_identity(ty, ctx)
        }
        _ => false,
    }
}
