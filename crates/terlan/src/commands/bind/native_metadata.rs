//! Function tables shared by the C and C++ native adapter manifests.

use std::collections::BTreeMap;
use terlan_runtime_abi::{BoundaryError, ErrorDomain};

/// One exported operation, including the receiver in its public arity.
pub(super) struct Export<'a> {
    pub module: &'a str,
    pub name: &'a str,
    pub operation: &'a str,
    pub arity: usize,
    pub returns: &'a str,
    pub blocking: &'a str,
    pub resource: &'a str,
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
            "[functions.{key:?}]\noperation = {:?}\narity = {}\nreturns = {:?}\nblocking = {:?}\nresource = {:?}\n\n",
            export.operation, export.arity, export.returns, export.blocking, export.resource
        ));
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
    arity: usize,
    returns: &str,
) -> Result<(), BoundaryError> {
    if dispose_role != dispose_policy || (dispose_role && (arity != 1 || returns != "Unit")) {
        return Err(BoundaryError::message(
            ErrorDomain::CommandExecution,
            "validate native release",
            format!("error[native_bindgen.release_contract]: operation `{operation}` requires matching `dispose` role and `dispose_handle` policy, one handle argument and a Unit result"),
        ));
    }
    Ok(())
}
