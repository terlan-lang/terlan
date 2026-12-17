use std::fs;
use std::path::Path;
use std::process::ExitCode;

mod cast_semantics;
mod constructors;
mod core_lowering;
mod declarations;
mod direct_ast;
mod direct_helpers;
mod direct_reachability;
mod equality_runtime;
mod float_format;
mod js_bindings;
mod oxc_backend;
mod source_linking;
pub(crate) use source_linking::JsLinker;
mod std_core_string_intrinsics;
mod tail_recursion;
pub(crate) mod target_contract;
mod template_runtime;

pub(crate) use declarations::emit_core_module_to_typescript_declarations_at;
#[cfg(test)]
pub(crate) use declarations::{split_top_level_args, typer_type_to_typescript};
#[cfg(test)]
pub(crate) use oxc_backend::assert_oxc_accepts_js_artifact;
pub(crate) use oxc_backend::validate_js_module_with_oxc;

use crate::{
    formal_pipeline::compile_syntax_module_through_phases_with_profile,
    support::write_if_changed_or_forced, CliState,
};

/// Emits a direct JavaScript module with generated typed-template renderers.
pub(crate) fn emit_core_module_with_template_runtime(
    core: &crate::terlan_typeck::CoreModule,
    syntax: &crate::terlan_syntax::SyntaxModuleOutput,
    source_path: &Path,
    profile: crate::validation::target_profile::TargetProfile,
    cache_dir: Option<&Path>,
) -> Result<Option<String>, String> {
    JsLinker::new(profile, cache_dir).emit(core, syntax, source_path)
}

impl JsLinker<'_> {
    pub(crate) fn emit(
        &mut self,
        core: &crate::terlan_typeck::CoreModule,
        syntax: &crate::terlan_syntax::SyntaxModuleOutput,
        source_path: &Path,
    ) -> Result<Option<String>, String> {
        let mut linked = self
            .link(core, source_path)
            .map_err(|error| error.to_string())?;
        let bindings = js_bindings::lower(&mut linked).map_err(|error| error.to_string())?;
        let core = &linked;
        let module_source = if let Some(source) = tail_recursion::emit_stack_safe_tail_module(core)
        {
            oxc_backend::emit_js_with_oxc_codegen(&source)?
        } else {
            oxc_backend::emit_core_module_with_direct_oxc_ast_diagnostic(core).map_err(
                |reason| {
                    if std::env::var_os("TERLAN_NATIVE_AOT_TRACE").is_some() {
                        eprintln!("[js unsupported linked core] {}", core.contract_text());
                    }
                    format!(
                        "error[{}]: {reason}",
                        target_contract::JS_UNSUPPORTED_FEATURE_CODE
                    )
                },
            )?
        };
        let runtime_source = format!(
            "{}\n{}\n{}",
            bindings,
            template_runtime::emit_template_runtime(syntax, source_path, core)?,
            template_runtime::emit_structured_artifact_runtime(syntax, source_path)?
        );
        if runtime_source.is_empty() {
            return Ok(Some(module_source));
        }
        let combined = format!("{runtime_source}\n{module_source}");
        oxc_backend::emit_js_with_oxc_codegen(&combined).map(Some)
    }
}

