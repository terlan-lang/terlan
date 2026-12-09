//! Live host policy for native executable-image admission.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{TvmDependencyDescriptor, TvmNativeImageInspection, TvmSignatureDescriptor};

const POLICY_ENV: &str = "TERLAN_TVM_ADMISSION_POLICY";
const POLICY_SCHEMA: &str = "terlan-tvm-host-admission-v1";
const MAX_POLICY_BYTES: u64 = 1024 * 1024;

/// Host capabilities and package evidence available to this shard process.
pub(super) struct TvmHostAdmissionPolicy {
    capabilities: BTreeSet<u64>,
    dependencies: BTreeMap<u64, [u8; 32]>,
    signature_required: bool,
    trusted_signatures: BTreeSet<(String, [u8; 32], Vec<u8>)>,
}

impl TvmHostAdmissionPolicy {
    /// Reads the child process's live policy, defaulting to an empty host.
    pub(super) fn from_process_environment() -> Result<Self, String> {
        let Some(path) = std::env::var_os(POLICY_ENV) else {
            return Ok(Self::empty());
        };
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(format!(
                "error[tvm.image.host_policy]: {POLICY_ENV} must name an absolute path"
            ));
        }
        Self::from_path(&path)
    }

    fn empty() -> Self {
        Self {
            capabilities: BTreeSet::new(),
            dependencies: BTreeMap::new(),
            signature_required: false,
            trusted_signatures: BTreeSet::new(),
        }
    }

    fn from_path(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|error| {
            format!(
                "error[tvm.image.host_policy]: cannot inspect `{}`: {error}",
                path.display()
            )
        })?;
        if !metadata.is_file() || metadata.len() > MAX_POLICY_BYTES {
            return Err(format!(
                "error[tvm.image.host_policy]: `{}` must be a regular file no larger than {MAX_POLICY_BYTES} bytes",
                path.display()
            ));
        }
        let bytes = fs::read(path).map_err(|error| {
            format!(
                "error[tvm.image.host_policy]: cannot read `{}`: {error}",
                path.display()
            )
        })?;
        if bytes.len() as u64 > MAX_POLICY_BYTES {
            return Err(format!(
                "error[tvm.image.host_policy]: `{}` grew beyond {MAX_POLICY_BYTES} bytes while being read",
                path.display()
            ));
        }
        let document: PolicyDocument = serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "error[tvm.image.host_policy]: invalid policy `{}`: {error}",
                path.display()
            )
        })?;
        Self::from_document(document)
    }

    fn from_document(document: PolicyDocument) -> Result<Self, String> {
        if document.schema != POLICY_SCHEMA {
            return Err(format!(
                "error[tvm.image.host_policy]: unsupported schema `{}`",
                document.schema
            ));
        }
        let capability_count = document.capabilities.len();
        let capabilities = document.capabilities.into_iter().collect::<BTreeSet<_>>();
        if capabilities.contains(&0) || capabilities.len() != capability_count {
            return Err(
                "error[tvm.image.host_policy]: capabilities must be unique and nonzero".to_string(),
            );
        }
        let mut dependencies = BTreeMap::new();
        for dependency in document.dependencies {
            let digest = decode_fixed_hex::<32>(&dependency.abi_sha256, "dependency ABI")?;
            if dependency.id == 0 || dependencies.insert(dependency.id, digest).is_some() {
                return Err(format!(
                    "error[tvm.image.host_policy]: duplicate or zero dependency {}",
                    dependency.id
                ));
            }
        }
        let mut trusted_signatures = BTreeSet::new();
        for signature in document.signatures.trusted {
            if signature.signer.is_empty() {
                return Err("error[tvm.image.host_policy]: signer must not be empty".to_string());
            }
            let descriptor = decode_fixed_hex::<32>(&signature.descriptor_sha256, "descriptor")?;
            let evidence = decode_hex(&signature.signature_hex, "signature")?;
            if evidence.is_empty() || evidence.len() > 4096 {
                return Err(
                    "error[tvm.image.host_policy]: invalid trusted signature length".to_string(),
                );
            }
            if !trusted_signatures.insert((signature.signer, descriptor, evidence)) {
                return Err("error[tvm.image.host_policy]: duplicate trusted signature".to_string());
            }
        }
        Ok(Self {
            capabilities,
            dependencies,
            signature_required: document.signatures.required,
            trusted_signatures,
        })
    }

    /// Rejects requirements not supplied by the live host process.
    pub(super) fn admit(&self, image: &TvmNativeImageInspection) -> Result<(), String> {
        for capability in &image.descriptor.capabilities {
            if !self.capabilities.contains(capability) {
                return Err(format!(
                    "error[tvm.image.capability_unavailable]: host does not provide capability {capability}"
                ));
            }
        }
        for dependency in &image.descriptor.dependencies {
            self.admit_dependency(dependency)?;
        }
        self.admit_signature(image.descriptor.signature.as_ref(), image.descriptor_digest)
    }

    fn admit_dependency(&self, dependency: &TvmDependencyDescriptor) -> Result<(), String> {
        match self.dependencies.get(&dependency.id) {
            None => Err(format!(
                "error[tvm.image.dependency_unavailable]: host does not provide dependency {}",
                dependency.id
            )),
            Some(actual) if actual != &dependency.abi_digest => Err(format!(
                "error[tvm.image.dependency_abi]: host dependency {} has a different ABI digest",
                dependency.id
            )),
            Some(_) => Ok(()),
        }
    }

    fn admit_signature(
        &self,
        signature: Option<&TvmSignatureDescriptor>,
        descriptor_digest: [u8; 32],
    ) -> Result<(), String> {
        let Some(signature) = signature else {
            return if self.signature_required {
                Err(
                    "error[tvm.image.signature_required]: host policy requires a signed image"
                        .to_string(),
                )
            } else {
                Ok(())
            };
        };
        let trusted = (
            signature.signer.clone(),
            descriptor_digest,
            signature.signature.clone(),
        );
        if self.trusted_signatures.contains(&trusted) {
            Ok(())
        } else {
            Err(format!(
                "error[tvm.image.signature_untrusted]: signer `{}` is not trusted for this descriptor and signature",
                signature.signer
            ))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDocument {
    schema: String,
    #[serde(default)]
    capabilities: Vec<u64>,
    #[serde(default)]
    dependencies: Vec<PolicyDependency>,
    #[serde(default)]
    signatures: PolicySignatures,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDependency {
    id: u64,
    abi_sha256: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicySignatures {
    #[serde(default)]
    required: bool,
    #[serde(default)]
    trusted: Vec<PolicySignature>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicySignature {
    signer: String,
    descriptor_sha256: String,
    signature_hex: String,
}

fn decode_fixed_hex<const N: usize>(value: &str, label: &str) -> Result<[u8; N], String> {
    decode_hex(value, label)?
        .try_into()
        .map_err(|_| format!("error[tvm.image.host_policy]: {label} must contain {N} bytes"))
}

fn decode_hex(value: &str, label: &str) -> Result<Vec<u8>, String> {
    if !value.len().is_multiple_of(2) {
        return Err(format!(
            "error[tvm.image.host_policy]: {label} must be lowercase hexadecimal"
        ));
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let high = hex_nibble(pair[0])?;
            let low = hex_nibble(pair[1])?;
            Ok((high << 4) | low)
        })
        .collect::<Result<Vec<_>, ()>>()
        .map_err(|()| {
            format!("error[tvm.image.host_policy]: {label} must be lowercase hexadecimal")
        })
}

fn hex_nibble(byte: u8) -> Result<u8, ()> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(()),
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod tests;
