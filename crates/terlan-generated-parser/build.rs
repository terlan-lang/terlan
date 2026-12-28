use std::{collections::HashMap, env, fs, path::PathBuf};
use terlan_grammar::Rule;

#[path = "src/action_table.rs"]
mod action_table;

use action_table::{ActionTable, WIDTH};

fn main() {
    // One deterministic generator; no runtime or generation fallback.
    // Precise LR(1) avoids costly lane-table merging for contextual names.
    env::set_var("LALRPOP_LANE_TABLE", "disabled");
    let source = "../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf";
    println!("cargo:rerun-if-changed={source}");
    let grammar = terlan_grammar::ebnf::compile_ebnf(&fs::read_to_string(source).unwrap()).unwrap();
    // Internal fragment markers share this automaton instead of regenerating
    // the reachable grammar for each public parser entry.
    let generated =
        terlan_parser_generator::terlan::generate(&grammar, &[Rule::SyntaxSpec]).unwrap();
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
    let lalrpop_seconds = started.elapsed().as_secs_f64();
    let generated = fs::read_to_string(out.join("canonical_program.rs")).unwrap();
    let packed = pack_actions(&generated);
    fs::write(out.join("packed_program.rs"), &packed).unwrap();
    fs::write(
        out.join("generation-metrics.txt"),
        format!(
            "lalrpop_seconds={lalrpop_seconds:.3}\ngenerated_rust_bytes={}\npacked_rust_bytes={}\n",
            generated.len(),
            packed.len(),
        ),
    )
    .unwrap();
}

/// Only change the storage of the pinned LALRPOP emitter's dense terminal
/// table. Keep its accessor, reductions, errors and EOF handling unchanged.
fn pack_actions(source: &str) -> String {
    const HEADER: &str = "const __ACTION: &[";
    let (before, rest) = source
        .split_once(HEADER)
        .expect("expected LALRPOP 0.23.2 action table");
    let (action_type, rest) = rest
        .split_once("] = &[")
        .expect("expected LALRPOP action element type");
    assert!(matches!(action_type, "i8" | "i16" | "i32"));
    let (table, after) = rest
        .split_once("];")
        .expect("unterminated LALRPOP action table");
    assert!(!after.contains(HEADER), "expected a single parser entry");
    let actions: Vec<i32> = table
        .lines()
        .map(|line| line.split("//").next().unwrap())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .map(|cell| cell.parse().expect("expected an integer LALRPOP action"))
        .collect();
    assert!(!actions.is_empty(), "empty LALRPOP action table");

    // Assign IDs in source order. Hash iteration order never enters the output.
    let mut unique = HashMap::new();
    let mut blocks = Vec::new();
    let mut ids = Vec::new();
    for chunk in actions.chunks(WIDTH) {
        let mut block = [0; WIDTH];
        block[..chunk.len()].copy_from_slice(chunk);
        let id = unique.entry(block).or_insert_with(|| {
            let id = u32::try_from(blocks.len()).expect("too many action blocks");
            blocks.push(block);
            id
        });
        ids.push(*id);
    }
    let len = actions.len();
    let packed = ActionTable {
        len,
        ids: &ids,
        blocks: &blocks,
    };
    for (index, &action) in actions.iter().enumerate() {
        assert_eq!(packed[index], action, "action mismatch at index {index}");
    }
    let id_type = if u16::try_from(blocks.len() - 1).is_ok() {
        "u16"
    } else {
        "u32"
    };
    // A named static keeps the data shared across consuming codegen units.
    format!(
        "{before}static __ACTION: crate::action_table::ActionTable<'static, {id_type}, {action_type}> = \
         crate::action_table::ActionTable {{ len: {len}, ids: &{ids:?}, blocks: &{blocks:?} }};{after}"
    )
}
