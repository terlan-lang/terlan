//! Public direct-native consumer for admitted self-hosted compiler ABI-1.

use crate::self_host_ir::BackendEnvelope;

/// Checked Rust-frontend Core module accepted by native equivalence checks.
pub type RustCoreModule = crate::terlan_typeck::CoreModule;

/// Canonical NativeIR identity produced independently from Rust Core and ABI-1.
#[derive(Clone, Debug, serde::Serialize)]
pub struct NativeIrEquivalenceReport {
    /// Canonically ordered lowered module names.
    pub modules: Vec<String>,
    /// NativeIR fingerprints produced from the Rust frontend's checked Core.
    pub rust_core_fingerprints: Vec<String>,
    /// NativeIR fingerprints produced from the self-hosted ABI-1 request.
    pub self_hosted_fingerprints: Vec<String>,
}

/// Failure while admitting self-hosted metadata or emitting a native application.
#[derive(Debug)]
pub struct NativeBackendError(terlan_runtime_abi::BoundaryError);

impl NativeBackendError {
    /// Returns the original diagnostic, including its code, operation and source.
    pub fn diagnostic(&self) -> &terlan_runtime_abi::BoundaryError {
        &self.0
    }
}

#[cfg(feature = "native-codegen")]
impl From<crate::compiler::native_ir::NativeIrError> for NativeBackendError {
    fn from(error: crate::compiler::native_ir::NativeIrError) -> Self {
        Self(error.into())
    }
}

#[cfg(feature = "native-codegen")]
impl From<terlan_runtime_abi::BoundaryError> for NativeBackendError {
    fn from(error: terlan_runtime_abi::BoundaryError) -> Self {
        Self(error)
    }
}

impl std::fmt::Display for NativeBackendError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for NativeBackendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

impl std::ops::Deref for NativeBackendError {
    type Target = str;
    fn deref(&self) -> &str {
        self.0.context()
    }
}

impl From<String> for NativeBackendError {
    fn from(message: String) -> Self {
        Self(terlan_runtime_abi::BoundaryError::message(
            terlan_runtime_abi::ErrorDomain::NativeIrEmission,
            "emit self-hosted native application",
            message,
        ))
    }
}

impl From<&str> for NativeBackendError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl From<NativeBackendError> for String {
    fn from(error: NativeBackendError) -> Self {
        error.to_string()
    }
}

#[cfg(feature = "native-codegen")]
fn validate_envelopes(envelopes: &[BackendEnvelope]) -> Result<(), NativeBackendError> {
    let Some(first) = envelopes.first() else {
        return Err("error[self-host.native-adapter.target]: application has no envelopes".into());
    };
    if envelopes
        .iter()
        .any(|envelope| envelope.target != first.target)
    {
        return Err((format!(
            "error[self-host.native-adapter.target]: application envelopes use mixed targets; expected `{}`",
            first.target,
        ))
        .into());
    }
    for envelope in envelopes {
        let diagnostics = crate::self_host_ir::validate(envelope);
        if !diagnostics.is_empty() {
            return Err((format!(
                "error[self-host.native-adapter.admission]: module `{}` failed ABI validation: {diagnostics:?}",
                envelope.module.name
            )).into());
        }
    }
    Ok(())
}

