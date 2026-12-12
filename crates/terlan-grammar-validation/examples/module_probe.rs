//! Reports declaration-conversion gaps without stopping at a module's first gap.
#[cfg(feature = "canonical-program")]
fn main() {
    use std::collections::BTreeMap;
    let mut modules = 0;
    let mut declarations = 0;
    let mut failures = BTreeMap::<String, (usize, String)>::new();
    for path in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&path).unwrap();
        let tree = terlan_source_parser::parse_source(&source)
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        let mut sequence = tree
            .children
            .iter()
            .find(|node| node.kind == terlan_grammar::tree::NodeKind::Rule("SourceSequence"))
            .unwrap();
        let mut source_declarations = Vec::new();
        loop {
            source_declarations.extend(
                sequence.children.iter().filter(|node| {
                    node.kind == terlan_grammar::tree::NodeKind::Rule("Declaration")
                }),
            );
            match sequence
                .children
                .iter()
                .find(|node| node.kind == terlan_grammar::tree::NodeKind::Rule("SourceSequence"))
            {
                Some(next) => sequence = next,
                None => break,
            }
        }
        for declaration in source_declarations {
            match terlan_syntax_lowering::lower_declaration(&source, declaration) {
                Ok(_) => declarations += 1,
                Err(error) => {
                    let entry = failures.entry(error.rule.clone()).or_insert_with(|| {
                        (
                            0,
                            format!("{path}:{}..{}: {}", error.start, error.end, error.message),
                        )
                    });
                    entry.0 += 1;
                }
            }
        }
        if terlan_syntax_lowering::lower_module(&source, &tree).is_ok() {
            modules += 1;
        }
    }
    println!("Converted {modules} complete modules; {declarations} declarations");
    for (rule, (count, sample)) in &failures {
        println!("FAIL {rule}: {count}; example {sample}");
    }
    if !failures.is_empty() {
        std::process::exit(1);
    }
}
#[cfg(not(feature = "canonical-program"))]
fn main() {
    panic!("enable canonical-program");
}
