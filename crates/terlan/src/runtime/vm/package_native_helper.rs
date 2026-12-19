//! Synchronous client for package-owned native helper processes.

#[cfg(test)]
#[path = "package_native_helper_test.rs"]
#[cfg(test)]
mod package_native_helper_test;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod accelerator;
#[path = "package_native_helper/capability.rs"]
mod capability;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use accelerator::accelerator_resource_handles;
#[path = "package_native_helper/cluster.rs"]
mod cluster;
mod descriptor;
#[path = "package_native_helper/direct_std.rs"]
mod direct_std;
#[path = "package_native_helper/distributed_state.rs"]
mod distributed_state;
mod distributed_storage;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod execution;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod http_testing;
#[path = "package_native_helper/model_sync.rs"]
mod model_sync;
mod owned_native_dispatch;
#[path = "package_native_helper/persistent_actor.rs"]
mod persistent_actor;
mod postgres;
mod postgres_dispatch;
mod postgres_transport;
mod resource_projection;
mod resource_transport;
pub(crate) use owned_native_dispatch::VmOwnedNativeDispatcher;
#[cfg(test)]
mod crypto_test;
#[cfg(test)]
#[path = "package_native_helper/encoding_test.rs"]
mod encoding_test;

#[cfg(test)]
#[path = "package_native_helper/clock_test.rs"]
mod clock_test;
#[cfg(test)]
mod http_channel_value_test;
mod scheduling;
#[cfg(test)]
pub(crate) mod source_test_support;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
mod storage_transport;
mod test_fixtures;
mod value_package;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use execution::execute_call;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use storage_transport::VmStorageBinding;
#[path = "package_native_helper/helper_process.rs"]
mod helper_process;
mod legacy_reply;
mod transport;
#[cfg(test)]
mod transport_test;
use helper_process::VmPackageNativeHelper;
#[cfg(any(
    test,
    all(not(feature = "serve-runtime-bin"), feature = "postgres-libpq")
))]
mod sql;
mod sql_values;
#[path = "package_native_helper/support.rs"]
mod support;
use support::*;

use std::collections::{BTreeMap, HashSet};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::accelerator_contract::{
    AcceleratorAddressSpace, AcceleratorResourceClass, AcceleratorResourceHandle,
    AcceleratorResourceId, AcceleratorResourcePrincipal, AcceleratorResourceRole,
};
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use crate::runtime::native_image::control::TvmTransitionOperation;
use crate::runtime::vm::native_exchange::{NativeExchangeBroker, NativeExchangeToken};
use crate::terlan_native_boundary::resource::ResourceStore;

use super::pure_native::PureNativeCapabilityRequest;
#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
use super::pure_native::{PureNativeExecution, PureNativeExecutionShard};
use super::{ReplValue, VmRuntimeError, VmRuntimeResult};

/// Package helpers isolated by compiler-native operation namespace.
#[derive(Default)]
pub(crate) struct VmPackageNativeHelpers {
    helpers: BTreeMap<String, VmPackageNativeHelper>,
    helper_paths: BTreeMap<String, std::ffi::OsString>,
    exchanges: NativeExchangeBroker,
    direct_std_resources: ResourceStore,
    cluster: cluster::VmClusterRuntime,
    distributed_state: distributed_state::VmDistributedStateRuntime,
    model_sync: model_sync::VmModelSyncRuntime,
    persistent_actor: persistent_actor::VmPersistentActorRuntime,
    scheduling: scheduling::VmSchedulingRuntime,
    distributed_storage: distributed_storage::VmDistributedStorageRuntime,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    storage_workers: storage_transport::VmStorageWorkers,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pending_io: execution::PendingIo,
    postgres: postgres::Adapter,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    postgres_workers: postgres_transport::Workers<postgres_transport::Continuation>,
    test_fixtures: bool,
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    program_arguments: Vec<String>,
}

