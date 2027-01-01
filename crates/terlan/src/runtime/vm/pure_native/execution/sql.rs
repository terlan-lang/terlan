//! Decode SQL operands after frame validation. A session is an actor-owned
//! native resource and must never cross the scalar parameter codec.
use super::*;
use crate::runtime::native_image::control::TVM_SQL_CAPABILITY_PREFIX_WORDS;
use crate::runtime::vm::pure_native::NativeImageBackend;

pub(super) fn decode(
    backend: &dyn NativeImageBackend,
    context: &PureNativeExecutionContext<'_>,
    arguments: &[i64],
    result_type: TvmBoundaryType,
) -> Result<PureNativeCapabilityRequest, String> {
    let decode_string = |index: usize, label: &str| {
        backend
            .decode_transition_value(context, &TvmBoundaryType::String, arguments[index])
            .and_then(|value| match value {
                ReplValue::String(value) => Ok(NativeBoundaryTerm::Text(value)),
                _ => Err(format!(
                    "error[pure_native_capability_argument]: expected SQL {label} String"
                )),
            })
    };
    let mut sql_arguments = (4..=8)
        .zip([
            "row type",
            "statement",
            "query kind",
            "transaction requirement",
            "cardinality",
        ])
        .map(|(index, label)| decode_string(index, label))
        .collect::<Result<Vec<_>, _>>()?;
    let projection_type = TvmBoundaryType::Managed(
        crate::runtime::native_image::managed::SemanticTypeId::from_canonical("List(String)")
            .map_err(|error| format!("error[pure_native_capability_argument]: {error}"))?
            .bytes(),
    );
    sql_arguments.push(
        backend
            .decode_transition_value(context, &projection_type, arguments[9])
            .and_then(|value| repl_value_to_boundary_term(value).map_err(String::from))?,
    );
    let parameter_count = usize::try_from(arguments[10]).map_err(|_| {
        "error[pure_native_capability_arguments]: SQL parameter count must be nonnegative"
            .to_string()
    })?;
    let targeted = arguments[0] == TVM_TARGETED_SQL_CAPABILITY_TAG;
    let mut package_arguments = None;
    for index in 0..parameter_count {
        let offset = TVM_SQL_CAPABILITY_PREFIX_WORDS + index * 4;
        let boundary_type = TvmBoundaryType::from_transition_words(&arguments[offset..offset + 3])?;
        if targeted && index == 0 {
            package_arguments = Some(vec![backend.decode_transition_value(
                context,
                &boundary_type,
                arguments[offset + 3],
            )?]);
            continue;
        }
        sql_arguments.push(
                    backend
                        .decode_transition_value(
                            context,
                            &boundary_type,
                            arguments[offset + 3],
                        )
                        .and_then(|value| repl_value_to_boundary_term(value).map_err(String::from))
                        .map_err(|error| {
                            format!(
                                "error[pure_native_capability_argument]: SQL parameter {} ({boundary_type:?}): {error}",
                                index + 1 - usize::from(targeted)
                            )
                        })?,
                );
    }
    Ok(PureNativeCapabilityRequest {
        capability: "postgres".to_string(),
        operation: if targeted {
            "std.db.postgres.typed_query".into()
        } else {
            "std.db.sql.query".into()
        },
        arguments: sql_arguments,
        package_arguments,
        result_type,
    })
}
