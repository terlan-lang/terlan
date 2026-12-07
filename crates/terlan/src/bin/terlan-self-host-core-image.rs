//! Publishes a VM-loadable native image from ordinary self-hosted Core envelopes.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Deserialize)]
struct NativeBoundarySummary {
    functions: Vec<NativeBoundaryFunction>,
}

#[derive(Deserialize)]
struct NativeBoundaryFunction {
    arity: usize,
    name: String,
    operation: String,
}

fn usage(program: &str) -> String {
    format!(
        "usage: {program} --interfaces <interfaces.manifest> --native-summaries <directory> <output.tvm> <core.json> [<core.json> ...]"
    )
}

fn qualify_interface_type(
    source: &str,
    module_name: &str,
    local_nominals: &BTreeSet<&str>,
    global_nominals: &BTreeMap<String, String>,
    type_parameters: &BTreeSet<&str>,
) -> String {
    let mut output = String::with_capacity(source.len() + module_name.len());
    let bytes = source.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"' {
            let start = cursor;
            cursor += 1;
            while cursor < bytes.len() {
                if bytes[cursor] == b'\\' {
                    cursor = (cursor + 2).min(bytes.len());
                } else {
                    let closing = bytes[cursor] == b'"';
                    cursor += 1;
                    if closing {
                        break;
                    }
                }
            }
            output.push_str(&source[start..cursor]);
            continue;
        }
        if bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_' {
            let start = cursor;
            cursor += 1;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'_' | b'.'))
            {
                cursor += 1;
            }
            let token = &source[start..cursor];
            let parameterized = bytes[cursor..]
                .iter()
                .copied()
                .find(|byte| !byte.is_ascii_whitespace())
                == Some(b'[');
            if !parameterized && !token.contains('.') && !type_parameters.contains(token) {
                if local_nominals.contains(token) {
                    output.push_str(module_name);
                    output.push('.');
                } else if let Some(qualified) = global_nominals.get(token) {
                    output.push_str(qualified);
                    continue;
                }
            }
            output.push_str(token);
            continue;
        }
        output.push(bytes[cursor] as char);
        cursor += 1;
    }
    output
}

fn native_interface_function(
    module_name: &str,
    interface: &str,
    global_nominals: &BTreeMap<String, String>,
    function: &NativeBoundaryFunction,
) -> Result<terlan::self_host_ir::IrFunction, String> {
    let rows = interface
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let local_nominals = rows
        .iter()
        .filter(|fields| {
            fields.len() >= 4
                && fields[0] == "symbol"
                && fields[2] == "-1"
                && matches!(
                    fields[3],
                    "opaque-type" | "struct" | "type" | "trait" | "shape"
                )
        })
        .map(|fields| fields[1])
        .collect::<BTreeSet<_>>();
    let callable = rows.iter().find(|fields| {
        fields.len() >= 14
            && fields[0] == "symbol"
            && fields[1].split('[').next() == Some(function.name.as_str())
            && fields[2] == function.arity.to_string()
            && matches!(fields[3], "function" | "method")
    });
    let constructor = (function.name == "new").then(|| {
        let candidates = rows
            .iter()
            .filter(|fields| {
                fields.len() >= 14
                    && fields[0] == "symbol"
                    && fields[2] == function.arity.to_string()
                    && fields[3] == "constructor"
            })
            .collect::<Vec<_>>();
        (candidates.len() == 1).then_some(candidates[0])
    });
    let row = callable.or_else(|| constructor.flatten()).ok_or_else(|| {
        format!(
            "native boundary `{module_name}.{}/{}` is absent from its interface",
            function.name, function.arity
        )
    })?;
    let type_parameters = row[5]
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>();
    let parameter_types = row[6]
        .split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            qualify_interface_type(
                value,
                module_name,
                &local_nominals,
                global_nominals,
                &type_parameters,
            )
        })
        .collect::<Vec<_>>();
    if parameter_types.len() != function.arity {
        return Err(format!(
            "native boundary `{module_name}.{}/{}` has {} interface parameter types",
            function.name,
            function.arity,
            parameter_types.len()
        ));
    }
    let return_type = qualify_interface_type(
        row[4].trim(),
        module_name,
        &local_nominals,
        global_nominals,
        &type_parameters,
    );
    let receiver_mutable = row[11] == "true";
    let receiver_command = receiver_mutable
        && parameter_types.first().map(String::as_str) == Some(return_type.as_str());
    Ok(terlan::self_host_ir::IrFunction {
        module_name: module_name.to_owned(),
        name: function.name.clone(),
        arity: function.arity,
        capture_count: 0,
        receiver_mutable,
        receiver_command,
        type_parameters: type_parameters.into_iter().map(str::to_owned).collect(),
        parameters: parameter_types
            .into_iter()
            .enumerate()
            .map(|(index, type_name)| terlan::self_host_ir::IrParameter {
                name: format!("$native_{index}"),
                type_name,
            })
            .collect(),
        return_type,
        blocks: Vec::new(),
        native_symbol: Some(function.operation.clone()),
    })
}