/// Requires Rust Core and self-hosted ABI-1 to produce identical canonical NativeIR.
///
/// This comparison intentionally happens before Cranelift. Native object bytes contain
/// format and toolchain details that are not compiler-semantic evidence; exact NativeIR
/// equality proves that both frontend paths submit the same request to Cranelift.
#[cfg(feature = "native-codegen")]
pub fn compare_native_ir(
    rust_cores: &[RustCoreModule],
    envelopes: &[BackendEnvelope],
) -> Result<NativeIrEquivalenceReport, NativeBackendError> {
    validate_envelopes(envelopes)?;
    if rust_cores.len() != envelopes.len() {
        return Err((format!(
            "error[self-host.native-equivalence.cardinality]: {} Rust Core modules cannot be compared with {} self-hosted envelopes",
            rust_cores.len(),
            envelopes.len(),
        ))
        .into());
    }
    let rust_references = rust_cores.iter().collect::<Vec<_>>();
    let rust_modules =
        crate::compiler::native_ir::NativeModule::lower_application(&rust_references)
            .map_err(|error| format!("error[self-host.native-equivalence.rust-core]: {error}"))?;
    let self_hosted_modules = crate::compiler::native_ir::lower_self_hosted_application(envelopes)
        .map_err(|error| {
            terlan_runtime_abi::BoundaryError::sourced(
                terlan_runtime_abi::ErrorDomain::NativeIrEmission,
                "self-host.native-equivalence.abi-1",
                "compare self-hosted NativeIR",
                format!("error[self-host.native-equivalence.abi-1]: {error}"),
                error,
            )
        })?;
    let rust_fingerprints = rust_modules
        .iter()
        .map(crate::compiler::native_ir::NativeModule::fingerprint_sha256)
        .collect::<Vec<_>>();
    let self_hosted_fingerprints = self_hosted_modules
        .iter()
        .map(crate::compiler::native_ir::NativeModule::fingerprint_sha256)
        .collect::<Vec<_>>();
    if rust_modules != self_hosted_modules {
        return Err((format!(
            "error[self-host.native-equivalence.mismatch]: Rust Core NativeIR {rust_fingerprints:?} differs from self-hosted ABI-1 NativeIR {self_hosted_fingerprints:?}",
        ))
        .into());
    }
    Ok(NativeIrEquivalenceReport {
        modules: rust_modules
            .iter()
            .map(|module| module.name.clone())
            .collect(),
        rust_core_fingerprints: rust_fingerprints,
        self_hosted_fingerprints,
    })
}

#[cfg(feature = "native-codegen")]
fn decode_actor_plan(
    envelope: &BackendEnvelope,
    actor_ir: &str,
) -> Result<crate::self_host_actor_ir::RuntimeActorPlan, NativeBackendError> {
    let document = crate::self_host_actor_ir::decode(actor_ir).map_err(|diagnostics| {
        format!(
            "error[self-host.native-adapter.actor-admission]: module `{}` failed actor IR validation: {diagnostics:?}",
            envelope.module.name
        )
    })?;
    for profile in &document.profiles {
        let function = envelope.module.functions.iter().find(|function| {
            function.module_name == profile.module_name
                && function.name == profile.callable_name
                && function.arity == profile.arity
        });
        let Some(function) = function else {
            return Err((format!(
                "error[self-host.native-adapter.actor-profile-owner]: profile `{}.{}/{}` is outside Core IR module `{}`",
                profile.module_name,
                profile.callable_name,
                profile.arity,
                envelope.module.name
            )).into());
        };
        if profile.runtime_owned != function.native_symbol.is_some() {
            return Err((format!(
                "error[self-host.native-adapter.actor-profile-provenance]: profile `{}.{}/{}` runtime ownership contradicts Core native-symbol provenance",
                profile.module_name, profile.callable_name, profile.arity
            )).into());
        }
    }
    crate::self_host_actor_ir::materialize(document).map_err(|diagnostics| {
        format!(
            "error[self-host.native-adapter.actor-materialization]: module `{}` failed actor IR materialization: {diagnostics:?}",
            envelope.module.name
        )
    }).map_err(NativeBackendError::from)
}

#[cfg(feature = "native-codegen")]
fn decode_typed_application(
    envelopes: &[BackendEnvelope],
    variant_irs: &[String],
    actor_irs: &[String],
) -> Result<
    (
        Vec<crate::self_host_actor_ir::RuntimeActorPlan>,
        crate::self_host_variant_ir::VariantCatalog,
    ),
    NativeBackendError,
