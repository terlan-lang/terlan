use super::*;

/// Checks structural subtype compatibility for map fields.
///
/// Inputs:
/// - `lhs`: fields present on the candidate map type.
/// - `rhs`: fields required or allowed by the expected map type.
///
/// Output:
/// - `true` when all required expected fields are present with compatible types.
///
/// Transformation:
/// - Treats optional expected fields as skippable and rejects optional candidate
///   fields where the expected type requires the field.
pub(crate) fn map_fields_is_subtype(lhs: &[MapFieldType], rhs: &[MapFieldType]) -> bool {
    for rhs_field in rhs {
        let Some(lhs_field) = lhs.iter().find(|field| field.key == rhs_field.key) else {
            if rhs_field.required {
                return false;
            }
            continue;
        };

        if rhs_field.required && !lhs_field.required {
            return false;
        }

        if !is_subtype(&lhs_field.value, &rhs_field.value) {
            return false;
        }
    }

    true
}

/// Checks map-field subtype compatibility with alias-aware value checks.
///
/// Inputs:
/// - `lhs`: candidate map fields.
/// - `rhs`: expected map fields.
/// - `value_is_subtype`: relation supplied by the caller, sharing its memo.
///
/// Output:
/// - `true` when all required expected fields are present and compatible.
///
/// Transformation:
/// - Mirrors `map_fields_is_subtype` while delegating field value comparison to
///   the alias-aware subtype relation.
pub(crate) fn map_fields_is_subtype_with_aliases(
    lhs: &[MapFieldType],
    rhs: &[MapFieldType],
    mut value_is_subtype: impl FnMut(&Type, &Type) -> bool,
) -> bool {
    for rhs_field in rhs {
        let Some(lhs_field) = lhs.iter().find(|field| field.key == rhs_field.key) else {
            if rhs_field.required {
                return false;
            }
            continue;
        };

        if rhs_field.required && !lhs_field.required {
            return false;
        }

        if !value_is_subtype(&lhs_field.value, &rhs_field.value) {
            return false;
        }
    }

    true
}

/// Like `unify`, this takes the expected type first. Subtyping takes the
/// candidate first, so keep the two directions explicit here.
pub(crate) fn unify_map_fields(
    expected: &[MapFieldType],
    actual: &[MapFieldType],
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    for field in expected {
        let Some(supplied) = actual.iter().find(|other| other.key == field.key) else {
            if field.required {
                let keys = actual
                    .iter()
                    .map(|f| f.key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "missing required map field `{}`. Supplied fields: {{{keys}}}",
                    field.key
                ));
            }
            continue;
        };
        if field.required && !supplied.required {
            return Err(format!(
                "required map field `{}` is optional in the supplied record",
                field.key
            ));
        }
        unify_component(&field.value, &supplied.value, subst)?;
    }

    for field in actual {
        if field.required && !expected.iter().any(|other| other.key == field.key) {
            return Err(format!("unexpected map field `{}`", field.key));
        }
    }

    Ok(())
}
