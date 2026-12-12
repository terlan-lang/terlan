use std::{env, fs, path::PathBuf};

fn main() {
    // One deterministic generator; no runtime or generation fallback.
    // Precise LR(1) avoids costly lane-table merging for contextual names.
    env::set_var("LALRPOP_LANE_TABLE", "disabled");
    let source = "../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf";
    println!("cargo:rerun-if-changed={source}");
    let grammar = terlan_grammar::ebnf::compile_ebnf(&fs::read_to_string(source).unwrap()).unwrap();
    // Internal fragment markers share this automaton instead of regenerating
    // the reachable grammar for each public parser entry.
    let generated = terlan_parser_generator::terlan::generate(&grammar, &["SyntaxSpec"]).unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let path = out.join("canonical_program.lalrpop");
    fs::write(&path, generated.source).unwrap();
    fs::write(
        out.join("canonical_program_tokens.rs"),
        generated.scanner_source.unwrap(),
    )
    .unwrap();
    let started = std::time::Instant::now();
    fs::write(out.join("generation-metrics.txt"), "status=running\n").unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(path)
        .unwrap();
    fs::write(
        out.join("generation-metrics.txt"),
        format!(
            "lalrpop_seconds={:.3}\ngenerated_rust_bytes={}\n",
            started.elapsed().as_secs_f64(),
            fs::metadata(out.join("canonical_program.rs"))
                .unwrap()
                .len(),
        ),
    )
    .unwrap();
}
