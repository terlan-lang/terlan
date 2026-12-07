//! Compares canonical NativeIR produced from Rust Core and self-hosted ABI-1.

use std::env;
use std::fs;

#[derive(serde::Deserialize)]
struct RustCoreArtifact {
    core: Option<terlan::self_host_native_backend::RustCoreModule>,
}

fn usage(program: &str) -> String {
    format!(
        "usage: {program} <report.json> <rust-core.json> <self-host-core.json> [<rust-core.json> <self-host-core.json> ...]"
    )
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = env::args();
    let program = arguments
        .next()
        .unwrap_or_else(|| "terlan-self-host-native-equivalence".to_string());
    let output = arguments.next().ok_or_else(|| usage(&program))?;
    let inputs = arguments.collect::<Vec<_>>();
    if inputs.is_empty() || inputs.len() % 2 != 0 {
        return Err(usage(&program).into());
    }
    let mut reports = Vec::with_capacity(inputs.len() / 2);
    for pair in inputs.chunks_exact(2) {
        let rust_source = fs::read_to_string(&pair[0])
            .map_err(|error| format!("cannot read Rust Core artifact `{}`: {error}", pair[0]))?;
        let artifact: RustCoreArtifact = serde_json::from_str(&rust_source)
            .map_err(|error| format!("cannot decode Rust Core artifact `{}`: {error}", pair[0]))?;
        let rust_core = artifact.core.ok_or_else(|| {
            format!(
                "Rust Core artifact `{}` has no checked Core module",
                pair[0]
            )
        })?;
        let self_hosted_source = fs::read_to_string(&pair[1]).map_err(|error| {
            format!(
                "cannot read self-hosted ABI-1 artifact `{}`: {error}",
                pair[1]
            )
        })?;
        let envelope = terlan::self_host_ir::decode_and_validate(&self_hosted_source)
            .map_err(|error| format!("cannot admit self-hosted ABI-1 `{}`: {error}", pair[1]))?;
        reports.push(terlan::self_host_native_backend::compare_native_ir(
            &[rust_core],
            &[envelope],
        )?);
    }
    let encoded = serde_json::to_vec_pretty(&reports)?;
    fs::write(&output, encoded)
        .map_err(|error| format!("cannot write NativeIR equivalence report `{output}`: {error}"))?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
