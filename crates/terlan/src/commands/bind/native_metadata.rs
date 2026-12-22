//! Function tables shared by the C and C++ native adapter manifests.

use std::collections::BTreeMap;
use terlan_runtime_abi::{BoundaryError, ErrorDomain};

/// A process helper has one VM routing key. Select it from the actual
/// worker operations before writing any package files. Composed functions
/// never cross this boundary and cannot decide where a handle is released.
pub(super) fn helper_environment<'a>(
    package: &str,
    mut operations: impl Iterator<Item = &'a str>,
) -> Result<String, BoundaryError> {
    use crate::terlan_native_boundary::provider::{
        package_helper_environment, package_operation_namespace,
    };
    let Some(first) = operations.next() else {
        return package_helper_environment(package);
    };
    let namespace = package_operation_namespace(first)?;
    for operation in operations {
        if package_operation_namespace(operation)? != namespace {
            return Err(BoundaryError::message(
                ErrorDomain::CommandExecution,
                "resolve native helper",
                format!("error[native_helper_namespace]: package `{package}` has one worker but operations `{first}` and `{operation}` select different namespaces"),
            ));
        }
    }
    package_helper_environment(namespace)
}

/// Concrete wire identity and source visibility of a worker release operation.
/// A public wrapper importing a sibling resource is not its private owner.
pub(super) struct Release<'a> {
    pub owner: &'a str,
    pub name: &'a str,
    pub public: bool,
}

/// One exported operation, including the receiver in its public arity.
pub(super) struct Export<'a> {
    pub module: &'a str,
    pub name: &'a str,
    pub operation: &'a str,
    pub arity: usize,
    pub returns: &'a str,
    pub blocking: &'a str,
    pub resource: &'a str,
    pub release: Option<Release<'a>>,
}

/// Preserve existing keys wherever possible. Both generators require globally
/// unique operations, which distinguish even type-only overloads in any order.
pub(super) fn append_functions<'a>(
    metadata: &mut String,
    exports: impl Iterator<Item = Export<'a>> + Clone,
) -> Result<(), BoundaryError> {
    let mut names = BTreeMap::new();
    let mut signatures = BTreeMap::new();
    for export in exports.clone() {
        let name = (export.module, export.name);
        *names.entry(name).or_insert(0_usize) += 1;
        *signatures.entry((name, export.arity)).or_insert(0_usize) += 1;
    }
    for export in exports {
        let name = (export.module, export.name);
        let mut key = format!("{}.{}", export.module, export.name);
        if names[&name] > 1 {
            key.push_str(&format!("/{}", export.arity));
            if signatures[&(name, export.arity)] > 1 {
                key.push_str(&format!("/{}", export.operation));
            }
        }
        metadata.push_str(&format!(
            "[functions.{key:?}]\noperation = {:?}\narity = {}\nreturns = {:?}\nblocking = {:?}\nresource = {:?}\n",
            export.operation, export.arity, export.returns, export.blocking, export.resource
        ));
        if let Some(release) = export.release {
            let input = format!("{}.{}", release.owner, release.name);
            let visibility = if release.public { "public" } else { "private" };
            metadata.push_str(&format!(
                "owned_input = {input:?}\nvisibility = {visibility:?}\n"
            ));
        } else if export.resource == "dispose_handle" {
            return Err(BoundaryError::message(
                ErrorDomain::CommandExecution,
                "resolve native release",
                format!("error[native_bindgen.release_contract]: operation `{}` has no concrete owned handle type", export.operation),
            ));
        }
        metadata.push('\n');
    }
    toml::from_str::<toml::Table>(metadata)
        .map(|_| ())
        .map_err(|error| {
            BoundaryError::sourced(
                ErrorDomain::CommandExecution,
                "native_bindgen.invalid_metadata",
                "generate native bindings",
                format!("invalid generated terlan-native.toml: {error}"),
                error,
            )
        })
}

/// Worker dispatch follows the role while the consumer reads the resource
/// policy. A release must mean the same thing on both sides of the boundary.
pub(super) fn validate_release(
    operation: &str,
    dispose_role: bool,
    dispose_policy: bool,
    direct_handle: bool,
    returns: &str,
) -> Result<(), BoundaryError> {
    if dispose_role != dispose_policy || (dispose_role && (!direct_handle || returns != "Unit")) {
        return Err(BoundaryError::message(
            ErrorDomain::CommandExecution,
            "validate native release",
            format!("error[native_bindgen.release_contract]: operation `{operation}` requires matching `dispose` role and `dispose_handle` policy, one required unmodified worker handle and a Unit result"),
        ));
    }
    Ok(())
}