/// Executes the `emit-js` CLI command.
///
/// Inputs:
/// - `args`: command-local arguments after the `emit-js` verb.
/// - `state`: parsed global CLI state (output directory, incremental mode,
///   diagnostic format, native policy, cache directory).
///
/// Output:
/// - `ExitCode::SUCCESS` on successful JavaScript/TypeScript output generation.
/// - `ExitCode::from(2)` on malformed command arguments.
/// - `ExitCode::from(1)` for read, compile, diagnostics, or write failures.
///
/// Transformation:
/// - Parses CLI flags, validates input source through compile phases, and writes
///   JavaScript stubs plus optional declaration files to the requested output
///   directory.
pub(crate) fn run(args: &[String], state: &CliState) -> ExitCode {
    let args = match parse_emit_js_args(args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{}", message);
            crate::print_usage();
            return ExitCode::from(2);
        }
    };

    let source = match crate::support::read_file(&args.path) {
        Ok(source) => source,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::from(1);
        }
    };
    let artifacts = match compile_syntax_module_through_phases_with_profile(
        &args.path,
        &source,
        state.diagnostic_format,
        state.cache_dir.as_deref(),
        state.native_policy,
        state.target_profile,
    ) {
        Ok(compiled) => compiled,
        Err(exit_code) => return exit_code,
    };
    if let Err(err) = fs::create_dir_all(&state.out_dir) {
        eprintln!("cannot create output directory: {}", err);
        return ExitCode::from(1);
    }

    let js_target = state.out_dir.join(format!("{}.js", artifacts.core.module));
    let js = match emit_core_module_with_template_runtime(
        &artifacts.core,
        &artifacts.syntax_output,
        Path::new(&args.path),
        state.target_profile,
        state.cache_dir.as_deref(),
    ) {
        Ok(Some(js)) => js,
        Ok(None) => match oxc_backend::emit_core_module_with_oxc_codegen(&artifacts.core) {
            Ok(js) => js,
            Err(message) => {
                eprintln!("Oxc rejected generated JavaScript: {message}");
                return ExitCode::from(1);
            }
        },
        Err(message) => {
            eprintln!("Oxc rejected generated JavaScript: {message}");
            return ExitCode::from(1);
        }
    };
    if let Err(err) = write_if_changed_or_forced(&js_target, js.as_bytes(), state.incremental) {
        eprintln!("failed to write JavaScript output: {}", err);
        return ExitCode::from(1);
    }

    if args.declarations {
        let declarations_target = state
            .out_dir
            .join(format!("{}.d.ts", artifacts.core.module));
        let declarations = declarations::emit_core_module_to_typescript_declarations_at(
            &artifacts.core,
            &declarations_target,
        );
        if let Err(err) = write_if_changed_or_forced(
            &declarations_target,
            declarations.as_bytes(),
            state.incremental,
        ) {
            eprintln!("failed to write TypeScript declarations: {}", err);
            return ExitCode::from(1);
        }
    }

    ExitCode::SUCCESS
}

/// Parsed command-local arguments for `terlc emit-js`.
///
/// Inputs:
/// - Source path supplied after the command verb.
/// - Optional declaration-emission flag.
///
/// Output:
/// - Compact argument record consumed by `run`.
///
/// Transformation:
/// - Separates command-local JavaScript emission choices from global CLI state
///   such as output directory, target profile, and incremental mode.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EmitJsArgs {
    pub(crate) path: String,
    pub(crate) declarations: bool,
}

/// Parses command-local flags for `emit-js`.
///
/// Inputs:
/// - `args`: flag list from the `emit-js` verb.
///
/// Output:
/// - Parsed argument struct with source path and declaration flag.
/// - `Err(String)` for missing/invalid arguments.
///
/// Transformation:
/// - Parses positional path and optional `--declarations` flag while rejecting
///   unknown arguments.
pub(crate) fn parse_emit_js_args(args: &[String]) -> Result<EmitJsArgs, String> {
    if args.is_empty() {
        return Err("emit-js requires a file".to_string());
    }

    let path = args[0].clone();
    let mut declarations = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--declarations" => {
                declarations = true;
                i += 1;
            }
            other => return Err(format!("unexpected emit-js argument: {other}")),
        }
    }

    Ok(EmitJsArgs { path, declarations })
}

#[cfg(test)]
#[path = "cast_emit_test.rs"]
#[cfg(test)]
mod cast_emit_test;

#[cfg(test)]
#[path = "core_lowering_test.rs"]
#[cfg(test)]
mod core_lowering_test;

#[cfg(test)]
#[path = "direct_ast_test.rs"]
#[cfg(test)]
mod direct_ast_test;

#[cfg(test)]
#[path = "emit_js_test.rs"]
#[cfg(test)]
mod emit_js_test;

#[cfg(test)]
#[path = "record_template_emit_test.rs"]
#[cfg(test)]
mod record_template_emit_test;

#[cfg(test)]
#[path = "comprehension_guard_result_emit_test.rs"]
#[cfg(test)]
mod comprehension_guard_result_emit_test;

#[cfg(test)]
#[path = "comprehension_pattern_emit_test.rs"]
#[cfg(test)]
mod comprehension_pattern_emit_test;

#[cfg(test)]
#[path = "std_core_string_intrinsic_test.rs"]
#[cfg(test)]
mod std_core_string_intrinsic_test;

#[cfg(test)]
#[path = "target_contract_test.rs"]
#[cfg(test)]
mod target_contract_test;

#[cfg(test)]
#[path = "tail_recursion_test.rs"]
#[cfg(test)]
mod tail_recursion_test;

#[cfg(test)]
#[path = "binding_identity_emit_test.rs"]
#[cfg(test)]
mod binding_identity_emit_test;