fn admit_native_boundaries(
    envelopes: &mut [terlan::self_host_ir::BackendEnvelope],
    interfaces: &[String],
    summary_directory: &Path,
) -> Result<(), String> {
    let mut global_nominals = BTreeMap::new();
    let mut ambiguous_nominals = BTreeSet::new();
    for interface in interfaces {
        let module_name = interface
            .lines()
            .next()
            .and_then(|line| line.split('\t').nth(2))
            .ok_or_else(|| "interface catalog has no module identity".to_owned())?;
        for fields in interface
            .lines()
            .skip(1)
            .map(|line| line.split('\t').collect::<Vec<_>>())
        {
            if fields.len() < 4
                || fields[0] != "symbol"
                || fields[2] != "-1"
                || !matches!(
                    fields[3],
                    "opaque-type" | "struct" | "type" | "trait" | "shape"
                )
            {
                continue;
            }
            let short = fields[1].to_owned();
            let qualified = format!("{module_name}.{short}");
            if global_nominals
                .insert(short.clone(), qualified.clone())
                .is_some_and(|existing| existing != qualified)
            {
                ambiguous_nominals.insert(short);
            }
        }
    }
    for ambiguous in ambiguous_nominals {
        global_nominals.remove(&ambiguous);
    }
    let mut paths = fs::read_dir(summary_directory)
        .map_err(|error| {
            format!(
                "failed to read native summary directory `{}`: {error}",
                summary_directory.display()
            )
        })?
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|error| format!("failed to read native summary entry: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    paths.retain(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".native_boundary.json"))
    });
    paths.sort();
    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("native summary path `{}` is not UTF-8", path.display()))?;
        let module_name = file_name
            .strip_suffix(".native_boundary.json")
            .ok_or_else(|| format!("invalid native summary name `{file_name}`"))?;
        let Some(envelope) = envelopes
            .iter_mut()
            .find(|envelope| envelope.module.name == module_name)
        else {
            continue;
        };
        let interface = interfaces
            .iter()
            .find(|source| {
                source
                    .lines()
                    .next()
                    .and_then(|line| line.split('\t').nth(2))
                    == Some(module_name)
            })
            .ok_or_else(|| format!("native module `{module_name}` has no admitted interface"))?;
        let summary: NativeBoundarySummary = serde_json::from_str(
            &fs::read_to_string(&path)
                .map_err(|error| format!("failed to read `{}`: {error}", path.display()))?,
        )
        .map_err(|error| format!("invalid native summary `{}`: {error}", path.display()))?;
        for function in summary.functions {
            if envelope
                .module
                .functions
                .iter()
                .any(|existing| existing.name == function.name && existing.arity == function.arity)
            {
                continue;
            }
            envelope.module.functions.push(native_interface_function(
                module_name,
                interface,
                &global_nominals,
                &function,
            )?);
        }
    }
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = env::args();
    let program = arguments
        .next()
        .unwrap_or_else(|| "terlan-self-host-core-image".to_string());
    if arguments.next().as_deref() != Some("--interfaces") {
        return Err(usage(&program).into());
    }
    let interface_manifest = PathBuf::from(arguments.next().ok_or_else(|| usage(&program))?);
    if arguments.next().as_deref() != Some("--native-summaries") {
        return Err(usage(&program).into());
    }
    let native_summary_directory = PathBuf::from(arguments.next().ok_or_else(|| usage(&program))?);
    let output = PathBuf::from(arguments.next().ok_or_else(|| usage(&program))?);
    let inputs = arguments.map(PathBuf::from).collect::<Vec<_>>();
    if inputs.is_empty() {
        return Err(usage(&program).into());
    }
    let mut envelopes = inputs
        .iter()
        .map(|input| {
            let source = fs::read_to_string(input)
                .map_err(|error| format!("failed to read `{}`: {error}", input.display()))?;
            terlan::self_host_ir::decode_and_validate(&source)
                .map_err(|error| format!("invalid ABI-1 request in `{}`: {error}", input.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let interface_sources = fs::read_to_string(&interface_manifest)
        .map_err(|error| format!("failed to read `{}`: {error}", interface_manifest.display()))?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            fs::read_to_string(line)
                .map_err(|error| format!("failed to read interface `{line}`: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    admit_native_boundaries(
        &mut envelopes,
        &interface_sources,
        &native_summary_directory,
    )?;
    let runtime_envelopes = envelopes
        .iter()
        .filter(|envelope| envelope.module.name != "self_host.BackendLanguageWitness")
        .cloned()
        .collect::<Vec<_>>();
    let variants = terlan::self_host_variant_ir::catalog_from_interfaces(
        interface_sources.iter().map(String::as_str),
    )
    .map_err(|diagnostics| format!("invalid variant interface authority: {diagnostics:?}"))?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create `{}`: {error}", parent.display()))?;
    }
    terlan::self_host_native_backend::publish_typed_application_image(
        &runtime_envelopes,
        variants,
        &output,
    )
    .map_err(Into::into)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
