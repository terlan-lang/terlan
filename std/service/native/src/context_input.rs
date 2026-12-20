//! Admission of explicit source context fixtures, without granting actor identity.
use terlan_runtime_abi::{native_record_fields, FromNativeValue, NativeAdapterError, NativeValue};
use terlan_service_foundation::{RequestContext, SourceIdentity, TraceContext};

fn error(message: impl std::fmt::Display) -> NativeAdapterError {
    NativeAdapterError::new("service.context", message.to_string(), 0)
}

fn read<'a, T: FromNativeValue<'a>>(value: &'a NativeValue) -> Result<T, NativeAdapterError> {
    T::from_native(value).map_err(error)
}

fn optional<T>(
    value: NativeValue,
    decode: impl FnOnce(NativeValue) -> Result<T, NativeAdapterError>,
) -> Result<Option<T>, NativeAdapterError> {
    if matches!(&value, NativeValue::Record { name, fields } if name == "None" && fields.is_empty())
    {
        return Ok(None);
    }
    let [value] = native_record_fields!(value, Some { value })?;
    decode(value).map(Some)
}

/// Decodes the source-visible subset. Service identity belongs to the host;
/// actor identity is cleared so a fixture cannot impersonate an executing actor.
pub fn context_from_descriptor(
    value: NativeValue,
    service: &str,
) -> Result<Option<RequestContext>, NativeAdapterError> {
    optional(value, |value| {
        let [request_id, connection_id, route_id, handler_id, release_id, actor_id, source, trace, deadline] =
            native_record_fields!(
                value,
                RequestContext {
                    request_id,
                    connection_id,
                    route_id,
                    handler_id,
                    release_id,
                    actor_id,
                    source,
                    trace,
                    deadline
                }
            )?;
        let _: Option<String> = read(&actor_id)?;
        let [module_name, function_name, file, line] = native_record_fields!(
            source,
            Source {
                module_name,
                function_name,
                file,
                line
            }
        )?;
        let line =
            u32::try_from(read::<i64>(&line)?).map_err(|_| error("source line is outside u32"))?;
        let source = SourceIdentity {
            module: read(&module_name)?,
            function: read(&function_name)?,
            file: read(&file)?,
            line,
        };
        let trace = optional(trace, |value| {
            let [trace_id, parent_span_id, sampled] = native_record_fields!(
                value,
                Trace {
                    trace_id,
                    parent_span_id,
                    sampled
                }
            )?;
            let flags = if read::<bool>(&sampled)? { "01" } else { "00" };
            TraceContext::parse_traceparent(&format!(
                "00-{}-{}-{flags}",
                read::<String>(&trace_id)?,
                read::<String>(&parent_span_id)?
            ))
            .map_err(error)
        })?;
        let deadline_ns = optional(deadline, |value| {
            let [monotonic_ns] = native_record_fields!(value, Deadline { monotonic_ns })?;
            let value: i64 = read(&monotonic_ns)?;
            if value < 0 {
                return Err(error("negative monotonic deadline"));
            }
            Ok(value)
        })?;
        Ok(RequestContext {
            service: service.into(),
            request_id: read(&request_id)?,
            connection_id: read(&connection_id)?,
            route_id: read(&route_id)?,
            handler_id: read(&handler_id)?,
            release_id: read(&release_id)?,
            actor_id: None,
            source,
            trace,
            deadline_ns,
        })
    })
}
