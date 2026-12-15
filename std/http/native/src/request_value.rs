//! Package-owned materialization of source-visible HTTP request values.

use crate::{RequestFieldProjection as Projection, RequestParts};
use terlan_runtime_abi::{
    native_record, native_record_fields, FromNativeValue, NativeAdapterError, NativeValue,
};
use terlan_service_native::context_descriptor;

/// Admits an in-memory source request without parsing a wire message or opening
/// body files. Context fixtures are decoded by the service package.
pub fn request_from_descriptor(
    value: NativeValue,
    service: &str,
) -> Result<RequestParts, NativeAdapterError> {
    let [method, path, params, body, query_string, headers, cookies, body_file_path, context] = native_record_fields!(
        value,
        Request {
            method,
            path,
            params,
            body,
            query_string,
            headers,
            cookies,
            body_file_path,
            context
        }
    )?;
    Ok(RequestParts {
        method: input(&method)?,
        path: input(&path)?,
        params: input_pairs(params)?,
        body: input(&body)?,
        query_string: input(&query_string)?,
        headers: input_pairs(headers)?,
        cookies: input(&cookies)?,
        body_file_path: input(&body_file_path)?,
        context: terlan_service_native::context_from_descriptor(context, service)?,
    })
}

fn input<'a, T: FromNativeValue<'a>>(value: &'a NativeValue) -> Result<T, NativeAdapterError> {
    T::from_native(value)
        .map_err(|error| NativeAdapterError::new("http.request", error.to_string(), 0))
}

fn input_pairs(value: NativeValue) -> Result<Vec<(String, String)>, NativeAdapterError> {
    let NativeValue::List(values) = value else {
        return Err(NativeAdapterError::new(
            "http.request",
            "expected pair list",
            0,
        ));
    };
    values
        .into_iter()
        .map(|value| {
            let NativeValue::Tuple(values) = value else {
                return Err(NativeAdapterError::new("http.request", "expected pair", 0));
            };
            let [key, value]: [NativeValue; 2] = values.try_into().map_err(|_| {
                NativeAdapterError::new("http.request", "expected two pair elements", 0)
            })?;
            Ok((input(&key)?, input(&value)?))
        })
        .collect()
}

/// Materializes the private source Request record. Unobserved fields keep their
/// ordinary empty values. Metadata precedence is selected by Terlan, not ingress.
pub fn request_descriptor(request: RequestParts, projection: Projection) -> NativeValue {
    let RequestParts {
        method,
        path,
        params,
        body,
        query_string,
        headers,
        cookies,
        body_file_path,
        context,
    } = request;
    let method = projected_string(projection, Projection::METHOD, method);
    let path = projected_string(projection, Projection::PATH, path);
    let params = projected_list(projection, Projection::PARAMS, params);
    let body = projected_string(projection, Projection::BODY, body);
    let query_string = projected_string(projection, Projection::QUERY_STRING, query_string);
    let headers = projected_list(projection, Projection::HEADERS, headers);
    let cookies = projected_list(projection, Projection::COOKIES, cookies);
    let body_file_path = projected_string(projection, Projection::BODY_FILE_PATH, body_file_path);
    let context = if projection.requires(Projection::CONTEXT) {
        context.map(context_descriptor)
    } else {
        None
    };
    native_record!(Request, { method, path, params, body, query_string, headers, cookies, body_file_path, context })
}

/// The source-visible request tuple used by pattern-head route handlers.
pub fn source_request_tuple(request: RequestParts) -> NativeValue {
    let query = terlan_net_native::query_pairs(&request.query_string);
    NativeValue::Tuple(vec![
        NativeValue::Atom("request".into()),
        request.method.into(),
        request.path.into(),
        string_map(request.params),
        request.body.into(),
        request.query_string.into(),
        string_map(query),
        string_map(request.headers),
        first_cookie_map(crate::parse_request_cookie_header(
            request
                .cookies
                .first()
                .map(String::as_str)
                .unwrap_or_default(),
        )),
        request.body_file_path.into(),
    ])
}

// Tuple pattern handlers retain their map-shaped public contract. Ordinary
// Request records carry raw query text and headers so Terlan owns header and pair
// precedence. The legacy tuple ABI still requires an eagerly materialized map.
fn first_cookie_map(mut cookies: Vec<(String, String)>) -> NativeValue {
    let mut names = std::collections::HashSet::new();
    cookies.retain(|(name, _)| names.insert(name.clone()));
    string_map(cookies)
}

fn projected_string(projection: Projection, field: usize, value: String) -> String {
    if projection.requires(field) {
        value
    } else {
        String::new()
    }
}

fn projected_list<T>(projection: Projection, field: usize, entries: Vec<T>) -> Vec<T> {
    if projection.requires(field) {
        entries
    } else {
        Vec::new()
    }
}

fn string_map(entries: Vec<(String, String)>) -> NativeValue {
    NativeValue::Map(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect(),
    )
}

#[cfg(test)]
#[path = "request_value_test.rs"]
mod tests;