impl VmPackageNativeHelpers {
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Starts explicitly authorized storage workers before entering generated code.
    pub(crate) fn configure_storage(
        &mut self,
        bindings: &[VmStorageBinding],
    ) -> VmRuntimeResult<()> {
        if !self.storage_workers.is_empty() {
            return Err(
                "error[vm.distributed_storage.binding]: storage is already configured".into(),
            );
        }
        self.storage_workers = storage_transport::VmStorageWorkers::start_installed(bindings)?;
        self.distributed_storage.bind(
            bindings
                .iter()
                .map(|binding| (binding.name.clone(), binding.expected_identity)),
        );
        Ok(())
    }
    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    /// Builds one helper set with immutable arguments owned by this VM run.
    pub(crate) fn with_program_arguments(program_arguments: Vec<String>) -> Self {
        let mut helpers = Self::default();
        helpers.program_arguments = program_arguments;
        helpers
    }

    #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
    pub(crate) fn from_helper_environment(
        bindings: &[(String, std::path::PathBuf)],
    ) -> VmRuntimeResult<Self> {
        let mut helpers = Self::default();
        helpers.test_fixtures = true;
        for (environment, path) in bindings {
            let namespace = helper_environment_namespace(environment)?;
            if helpers
                .helper_paths
                .insert(namespace.clone(), path.as_os_str().to_os_string())
                .is_some()
            {
                return Err(format!(
                    "error[native_helper_namespace]: duplicate helper binding for namespace `{namespace}`"
                ).into());
            }
        }
        Ok(helpers)
    }

    pub(crate) fn call(
        &mut self,
        owner_process_id: u64,
        request: &PureNativeCapabilityRequest,
        admitted_atoms: &[String],
    ) -> VmRuntimeResult<ReplValue> {
        let namespace = package_operation_namespace(&request.operation)?;
        if let Some(binding) = value_package::binding(&request.operation) {
            return value_package::call(binding, request);
        }
        if request.operation.starts_with("std.test.fixture.") {
            return test_fixtures::call(self.test_fixtures, request);
        }
        if request.operation.starts_with("std.vm.fault.")
            || request.operation.starts_with("std.vm.scheduler.")
        {
            return self.scheduling.call(owner_process_id, request);
        }
        if request.operation.starts_with("std.vm.distributed_storage.") {
            return self.distributed_storage.call(
                owner_process_id,
                request,
                admitted_atoms,
                &mut self.distributed_state,
            );
        }
        if request.operation.starts_with("std.vm.distributed_state.") {
            return self.distributed_state.call(owner_process_id, request);
        }
        if request.operation.starts_with("std.vm.model_sync.") {
            return self.model_sync.call(owner_process_id, request);
        }
        if request.operation.starts_with("std.vm.persistent_actor.") {
            return self.persistent_actor.call(owner_process_id, request);
        }
        if request.operation.starts_with("std.vm.cluster.") {
            return self
                .cluster
                .call_with_atoms(owner_process_id, request, admitted_atoms);
        }
        if direct_std::supports(&request.operation) {
            return direct_std::call(&mut self.direct_std_resources, owner_process_id, request);
        }
        let mut routed = request.clone();
        let mut claims = Vec::<NativeExchangeToken>::new();
        if let Some(arguments) = routed.package_arguments.as_mut() {
            for argument in arguments.iter_mut() {
                let ReplValue::Bytes(bytes) = argument else {
                    continue;
                };
                if let Some((token, packet)) = self
                    .exchanges
                    .claim_tensor_packet(bytes, owner_process_id, namespace)
                    .map_err(native_exchange_error)?
                {
                    *argument = ReplValue::Bytes(packet.into());
                    claims.push(token);
                }
            }
        }
        if !self.helpers.contains_key(namespace) {
            let helper = match self.helper_paths.get(namespace) {
                Some(path) => VmPackageNativeHelper::spawn(path)?,
                None => VmPackageNativeHelper::from_environment(namespace).map_err(|error| {
                    format!(
                        "{error}; error[native_helper_operation]: operation `{}` requires namespace `{namespace}`",
                        request.operation
                    )
                })?,
            };
            self.helpers.insert(namespace.to_string(), helper);
        }
        let result = self
            .helpers
            .get_mut(namespace)
            .expect("helper was inserted for the requested namespace")
            .call(&routed);
        for claim in claims {
            self.exchanges
                .close_claim(claim)
                .map_err(native_exchange_error)?;
        }
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.exchanges.close_producer(namespace);
                return Err(error);
            }
        };
        if !request.operation.ends_with(".export_tensor_packet") {
            return Ok(value);
        }
        let consumer = request
            .package_arguments
            .as_ref()
            .and_then(|arguments| arguments.last())
            .and_then(|argument| match argument {
                ReplValue::String(value) => Some(value.as_str()),
                _ => None,
            })
            .ok_or_else(|| {
                "error[native_exchange.consumer]: tensor packet export requires a final consumer namespace String"
                    .to_string()
            })?;
        let ReplValue::Bytes(packet) = value else {
            return Err(
                "error[native_exchange.payload]: tensor packet export did not return Bytes".into(),
            );
        };
        Ok(self
            .exchanges
            .publish_tensor_packet(owner_process_id, namespace, consumer, &packet)
            .map(|token| ReplValue::Bytes(token.into()))
            .map_err(native_exchange_error)?)
    }

    /// Releases every helper resource owned by a completed or cancelled actor.
    pub(crate) fn close_owner(&mut self, owner_process_id: u64) {
        #[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
        {
            self.storage_workers.cancel_owner(owner_process_id);
            self.pending_io.close(owner_process_id);
            self.postgres_workers.close_owner(owner_process_id);
        }
        self.postgres.close_owner(owner_process_id);
        self.exchanges.close_owner(owner_process_id);
        self.direct_std_resources.dispose_owner(owner_process_id);
        self.cluster.close_owner(owner_process_id);
        self.distributed_state.close_owner(owner_process_id);
        self.model_sync.close_owner(owner_process_id);
        self.persistent_actor.close_owner(owner_process_id);
        self.scheduling.close_owner(owner_process_id);
        self.distributed_storage.close_owner(owner_process_id);
    }
}

