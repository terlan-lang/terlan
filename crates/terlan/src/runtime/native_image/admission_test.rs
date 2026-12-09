use super::*;
use crate::runtime::native_image::{
    TvmExecutableDescriptor, TvmImageIdentity, TvmImageIntegrity, TvmImageTarget,
};

fn policy(json: &str) -> Result<TvmHostAdmissionPolicy, String> {
    let document = serde_json::from_str(json).unwrap();
    TvmHostAdmissionPolicy::from_document(document)
}

fn inspection() -> TvmNativeImageInspection {
    TvmNativeImageInspection {
        format: "elf",
        architecture: "x86_64".to_string(),
        descriptor_section: ".note.terlan.tvm",
        descriptor_digest: [3; 32],
        descriptor: TvmExecutableDescriptor {
            runtime_abi_min: 3,
            runtime_abi_max: 3,
            native_boundary_min: 1,
            native_boundary_max: 1,
            target: TvmImageTarget {
                triple: "x86_64-unknown-linux-gnu".to_string(),
                architecture: "x86_64".to_string(),
                operating_system: "linux".to_string(),
                calling_convention: "system_v".to_string(),
            },
            identity: TvmImageIdentity {
                compiler: "test".to_string(),
                build: "test".to_string(),
                package: "test".to_string(),
                module: "test".to_string(),
            },
            exports: Vec::new(),
            capabilities: Vec::new(),
            resources: Vec::new(),
            dependencies: Vec::new(),
            continuations: Vec::new(),
            callables: Vec::new(),
            managed_layouts: Vec::new(),
            managed_collections: Vec::new(),
            atoms: Vec::new(),
            integrity: TvmImageIntegrity {
                code_digest: [1; 32],
                immutable_data_digest: [2; 32],
            },
            signature: None,
        },
    }
}

#[test]
fn empty_live_host_rejects_declared_capabilities_and_dependencies() {
    let host = TvmHostAdmissionPolicy::empty();
    let mut image = inspection();
    image.descriptor.capabilities.push(7);
    assert!(host
        .admit(&image)
        .unwrap_err()
        .contains("capability_unavailable"));

    image.descriptor.capabilities.clear();
    image.descriptor.dependencies.push(TvmDependencyDescriptor {
        id: 9,
        abi_digest: [10; 32],
    });
    assert!(host
        .admit(&image)
        .unwrap_err()
        .contains("dependency_unavailable"));
}

#[test]
fn live_host_requires_exact_dependency_abi() {
    let host = policy(&format!(
        r#"{{"schema":"{POLICY_SCHEMA}","dependencies":[{{"id":9,"abi_sha256":"{}"}}]}}"#,
        "0a".repeat(32)
    ))
    .unwrap();
    let mut image = inspection();
    image.descriptor.dependencies.push(TvmDependencyDescriptor {
        id: 9,
        abi_digest: [11; 32],
    });
    assert!(host.admit(&image).unwrap_err().contains("dependency_abi"));
    image.descriptor.dependencies[0].abi_digest = [10; 32];
    host.admit(&image).unwrap();
}

#[test]
fn signature_policy_is_required_and_bound_to_exact_descriptor() {
    let host = policy(&format!(
        r#"{{"schema":"{POLICY_SCHEMA}","signatures":{{"required":true,"trusted":[{{"signer":"release","descriptor_sha256":"{}","signature_hex":"0102"}}]}}}}"#,
        "03".repeat(32)
    ))
    .unwrap();
    let mut image = inspection();
    assert!(host
        .admit(&image)
        .unwrap_err()
        .contains("signature_required"));

    image.descriptor.signature = Some(TvmSignatureDescriptor {
        signer: "release".to_string(),
        signature: vec![1, 2],
    });
    host.admit(&image).unwrap();
    image.descriptor_digest = [4; 32];
    assert!(host
        .admit(&image)
        .unwrap_err()
        .contains("signature_untrusted"));
}

#[test]
fn policy_rejects_duplicate_or_zero_live_capabilities() {
    for capabilities in ["[0]", "[7,7]"] {
        let error = policy(&format!(
            r#"{{"schema":"{POLICY_SCHEMA}","capabilities":{capabilities}}}"#
        ))
        .err()
        .expect("invalid policy must fail");
        assert!(error.contains("unique and nonzero"));
    }
}
