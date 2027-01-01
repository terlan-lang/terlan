use super::*;

#[test]
fn canonical_contract_disambiguates_lists_and_covers_remote_calls() {
    let contract = canonical_terlan_syntax_contract().expect("canonical contract");
    let EbnfGrammarExprKind::Sequence { items } =
        &contract.rule(Rule::ListGeneratorExpr).unwrap().expr.kind
    else {
        panic!("comprehension must be a sequence");
    };
    assert!(matches!(
        &items[3].kind,
        EbnfGrammarExprKind::Nonterminal { name } if name.as_rule() == Rule::Generator
    ));
    let EbnfGrammarExprKind::Alternation { items } =
        &contract.rule(Rule::PostfixSuffix).unwrap().expr.kind
    else {
        panic!("reference calls must include remote calls");
    };
    assert!(items.iter().any(|item| matches!(
        &item.kind,
        EbnfGrammarExprKind::Nonterminal { name } if name.as_rule() == Rule::FieldSuffix
    )));
    assert!(contract.rule(Rule::External("PatternList1")).is_none());
    let EbnfGrammarExprKind::Sequence { items } =
        &contract.rule(Rule::SyntaxSpec).unwrap().expr.kind
    else {
        panic!("complete source requires EOF");
    };
    assert!(matches!(
        &items.last().unwrap().kind,
        EbnfGrammarExprKind::Nonterminal { name } if name.as_rule() == Rule::Eof
    ));
}

#[test]
fn canonical_contract_compiles_from_embedded_ebnf() {
    let contract = canonical_terlan_syntax_contract().expect("compile canonical syntax contract");

    assert_eq!(contract.format_version, 1);
    assert_eq!(
        contract.entry_rule.as_ref().map(OwnedRule::as_rule),
        Some(Rule::SyntaxSpec)
    );
    assert!(contract.rule(Rule::Declaration).is_some());
    assert!(contract.rule(Rule::Expr).is_some());
    assert!(matches!(
        contract
            .rule(Rule::PrimaryExpr)
            .expect("PrimaryExpr")
            .expr
            .kind,
        EbnfGrammarExprKind::Alternation { .. }
    ));
}

#[test]
fn canonical_contract_matches_direct_ebnf_compile() {
    let embedded = canonical_terlan_syntax_contract().expect("compile embedded syntax contract");
    let direct = compile_ebnf(CANONICAL_TERLAN_EBNF).expect("compile direct syntax contract");

    assert_eq!(embedded, direct);
}

#[test]
fn validator_accepts_canonical_contract() {
    let contract = canonical_terlan_syntax_contract().expect("compile canonical syntax contract");

    let diagnostics = validate_syntax_contract(&contract);
    assert!(
        diagnostics.is_empty(),
        "unexpected syntax contract diagnostics: {diagnostics:?}"
    );
}

#[test]
fn validated_canonical_contract_returns_checked_contract() {
    let contract =
        validated_canonical_terlan_syntax_contract().expect("validated canonical syntax contract");

    assert_eq!(
        contract.entry_rule.as_ref().map(OwnedRule::as_rule),
        Some(Rule::SyntaxSpec)
    );
}

#[test]
fn cached_canonical_contract_validation_accepts_canonical_contract() {
    ensure_canonical_syntax_contract_valid().expect("cached syntax validation");
    ensure_canonical_syntax_contract_valid().expect("cached syntax validation is reusable");
}

#[test]
fn cached_canonical_contract_returns_stable_contract_reference() {
    let first = cached_canonical_terlan_syntax_contract().expect("cached syntax contract");
    let second = cached_canonical_terlan_syntax_contract().expect("cached syntax contract");

    assert!(std::ptr::eq(first, second));
    assert_eq!(
        first.entry_rule.as_ref().map(OwnedRule::as_rule),
        Some(Rule::SyntaxSpec)
    );
}

#[test]
fn cached_contract_identity_round_trips() {
    let contract = cached_canonical_terlan_syntax_contract().expect("canonical contract");
    let identity = cached_canonical_terlan_syntax_contract_identity().expect("contract identity");
    assert_eq!(identity.schema, SYNTAX_CONTRACT_ARTIFACT_SCHEMA);
    assert_eq!(
        identity.fingerprint_algorithm,
        SYNTAX_CONTRACT_FINGERPRINT_ALGORITHM
    );
    let fingerprint = syntax_contract_fingerprint(contract).expect("fingerprint");
    assert!(fingerprint.starts_with("fnv1a64:"));
    assert_eq!(
        syntax_contract_identity_from_fingerprint(fingerprint),
        identity
    );
    assert!(syntax_contract_identity_matches_current(&identity).expect("identity matches current"));

    let old_identity = syntax_contract_identity_from_fingerprint("fnv1a64:0000000000000000");
    assert!(!syntax_contract_identity_matches_current(&old_identity)
        .expect("identity mismatch is checked"));

    let identity_json = serde_json::to_string(&identity).expect("syntax contract identity json");
    let decoded_identity =
        serde_json::from_str::<SyntaxContractIdentity>(&identity_json).expect("decode identity");
    assert_eq!(decoded_identity, identity);
}

#[test]
fn validator_rejects_broken_contract() {
    let mut contract =
        canonical_terlan_syntax_contract().expect("compile canonical syntax contract");
    contract.entry_rule = Some(OwnedRule::Program);
    let expr_rule_index = contract
        .rules
        .iter()
        .position(|rule| rule.name.as_rule() == Rule::Expr)
        .expect("Expr rule index");
    contract.rules[expr_rule_index].expr.kind = EbnfGrammarExprKind::Terminal {
        value: "broken".to_string(),
    };

    let diagnostics = validate_syntax_contract(&contract);
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message.contains("entry rule")));
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message == "syntax rule Expr must reference AssignmentExpr"));
}

#[test]
fn validator_rejects_unreachable_rules() {
    let mut contract =
        canonical_terlan_syntax_contract().expect("compile canonical syntax contract");
    let mut unused = contract
        .rule(Rule::SourceSequence)
        .expect("SourceSequence rule")
        .clone();
    unused.name = OwnedRule::External("UnusedSyntax".into());
    unused.id = "rule:UnusedSyntax".to_string();
    contract.rules.push(unused);

    let diagnostics = validate_syntax_contract(&contract);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic.message == "syntax rule UnusedSyntax is unreachable from SyntaxSpec"
    }));
}

#[test]
fn canonical_rule_references_are_defined() {
    let contract = canonical_terlan_syntax_contract().expect("compile canonical syntax contract");
    let mut references = Vec::new();
    for rule in &contract.rules {
        collect_rule_references(&rule.expr, &mut references);
    }
    for name in references {
        assert!(
            contract.rule(name.as_rule()).is_some(),
            "undefined rule {name}"
        );
    }
}