impl Drop for VmPackageNativeHelpers {
    fn drop(&mut self) {
        self.exchanges.shutdown();
    }
}

fn native_exchange_error(
    error: crate::runtime::vm::native_exchange::NativeExchangeError,
) -> String {
    format!("error[{}]: {}", error.code(), error.message())
}

fn package_operation_namespace(operation: &str) -> VmRuntimeResult<&str> {
    let namespace = operation.split_once('.').map(|(value, _)| value).ok_or_else(|| {
        format!(
            "error[native_helper_namespace]: package-native operation `{operation}` has no namespace"
        )
    })?;
    let mut chars = namespace.chars();
    let valid_start = chars.next().is_some_and(|value| value.is_ascii_lowercase());
    let valid_rest =
        chars.all(|value| value.is_ascii_lowercase() || value.is_ascii_digit() || value == '_');
    if !valid_start || !valid_rest {
        return Err(format!(
            "error[native_helper_namespace]: package-native operation `{operation}` has noncanonical namespace `{namespace}`"
        ).into());
    }
    Ok(namespace)
}

fn package_helper_environment(namespace: &str) -> VmRuntimeResult<String> {
    if package_operation_namespace(&format!("{namespace}.probe"))? != namespace {
        return Err(format!(
            "error[native_helper_namespace]: package namespace `{namespace}` is not canonical"
        )
        .into());
    }
    Ok(format!(
        "TERLAN_{}_NATIVE_BOUNDARY_HELPER_PATH",
        namespace.to_ascii_uppercase()
    ))
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn helper_environment_namespace(environment: &str) -> VmRuntimeResult<String> {
    let namespace = environment
        .strip_prefix("TERLAN_")
        .and_then(|value| value.strip_suffix("_NATIVE_BOUNDARY_HELPER_PATH"))
        .ok_or_else(|| {
            format!(
                "error[native_helper_namespace]: helper environment `{environment}` is not namespaced"
            )
        })?;
    if namespace.is_empty()
        || !namespace
            .chars()
            .all(|value| value.is_ascii_uppercase() || value.is_ascii_digit() || value == '_')
    {
        return Err(format!(
            "error[native_helper_namespace]: helper environment `{environment}` is not canonical"
        )
        .into());
    }
    Ok(namespace.to_ascii_lowercase())
}

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
pub(crate) use capability::dispatch_vm_capability;
pub(crate) use capability::dispatch_vm_capability_with_program_arguments;

#[cfg(any(test, not(feature = "serve-runtime-bin"), feature = "native-codegen"))]
fn cancel_with_error(
    shard: &mut PureNativeExecutionShard,
    owner: crate::runtime::vm::process::VmProcessId,
    error: impl Into<String>,
) -> VmRuntimeResult<ReplValue> {
    let error = error.into();
    match shard.cancel_call(owner, error.clone()) {
        Ok(()) => Err(error.into()),
        Err(cleanup) => Err(format!("{error}; error[execution_shard.cleanup]: {cleanup}").into()),
    }
}

fn encode_argument(value: &ReplValue) -> VmRuntimeResult<String> {
    if let ReplValue::List(values) = value {
        if let Some(encoded) = encode_nullable_list(values)? {
            return Ok(encoded);
        }
        if !values.is_empty()
            && values
                .iter()
                .all(|value| matches!(value, ReplValue::Record { fields, .. } if is_native_handle(fields)))
        {
            let handles = values
                .iter()
                .map(|value| {
                    let ReplValue::Record { fields, .. } = value else {
                        unreachable!("native resource list shape was checked");
                    };
                    encode_native_handle(fields)
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(format!("lh:{}", handles.join(",")));
        }
    }
    match value {
        ReplValue::Int(value) => Ok(format!("i:{value}")),
        ReplValue::Float(value) => value
            .parse::<f64>()
            .map(|value| format!("f:{value}"))
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_argument]: {error}"))
            }),
        ReplValue::Bool(value) => Ok(format!("b:{value}")),
        ReplValue::String(value) => Ok(format!("s:{}", STANDARD.encode(value.as_bytes()))),
        ReplValue::StringBytes(value) => Ok(format!("s:{}", STANDARD.encode(value))),
        ReplValue::Bytes(value) => Ok(format!("x:{}", STANDARD.encode(value))),
        ReplValue::Atom(value) => Ok(format!("a:{}", STANDARD.encode(value.as_bytes()))),
        ReplValue::List(values) if values.is_empty() => Ok("ls:".to_string()),
        ReplValue::List(rows)
            if rows.iter().all(|row| {
                matches!(
                    row,
                    ReplValue::List(values)
                        if values.iter().all(|value| {
                            matches!(value, ReplValue::String(_) | ReplValue::StringBytes(_))
                        })
                )
            }) =>
        {
            let rows = rows
                .iter()
                .map(|row| {
                    let ReplValue::List(values) = row else {
                        unreachable!("nested list shape was checked");
                    };
                    let encoded = values
                        .iter()
                        .map(|value| match value {
                            ReplValue::String(value) => STANDARD.encode(value.as_bytes()),
                            ReplValue::StringBytes(value) => STANDARD.encode(value),
                            _ => unreachable!("nested string shape was checked"),
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    STANDARD.encode(format!("{}|{encoded}", values.len()))
                })
                .collect::<Vec<_>>()
                .join(",");
            Ok(format!("lss:{rows}"))
        }
        ReplValue::List(values)
            if values
                .iter()
                .all(|value| matches!(value, ReplValue::Int(_))) =>
        {
            Ok(format!(
                "li:{}",
                values
                    .iter()
                    .map(|value| match value {
                        ReplValue::Int(value) => value.to_string(),
                        _ => unreachable!("list shape was checked"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        }
        ReplValue::List(values)
            if values
                .iter()
                .all(|value| matches!(value, ReplValue::Float(_))) =>
        {
            Ok(format!(
                "lf:{}",
                values
                    .iter()
                    .map(|value| match value {
                        ReplValue::Float(value) => value.as_str(),
                        _ => unreachable!("list shape was checked"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        }
        ReplValue::List(values)
            if values
                .iter()
                .all(|value| matches!(value, ReplValue::Bool(_))) =>
        {
            Ok(format!(
                "lb:{}",
                values
                    .iter()
                    .map(|value| match value {
                        ReplValue::Bool(value) => value.to_string(),
                        _ => unreachable!("list shape was checked"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        }
        ReplValue::List(values)
            if values
                .iter()
                .all(|value| matches!(value, ReplValue::String(_) | ReplValue::StringBytes(_))) =>
        {
            Ok(format!(
                "ls:{}",
                values
                    .iter()
                    .map(|value| match value {
                        ReplValue::String(value) => STANDARD.encode(value.as_bytes()),
                        ReplValue::StringBytes(value) => STANDARD.encode(value),
                        _ => unreachable!("list shape was checked"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        }
        ReplValue::Record { name, fields } => encode_record(name, fields),
        unsupported => Err(format!(
            "error[native_helper_argument]: unsupported package argument {unsupported:?}"
        )
        .into()),
    }
}

/// Encodes one canonical managed `List[Option[T]]` when its payload is primitive.
fn encode_nullable_list(values: &[ReplValue]) -> VmRuntimeResult<Option<String>> {
    let mut kind = None;
    let mut encoded = Vec::with_capacity(values.len());
    for value in values {
        let ReplValue::Record { name, fields } = value else {
            return Ok(None);
        };
        match (name.as_str(), fields.as_slice()) {
            ("None", []) => encoded.push("n".to_string()),
            ("Some", [(field, value)]) if field == "value" => {
                let (next_kind, value) = encode_nullable_value(value)?;
                if kind.is_some_and(|kind| kind != next_kind) {
                    return Err(
                        "error[native_helper_argument]: nullable list mixes payload types".into(),
                    );
                }
                kind = Some(next_kind);
                encoded.push(value);
            }
            _ => return Ok(None),
        }
    }
    let Some(kind) = kind else {
        return Ok((!values.is_empty()).then(|| format!("lon:{}", values.len())));
    };
    Ok(Some(format!("{}:{}", kind.prefix(), encoded.join(","))))
}

/// Primitive payload families accepted by the package-helper nullable protocol.
#[derive(Clone, Copy, Eq, PartialEq)]
enum NullableKind {
    String,
    Int,
    Float,
    Bool,
}

impl NullableKind {
    /// Returns the established helper-protocol prefix for this payload family.
    fn prefix(self) -> &'static str {
        match self {
            Self::String => "los",
            Self::Int => "loi",
            Self::Float => "lof",
            Self::Bool => "lob",
        }
    }
}

/// Encodes one present primitive payload with its nullable element tag.
fn encode_nullable_value(value: &ReplValue) -> VmRuntimeResult<(NullableKind, String)> {
    match value {
        ReplValue::String(value) => Ok((
            NullableKind::String,
            format!("s{}", STANDARD.encode(value.as_bytes())),
        )),
        ReplValue::StringBytes(value) => {
            Ok((NullableKind::String, format!("s{}", STANDARD.encode(value))))
        }
        ReplValue::Int(value) => Ok((NullableKind::Int, format!("v{value}"))),
        ReplValue::Float(value) => Ok((NullableKind::Float, format!("v{value}"))),
        ReplValue::Bool(value) => Ok((NullableKind::Bool, format!("v{value}"))),
        unsupported => Err(format!(
            "error[native_helper_argument]: unsupported nullable payload {unsupported:?}"
        )
        .into()),
    }
}

fn encode_record(name: &str, fields: &[(String, ReplValue)]) -> VmRuntimeResult<String> {
    if is_native_handle(fields) {
        return Ok(format!("h:{}", encode_native_handle(fields)?));
    }
    let encoded_fields = fields
        .iter()
        .map(|(field, value)| {
            let value = match value {
                ReplValue::Int(value) => format!("i:{value}"),
                ReplValue::Float(value) => format!("f:{value}"),
                ReplValue::Bool(value) => format!("b:{value}"),
                _ => {
                    return Err(format!(
                        "error[native_helper_argument]: record field `{field}` is not primitive"
                    )
                    .into())
                }
            };
            Ok(format!("{}:{value}", STANDARD.encode(field.as_bytes())))
        })
        .collect::<VmRuntimeResult<Vec<_>>>()?
        .join(",");
    Ok(format!(
        "r:{}:{encoded_fields}",
        STANDARD.encode(name.as_bytes())
    ))
}

/// Returns whether a record contains the complete native resource identity.
fn is_native_handle(fields: &[(String, ReplValue)]) -> bool {
    let field_names = fields
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<HashSet<_>>();
    [
        "$native_owner",
        "$native_id",
        "$native_generation",
        "$native_type",
    ]
    .iter()
    .all(|name| field_names.contains(name))
}

/// Encodes one validated native resource without the scalar/list wire prefix.
fn encode_native_handle(fields: &[(String, ReplValue)]) -> VmRuntimeResult<String> {
    let text = |name: &str| match fields.iter().find(|(field, _)| field == name) {
        Some((_, ReplValue::String(value))) => Ok(value.as_str()),
        _ => Err(format!(
            "error[native_helper_argument]: resource field `{name}` is invalid"
        )),
    };
    let integer = |name: &str| match fields.iter().find(|(field, _)| field == name) {
        Some((_, ReplValue::Int(value))) => u64::try_from(*value).map_err(|_| {
            format!("error[native_helper_argument]: resource field `{name}` is invalid")
        }),
        _ => Err(format!(
            "error[native_helper_argument]: resource field `{name}` is invalid"
        )),
    };
    Ok(format!(
        "{}:{}:{}:{}",
        STANDARD.encode(text("$native_owner")?.as_bytes()),
        integer("$native_id")?,
        integer("$native_generation")?,
        STANDARD.encode(text("$native_type")?.as_bytes())
    ))
}

fn decode_reply(line: &str, expected_request_id: u64) -> VmRuntimeResult<ReplValue> {
    let fields = line.split_whitespace().collect::<Vec<_>>();
    let ["reply", request_id, "1", payload @ ..] = fields.as_slice() else {
        return Err(
            format!("error[native_helper_protocol]: malformed helper reply `{line}`").into(),
        );
    };
    let request_id = request_id
        .parse::<u64>()
        .map_err(|error| format!("error[native_helper_protocol]: {error}"))?;
    if request_id != expected_request_id {
        return Err(format!(
            "error[native_helper_protocol]: helper replied to request {request_id}, expected {expected_request_id}"
        ).into());
    }
    decode_payload(payload)
}

fn decode_payload(fields: &[&str]) -> VmRuntimeResult<ReplValue> {
    match fields {
        ["ok_unit"] => Ok(ReplValue::Unit),
        ["ok_int", value] => value.parse::<i64>().map(ReplValue::Int).map_err(|error| {
            VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
        }),
        ["ok_float", value] => value
            .parse::<f64>()
            .map(|value| ReplValue::Float(value.to_string()))
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["ok_bool", value] => value.parse::<bool>().map(ReplValue::Bool).map_err(|error| {
            VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
        }),
        ["ok_atom", value] => decode_text(value).map(ReplValue::Atom),
        ["ok_string", value] => decode_text(value).map(ReplValue::String),
        ["ok_bytes"] => Ok(ReplValue::Bytes(Vec::new().into())),
        ["ok_bytes", value] => legacy_reply::decode_bytes(value),
        ["ok_ints"] => Ok(ReplValue::List(Vec::new())),
        ["ok_ints", values] => parse_list(values, |value| value.parse::<i64>().map(ReplValue::Int)),
        ["ok_floats"] => Ok(ReplValue::List(Vec::new())),
        ["ok_floats", values] => parse_list(values, |value| {
            value
                .parse::<f64>()
                .map(|value| ReplValue::Float(value.to_string()))
        }),
        ["ok_bools"] => Ok(ReplValue::List(Vec::new())),
        ["ok_bools", values] => {
            parse_list(values, |value| value.parse::<bool>().map(ReplValue::Bool))
        }
        ["ok_strings"] => Ok(ReplValue::List(Vec::new())),
        ["ok_strings", values] => values
            .split(',')
            .map(|value| decode_text(value).map(ReplValue::String))
            .collect::<Result<Vec<_>, _>>()
            .map(ReplValue::List),
        ["ok_schema"] => Ok(ReplValue::List(Vec::new())),
        ["ok_schema", values] => decode_schema_entries(values).map(ReplValue::List),
        ["ok_record", name, fields] => Ok(ReplValue::Record {
            name: decode_text(name)?,
            fields: decode_record_fields(fields)?,
        }),
        ["ok_handle", owner, id, generation, type_name] => {
            decode_handle(owner, id, generation, type_name)
        }
        ["ok_none"] => Ok(ReplValue::Record {
            name: "None".to_string(),
            fields: Vec::new(),
        }),
        ["ok_some_handle", owner, id, generation, type_name] => {
            decode_handle(owner, id, generation, type_name).map(|value| ReplValue::Record {
                name: "Some".to_string(),
                fields: vec![("value".to_string(), value)],
            })
        }
        ["ok_some_int", value] => value
            .parse::<i64>()
            .map(ReplValue::Int)
            .map(option_some)
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["ok_handles"] => Ok(ReplValue::List(Vec::new())),
        ["ok_handles", handles] => decode_handles(handles).map(ReplValue::List),
        ["ok_tuple_handles", handles] => decode_handles(handles).map(ReplValue::Tuple),
        ["result_ok_unit"] => Ok(result_ok(ReplValue::Unit)),
        ["result_ok_int", value] => value
            .parse::<i64>()
            .map(ReplValue::Int)
            .map(result_ok)
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["result_ok_float", value] => value
            .parse::<f64>()
            .map(|value| ReplValue::Float(value.to_string()))
            .map(result_ok)
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["result_ok_bool", value] => value
            .parse::<bool>()
            .map(ReplValue::Bool)
            .map(result_ok)
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["result_ok_string", value] => decode_text(value).map(ReplValue::String).map(result_ok),
        ["result_ok_bytes"] => Ok(result_ok(ReplValue::Bytes(Vec::new().into()))),
        ["result_ok_bytes", value] => legacy_reply::decode_bytes(value).map(result_ok),
        ["result_ok_handle", owner, id, generation, type_name] => {
            decode_handle(owner, id, generation, type_name).map(result_ok)
        }
        ["result_ok_none"] => Ok(result_ok(option_none())),
        ["result_ok_some_int", value] => value
            .parse::<i64>()
            .map(ReplValue::Int)
            .map(option_some)
            .map(result_ok)
            .map_err(|error| {
                VmRuntimeError::message(format!("error[native_helper_protocol]: {error}"))
            }),
        ["result_ok_string_rows"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_string_rows", rows] => {
            decode_string_rows(rows).map(ReplValue::List).map(result_ok)
        }
        ["result_ok_int_rows"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_int_rows", rows] => decode_int_rows(rows).map(ReplValue::List).map(result_ok),
        ["result_ok_ints"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_ints", values] => {
            parse_list(values, |value| value.parse::<i64>().map(ReplValue::Int)).map(result_ok)
        }
        ["result_ok_floats"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_floats", values] => parse_list(values, |value| {
            value
                .parse::<f64>()
                .map(|value| ReplValue::Float(value.to_string()))
        })
        .map(result_ok),
        ["result_ok_bools"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_bools", values] => {
            parse_list(values, |value| value.parse::<bool>().map(ReplValue::Bool)).map(result_ok)
        }
        ["result_ok_strings"] => Ok(result_ok(ReplValue::List(Vec::new()))),
        ["result_ok_strings", values] => values
            .split(',')
            .map(|value| decode_text(value).map(ReplValue::String))
            .collect::<Result<Vec<_>, _>>()
            .map(ReplValue::List)
            .map(result_ok),
        ["result_err", code, message] => {
            Ok(result_error(decode_text(code)?, decode_text(message)?))
        }
        ["err", code, message] => {
            Err(format!("error[{}]: {}", decode_text(code)?, decode_text(message)?).into())
        }
        _ => Err(format!(
            "error[native_helper_protocol]: unsupported helper payload `{}`",
            fields.join(" ")
        )
        .into()),
    }
}

fn option_none() -> ReplValue {
    ReplValue::Record {
        name: "None".to_string(),
        fields: Vec::new(),
    }
}

fn option_some(value: ReplValue) -> ReplValue {
    ReplValue::Record {
        name: "Some".to_string(),
        fields: vec![("value".to_string(), value)],
    }
}

/// Decodes a comma-separated list of complete opaque resource identities.
fn decode_handles(value: &str) -> VmRuntimeResult<Vec<ReplValue>> {
    value
        .split(',')
        .map(|handle| {
            let fields = handle.split(':').collect::<Vec<_>>();
            let [owner, id, generation, type_name] = fields.as_slice() else {
                return Err("error[native_helper_protocol]: malformed handle list".into());
            };
            decode_handle(owner, id, generation, type_name)
        })
        .collect()
}

fn decode_schema_entries(value: &str) -> VmRuntimeResult<Vec<ReplValue>> {
    value
        .split(',')
        .map(|entry| {
            let (name, data_type) = entry.split_once(':').ok_or_else(|| {
                "error[native_helper_protocol]: malformed schema entry".to_string()
            })?;
            Ok(ReplValue::Record {
                name: "ColumnSchema".to_string(),
                fields: vec![
                    ("name".to_string(), ReplValue::String(decode_text(name)?)),
                    (
                        "data_type".to_string(),
                        ReplValue::String(decode_text(data_type)?),
                    ),
                ],
            })
        })
        .collect()
}

fn decode_handle(
    owner: &str,
    id: &str,
    generation: &str,
    type_name: &str,
) -> VmRuntimeResult<ReplValue> {
    let owner = decode_text(owner)?;
    let id = parse_u64(id)?;
    let generation = parse_u64(generation)?;
    let type_name = decode_text(type_name)?;
    Ok(ReplValue::Record {
        name: type_name
            .rsplit('.')
            .next()
            .unwrap_or(type_name.as_str())
            .to_string(),
        fields: vec![
            ("$native_owner".to_string(), ReplValue::String(owner)),
            (
                "$native_id".to_string(),
                ReplValue::Int(i64::try_from(id).map_err(|_| {
                    "error[native_helper_protocol]: handle id exceeds i64".to_string()
                })?),
            ),
            (
                "$native_generation".to_string(),
                ReplValue::Int(i64::try_from(generation).map_err(|_| {
                    "error[native_helper_protocol]: handle generation exceeds i64".to_string()
                })?),
            ),
            ("$native_type".to_string(), ReplValue::String(type_name)),
        ],
    })
}
