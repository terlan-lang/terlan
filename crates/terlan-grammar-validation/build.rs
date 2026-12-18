use std::{env, fs, path::PathBuf};
use terlan_grammar::Rule;

fn main() {
    // Select one deterministic LR(1) generator. The precise algorithm finishes
    // the contextual-name grammar substantially faster than lane-table merging.
    // This is build-time generation of the same EBNF, never a parsing fallback.
    env::set_var("LALRPOP_LANE_TABLE", "disabled");
    let path = "fixtures/functions.ebnf";
    println!("cargo:rerun-if-changed={path}");
    let source = fs::read_to_string(path).expect("read authoritative fixture EBNF");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    println!("cargo:rerun-if-changed=fixtures/aliases.ebnf");
    let aliases =
        terlan_grammar::ebnf::compile_ebnf(&fs::read_to_string("fixtures/aliases.ebnf").unwrap())
            .unwrap();
    let aliases_path = out.join("aliases.lalrpop");
    fs::write(
        &aliases_path,
        terlan_parser_generator::generate(
            &aliases,
            &[Rule::External("Start"), Rule::External("PathStart")],
        )
        .unwrap(),
    )
    .unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(&aliases_path)
        .unwrap();
    let canonical_path = "../../docs/grammar/TERLAN_SYNTAX_SPEC.ebnf";
    println!("cargo:rerun-if-changed={canonical_path}");
    let canonical =
        terlan_grammar::ebnf::compile_ebnf(&fs::read_to_string(canonical_path).unwrap()).unwrap();
    let module = terlan_parser_generator::generate_with_lexical_rules(
        &canonical,
        &[Rule::ModuleDecl],
        &["dot immediately followed by a name or private field marker"],
        &[Rule::LowerIdent, Rule::UpperIdent],
    )
    .unwrap();
    let module_path = out.join("canonical_module.lalrpop");
    fs::write(&module_path, module.source).unwrap();
    fs::write(
        out.join("canonical_module_tokens.rs"),
        module.scanner_source.unwrap(),
    )
    .unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(&module_path)
        .unwrap();
    let types = terlan_parser_generator::terlan::generate(
        &canonical,
        &[Rule::TypeExpr, Rule::CastTypePrimary, Rule::Annotation],
    )
    .unwrap();
    let types_path = out.join("canonical_types.lalrpop");
    fs::write(&types_path, types.source).unwrap();
    fs::write(
        out.join("canonical_types_tokens.rs"),
        types.scanner_source.unwrap(),
    )
    .unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(&types_path)
        .unwrap();
    let scanner_grammar = source.replace(
        "Name ::= \"f\" | \"x\" | \"y\" .",
        "Name ::= ? identifier ? .",
    );
    let contract = terlan_grammar::ebnf::compile_ebnf(&scanner_grammar).unwrap();
    let scanner = terlan_parser_generator::generate_with_scanner(
        &contract,
        &[Rule::External("Program")],
        &["identifier"],
    )
    .unwrap();
    let scanner_path = out.join("external.lalrpop");
    fs::write(&scanner_path, scanner.source).unwrap();
    fs::write(
        out.join("scanner_tokens.rs"),
        scanner.scanner_source.unwrap(),
    )
    .unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(&scanner_path)
        .unwrap();
    let lexical_grammar = source.replace("Name ::= \"f\" | \"x\" | \"y\" .", "Name ::= Letter { Letter } .")
        + "\nLetter ::= \"a\" | \"e\" | \"f\" | \"l\" | \"n\" | \"t\" | \"u\" | \"v\" | \"x\" | \"y\" .\n";
    let contract = terlan_grammar::ebnf::compile_ebnf(&lexical_grammar).unwrap();
    let lexical = terlan_parser_generator::generate_with_lexical_rules(
        &contract,
        &[Rule::External("Program")],
        &[],
        &[Rule::External("Name")],
    )
    .unwrap();
    let lexical_path = out.join("lexical.lalrpop");
    fs::write(&lexical_path, lexical.source).unwrap();
    fs::write(
        out.join("lexical_tokens.rs"),
        lexical.scanner_source.unwrap(),
    )
    .unwrap();
    lalrpop::Configuration::new()
        .set_out_dir(&out)
        .process_file(&lexical_path)
        .unwrap();
    for (name, source) in [
        ("functions", source.clone()),
        ("changed", source.replace("\"*\"", "\"/\"")),
    ] {
        let grammar = terlan_grammar::ebnf::compile_ebnf(&source).expect("read EBNF");
        let generated = terlan_parser_generator::generate(&grammar, &[Rule::External("Program")])
            .expect("emit from EBNF without handwritten productions");
        let path = out.join(format!("{name}.lalrpop"));
        fs::write(&path, generated).expect("write generated build artifact");
        lalrpop::Configuration::new()
            .set_out_dir(&out)
            .process_file(&path)
            .expect("generated EBNF must be LR(1)");
    }
}
