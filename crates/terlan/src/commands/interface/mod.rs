use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use crate::commands::artifacts::{
    collect_syntax_dependency_hashes, fingerprint, DependencyManifest,
};
use crate::terlan_hir::syntax_module_output_to_interface;
use crate::validation::phase_manifest::current_syntax_contract_identity;

use crate::CliState;

#[cfg(test)]
#[path = "interface_test.rs"]
mod tests;

mod verification;

/// Executes the `interface` CLI command.
///
/// Inputs:
/// - `args`: command-local arguments after the `interface` verb.
/// - `state`: parsed global CLI state, including output directory,
///   incremental-write mode, and diagnostic format.
///
/// Output:
/// - `ExitCode::SUCCESS` when interface output is written successfully.
/// - `ExitCode::from(2)` when command-local arguments are malformed.
/// - `ExitCode::from(1)` on read, parse, contract validation, directory, or
///   write failures.
///
/// Transformation:
/// - Collects one or more `.terl` sources, derives their public interfaces,
///   validates the complete dependency graph, and atomically publishes one
///   binary `interfaces.typi` bundle. With `--check`, verifies the selected
///   entries and their manifests against source without modifying the cache.
pub(crate) fn run(args: &[String], state: &CliState) -> ExitCode {
    let check = args.first().is_some_and(|argument| argument == "--check");
    let args = if check { &args[1..] } else { args };
    if args.is_empty() {
        eprintln!("missing path argument");
        crate::print_usage();
        return ExitCode::from(2);
    }

    let mut inputs = Vec::with_capacity(args.len());
    let mut module_names = HashSet::new();
    for path in args {
        let source = match crate::support::read_file(path) {
            Ok(source) => source,
            Err(message) => {
                eprintln!("{}", message);
                return ExitCode::from(1);
            }
        };
        let syntax_output =
            match crate::formal_pipeline::parse_source_as_syntax_output(path, &source) {
                Ok(output) => output,
                Err(crate::terlan_syntax::ebnf::EbnfCompileError::Parse(message, span)) => {
                    crate::support::emit_diagnostic(
                        "parse_error",
                        &message,
                        path,
                        span.start,
                        span.end,
                        state.diagnostic_format,
                    );
                    return ExitCode::from(1);
                }
                Err(crate::terlan_syntax::ebnf::EbnfCompileError::Serialize(message)) => {
                    eprintln!("{}", message);
                    return ExitCode::from(1);
                }
            };
        if !module_names.insert(syntax_output.module_name.clone()) {
            eprintln!(
                "duplicate interface module `{}` in batch",
                syntax_output.module_name
            );
            return ExitCode::from(1);
        }
        let interface = syntax_module_output_to_interface(&syntax_output);
        inputs.push((path, source, syntax_output, interface));
    }
    let prepare_output = if check {
        Ok(())
    } else {
        fs::create_dir_all(&state.out_dir)
    };
    if let Err(err) = prepare_output {
        eprintln!("cannot create output directory: {}", err);
        return ExitCode::from(1);
    }

    let syntax_contract_identity = match current_syntax_contract_identity() {
        Ok(identity) => identity,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::from(1);
        }
    };
    let source_graph = crate::formal_pipeline::interface_graph::SourceInterfaceGraph::collect(
        inputs
            .iter()
            .map(|(path, _, syntax, _)| (Path::new(path.as_str()), syntax)),
        state.cache_dir.as_deref().or(Some(&state.out_dir)),
        None,
    );
    for (_, _, syntax, interface) in &mut inputs {
        *interface = match expanded_interface(syntax, source_graph.interfaces()) {
            Ok(interface) => interface,
            Err(diagnostics) => {
                for diagnostic in diagnostics {
                    eprintln!("{}", diagnostic.message);
                }
                return ExitCode::from(1);
            }
        }
    }
    let mut interfaces = source_graph.into_interfaces();
    for (_, _, syntax, interface) in &inputs {
        interfaces.insert(syntax.module_name.clone(), interface.clone());
    }
    let publications = inputs
        .into_iter()
        .map(|(path, source, syntax_output, interface)| {
            interface_publication(
                path,
                &source,
                &syntax_output,
                &interface,
                &interfaces,
                &syntax_contract_identity,
            )
        })
        .collect::<Vec<_>>();
    if check {
        return verification::check(&state.out_dir, &publications);
    }
    if let Err(error) = crate::commands::interface_cache::publish(&state.out_dir, &publications) {
        eprintln!("failed to publish binary interface bundle: {error}");
        return ExitCode::from(1);
    }

    ExitCode::SUCCESS
}

fn expanded_interface(
    syntax: &crate::terlan_syntax::SyntaxModuleOutput,
    interfaces: &HashMap<String, crate::terlan_hir::ModuleInterface>,
) -> Result<crate::terlan_hir::ModuleInterface, Vec<crate::terlan_typeck::Diagnostic>> {
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(syntax, interfaces);
    let (expanded, diagnostics) =
        crate::terlan_typeck::expand_syntax_includes(syntax.clone(), &resolved.module);
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let diagnostics = crate::terlan_typeck::check_public_atom_aliases(&expanded, interfaces);
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    Ok(syntax_module_output_to_interface(&expanded))
}

fn interface_publication(
    path: &str,
    source: &str,
    syntax_output: &crate::terlan_syntax::SyntaxModuleOutput,
    interface: &crate::terlan_hir::ModuleInterface,
    interfaces: &HashMap<String, crate::terlan_hir::ModuleInterface>,
    syntax_contract_identity: &crate::terlan_syntax::syntax_contract::SyntaxContractIdentity,
) -> crate::commands::interface_cache::InterfacePublication {
    let dependency_hashes =
        collect_syntax_dependency_hashes(syntax_output, interfaces, Some(Path::new(path)), None);
    let rendered = interface.to_terlan_interface_text();
    let declaration = format!("module {}.", syntax_output.module_name);
    let mut interface_text = String::new();
    for line in rendered.split_inclusive('\n') {
        interface_text.push_str(line);
        if line.trim_end() == declaration {
            for (dependency, _) in &dependency_hashes {
                if interfaces.contains_key(dependency) {
                    interface_text.push_str(&format!("import {dependency}.{{*}}.\n"));
                }
            }
        }
    }
    let manifest = DependencyManifest {
        module: syntax_output.module_name.clone(),
        syntax_contract_identity: syntax_contract_identity.clone(),
        source_hash: fingerprint(source.as_bytes()),
        interface_hash: fingerprint(interface.to_terlan_interface_type_text().as_bytes()),
        interface_doc_hash: fingerprint(interface.to_terlan_interface_doc_text().as_bytes()),
        dependencies: dependency_hashes,
    };
    crate::commands::interface_cache::InterfacePublication {
        module: syntax_output.module_name.clone(),
        interface: interface_text,
        manifest: Some(manifest),
    }
}
