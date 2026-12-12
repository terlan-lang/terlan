//! Emits the validated canonical contract for snapshot and build-tool consumers.
fn main() {
    println!(
        "{}",
        terlan_grammar::syntax_contract::cached_canonical_terlan_syntax_contract_artifact_json()
            .expect("validated canonical grammar")
    );
}
