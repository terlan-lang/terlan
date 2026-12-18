//! Audits real-source semantic conversion independently of module conversion.
#[cfg(feature = "canonical-program")]
fn main() {
    use std::collections::BTreeMap;
    use terlan_grammar::tree::{NodeKind, SyntaxNode};
    use terlan_grammar::Rule;
    fn visit(
        source: &str,
        node: &SyntaxNode,
        passed: &mut usize,
        failures: &mut BTreeMap<String, (usize, String)>,
    ) {
        if node.kind == NodeKind::Rule(Rule::Expr) {
            match terlan_syntax_lowering::lower_expression(source, node) {
                Ok(_) => *passed += 1,
                Err(error) => {
                    let entry = failures.entry(error.rule.clone()).or_insert_with(|| {
                        (
                            0,
                            format!(
                                "{}..{}: {}",
                                error.start,
                                error.end,
                                &source[error.start..error.end]
                            ),
                        )
                    });
                    entry.0 += 1;
                }
            }
            return;
        }
        for child in &node.children {
            visit(source, child, passed, failures);
        }
    }
    let mut passed = 0;
    let mut failures = BTreeMap::new();
    for path in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&path).unwrap();
        let tree = terlan_source_parser::parse_source(&source)
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        visit(&source, &tree, &mut passed, &mut failures);
    }
    println!("Converted {passed} expression roots");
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