> {
    if envelopes.len() != variant_irs.len() || envelopes.len() != actor_irs.len() {
        return Err((format!(
            "error[self-host.native-adapter.typed-application]: {} modules require matching variant and actor sidecars; found {} variant and {} actor sidecars",
            envelopes.len(),
            variant_irs.len(),
            actor_irs.len()
        )).into());
    }
    let catalogs = envelopes
        .iter()
        .zip(variant_irs)
        .map(|(envelope, variant_ir)| {
            crate::self_host_variant_ir::decode_catalog(variant_ir).map_err(|diagnostics| {
                format!(
                    "error[self-host.native-adapter.variant-admission]: module `{}` failed variant IR validation: {diagnostics:?}",
                    envelope.module.name
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let variants = crate::self_host_variant_ir::VariantCatalog::merge(catalogs).map_err(
        |diagnostics| {
            format!(
                "error[self-host.native-adapter.variant-merge]: application variant authority conflicts: {diagnostics:?}"
            )
        },
    )?;
    let plans = envelopes
        .iter()
        .zip(actor_irs)
        .map(|(envelope, actor_ir)| decode_actor_plan(envelope, actor_ir))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((plans, variants))
}

/// Emits one relocatable Cranelift object without returning to the Rust frontend.
#[cfg(feature = "native-codegen")]
pub fn emit_object(envelope: &BackendEnvelope) -> Result<Vec<u8>, NativeBackendError> {
    validate_envelopes(std::slice::from_ref(envelope))?;
    crate::compiler::native_ir::emit_self_hosted_envelope_object(envelope)
        .map_err(NativeBackendError::from)
}

/// Reports that NativeIR equivalence requires the native code-generation feature.
#[cfg(not(feature = "native-codegen"))]
pub fn compare_native_ir(
    _rust_cores: &[RustCoreModule],
    _envelopes: &[BackendEnvelope],
) -> Result<NativeIrEquivalenceReport, NativeBackendError> {
    Err(
        ("error[self-host.native-equivalence.feature]: native-codegen is disabled".to_string())
            .into(),
    )
}

/// Emits one actor-aware object after validating both Core IR and actor metadata.
#[cfg(feature = "native-codegen")]
pub fn emit_actor_object(
    envelope: &BackendEnvelope,
    actor_ir: &str,
) -> Result<Vec<u8>, NativeBackendError> {
    validate_envelopes(std::slice::from_ref(envelope))?;
    let plan = decode_actor_plan(envelope, actor_ir)?;
    crate::compiler::native_ir::emit_self_hosted_actor_envelope_object(envelope, plan)
        .map_err(NativeBackendError::from)
}

/// Emits one actor-aware object after admitting finite-sum and actor sidecars.
#[cfg(feature = "native-codegen")]
pub fn emit_typed_actor_object(
    envelope: &BackendEnvelope,
    variant_ir: &str,
    actor_ir: &str,
) -> Result<Vec<u8>, NativeBackendError> {
    validate_envelopes(std::slice::from_ref(envelope))?;
    let variants = crate::self_host_variant_ir::decode_catalog(variant_ir).map_err(|diagnostics| {
        format!(
            "error[self-host.native-adapter.variant-admission]: module `{}` failed variant IR validation: {diagnostics:?}",
            envelope.module.name
        )
    })?;
    let plan = decode_actor_plan(envelope, actor_ir)?;
    crate::compiler::native_ir::emit_self_hosted_typed_actor_envelope_object(
        envelope, plan, variants,
    )
    .map_err(NativeBackendError::from)
}

/// Emits one application object from an ordered, structurally admitted module closure.
#[cfg(feature = "native-codegen")]
pub fn emit_application(envelopes: &[BackendEnvelope]) -> Result<Vec<u8>, NativeBackendError> {
    validate_envelopes(envelopes)?;
    crate::compiler::native_ir::emit_self_hosted_application_object(envelopes)
        .map_err(NativeBackendError::from)
}

/// Emits one application object after admitting every module's typed sidecars.
#[cfg(feature = "native-codegen")]
pub fn emit_typed_actor_application(
    envelopes: &[BackendEnvelope],
    variant_irs: &[String],
    actor_irs: &[String],
) -> Result<Vec<u8>, NativeBackendError> {
    validate_envelopes(envelopes)?;
    let (plans, variants) = decode_typed_application(envelopes, variant_irs, actor_irs)?;
    crate::compiler::native_ir::emit_self_hosted_typed_actor_application_object(
        envelopes, plans, variants,
    )
    .map_err(NativeBackendError::from)
}

/// Publishes one ordinary sealed TVM image from an ordered ABI-1 module closure.
#[cfg(feature = "native-codegen")]
pub fn publish_application_image(
    envelopes: &[BackendEnvelope],
    output: &std::path::Path,
) -> Result<(), NativeBackendError> {
    validate_envelopes(envelopes)?;
    crate::commands::build::vm_artifact::native_image::publish_self_hosted_application_image(
        output, envelopes,
    )
}

/// Publishes one ordinary sealed TVM image with finite-sum authority.
#[cfg(feature = "native-codegen")]
pub fn publish_typed_application_image(
    envelopes: &[BackendEnvelope],
    variants: crate::self_host_variant_ir::VariantCatalog,
    output: &std::path::Path,
) -> Result<(), NativeBackendError> {
    validate_envelopes(envelopes)?;
    crate::commands::build::vm_artifact::native_image::publish_self_hosted_typed_application_image(
        output, envelopes, variants,
    )
}

/// Publishes one sealed image after admitting every module's typed sidecars.
#[cfg(feature = "native-codegen")]
pub fn publish_typed_actor_application_image(
    envelopes: &[BackendEnvelope],
    variant_irs: &[String],
    actor_irs: &[String],
    output: &std::path::Path,
) -> Result<(), NativeBackendError> {
    validate_envelopes(envelopes)?;
    let (plans, variants) = decode_typed_application(envelopes, variant_irs, actor_irs)?;
    crate::commands::build::vm_artifact::native_image::publish_self_hosted_typed_actor_application_image(
        output,
        envelopes,
        plans,
        variants,
    )
}

/// Reports that this crate was built without the native code-generation feature.
#[cfg(not(feature = "native-codegen"))]
pub fn emit_object(_envelope: &BackendEnvelope) -> Result<Vec<u8>, NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects actor object emission when native code generation is disabled.
#[cfg(not(feature = "native-codegen"))]
pub fn emit_actor_object(
    _envelope: &BackendEnvelope,
    _actor_ir: &str,
) -> Result<Vec<u8>, NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects typed actor object emission when native code generation is disabled.
#[cfg(not(feature = "native-codegen"))]
pub fn emit_typed_actor_object(
    _envelope: &BackendEnvelope,
    _variant_ir: &str,
    _actor_ir: &str,
) -> Result<Vec<u8>, NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects application object emission when native code generation is disabled.
#[cfg(not(feature = "native-codegen"))]
pub fn emit_application(_envelopes: &[BackendEnvelope]) -> Result<Vec<u8>, NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects typed actor application emission when native code generation is disabled.
#[cfg(not(feature = "native-codegen"))]
pub fn emit_typed_actor_application(
    _envelopes: &[BackendEnvelope],
    _variant_irs: &[String],
    _actor_irs: &[String],
) -> Result<Vec<u8>, NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects image publication without native code generation; writes no output.
#[cfg(not(feature = "native-codegen"))]
pub fn publish_application_image(
    _envelopes: &[BackendEnvelope],
    _output: &std::path::Path,
) -> Result<(), NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}

/// Rejects typed actor image publication without native code generation.
/// No output is written by this feature-disabled implementation.
#[cfg(not(feature = "native-codegen"))]
pub fn publish_typed_actor_application_image(
    _envelopes: &[BackendEnvelope],
    _variant_irs: &[String],
    _actor_irs: &[String],
    _output: &std::path::Path,
) -> Result<(), NativeBackendError> {
    Err(("error[self-host.native-adapter.feature]: native-codegen is disabled".to_string()).into())
}
