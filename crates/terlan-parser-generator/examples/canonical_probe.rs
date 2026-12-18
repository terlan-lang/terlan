//! Validation target: compile the authored Terlan grammar without production overrides.
//! Usage: cargo run -p terlan-parser-generator --example canonical_probe -- OUTPUT_DIR [ENTRY] [--states-only]
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
};
use terlan_grammar::Rule;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let report = !env::args().any(|arg| arg == "--no-report");
    if env::args().any(|arg| arg == "--states-only") {
        if !report {
            return Err("--states-only requires a state report".into());
        }
        return states_only();
    }
    let output = PathBuf::from(env::args_os().nth(1).expect("output directory argument"));
    fs::create_dir_all(&output)?;
    let source = include_str!("../../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf");
    let grammar = terlan_grammar::ebnf::compile_ebnf(source)
        .map_err(|error| format!("EBNF reader: {error:?}"))?;
    let entry = env::args()
        .nth(2)
        .unwrap_or_else(|| Rule::SyntaxSpec.to_string());
    let generated =
        terlan_parser_generator::terlan::generate(&grammar, &[Rule::from_name(&entry)])?;
    let path = output.join("canonical.lalrpop");
    fs::write(&path, generated.source)?;
    fs::write(
        output.join("scanner_tokens.rs"),
        generated.scanner_source.unwrap(),
    )?;
    eprintln!(
        "Emitted {} EBNF rules, {} scanner terminals",
        grammar.rules.len(),
        generated.terminals.len()
    );
    lalrpop::Configuration::new()
        .log_verbose()
        .emit_report(report)
        .set_out_dir(&output)
        .process_file(path)?;
    Ok(())
}

/// LALRPOP writes the complete state report before it starts constructing costly
/// diagnostic examples. Stop only after that explicit failure-phase boundary;
/// a timeout or incomplete report is never interpreted as a grammar result.
fn states_only() -> Result<(), Box<dyn std::error::Error>> {
    let mut child = Command::new(env::current_exe()?)
        .args(env::args_os().skip(1).filter(|arg| arg != "--states-only"))
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let output = child.stdout.take().expect("piped worker output");
    for line in BufReader::new(output).lines() {
        let line = line?;
        println!("{line}");
        if line.starts_with("Gathering ") {
            child.kill()?;
            child.wait()?;
            return Err(
                "LR conflicts; complete state report captured before diagnostic example search"
                    .into(),
            );
        }
    }
    if !child.wait()?.success() {
        return Err("grammar generation failed".into());
    }
    Ok(())
}
