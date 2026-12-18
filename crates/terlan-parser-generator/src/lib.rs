//! Deterministic EBNF-to-LALRPOP emission. No source-language productions live here.
//!
//! This first generation boundary supports token literals and EBNF composition.
//! Scanner predicates require an explicit lexical contract, rather than being
//! silently accepted or replaced by an independently authored grammar.

use std::collections::{BTreeMap, BTreeSet};
mod inline;
mod lexical;
pub mod terlan;

use terlan_grammar::ebnf::{EbnfGrammarContract, EbnfGrammarExpr, EbnfGrammarExprKind as Kind};
use terlan_grammar::Rule;

/// Parser-generation failure identifying the grammar rule and source byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationError {
    pub rule: String,
    pub start: usize,
    pub end: usize,
    pub message: String,
}

impl std::fmt::Display for GenerationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}..{}: {}",
            self.rule, self.start, self.end, self.message
        )
    }
}
impl std::error::Error for GenerationError {}

/// Emits complete LALRPOP source. Entries are EBNF rule names, not productions.
pub fn generate(
    grammar: &EbnfGrammarContract,
    entries: &[Rule<'_>],
) -> Result<String, GenerationError> {
    generate_internal(grammar, entries, None, &[]).map(|result| result.source)
}

/// Build artifact for an external scanner. Terminal IDs are deterministic and
/// derived from the grammar, including explicitly bound scanner predicates.
#[derive(Debug)]
pub struct GeneratedParser {
    pub source: String,
    pub terminals: Vec<String>,
    pub scanner_source: Option<String>,
}

/// Binds special predicates to scanner tokens without supplying any productions.
/// Unknown predicates and unused bindings are errors.
pub fn generate_with_scanner(
    grammar: &EbnfGrammarContract,
    entries: &[Rule<'_>],
    predicates: &[&str],
) -> Result<GeneratedParser, GenerationError> {
    generate_internal(grammar, entries, Some(predicates), &[])
}

/// Selects character-level EBNF rules for scanner generation. Their regular
/// expressions are derived from the grammar, not authored in another file.
pub fn generate_with_lexical_rules(
    grammar: &EbnfGrammarContract,
    entries: &[Rule<'_>],
    predicates: &[&str],
    lexical_roots: &[Rule<'_>],
) -> Result<GeneratedParser, GenerationError> {
    generate_internal(grammar, entries, Some(predicates), lexical_roots)
}

fn generate_internal(
    grammar: &EbnfGrammarContract,
    entries: &[Rule<'_>],
    predicates: Option<&[&str]>,
    lexical_roots: &[Rule<'_>],
) -> Result<GeneratedParser, GenerationError> {
    let entries: Vec<_> = entries.iter().map(|entry| entry.as_str()).collect();
    let lexical_roots: Vec<_> = lexical_roots.iter().map(|root| root.as_str()).collect();
    let mut rules = BTreeMap::new();
    for rule in &grammar.rules {
        if !valid_name(rule.name.as_str()) {
            return Err(error(
                rule.name.as_str(),
                &rule.expr,
                "invalid rule identifier",
            ));
        }
        if rules.insert(rule.name.as_str(), &rule.expr).is_some() {
            return Err(error(rule.name.as_str(), &rule.expr, "duplicate rule"));
        }
    }
    if entries.is_empty() || entries.iter().any(|entry| !rules.contains_key(entry)) {
        return Err(GenerationError {
            rule: String::new(),
            start: 0,
            end: 0,
            message: "at least one defined entry rule is required".into(),
        });
    }
    let mut nullable = BTreeSet::new();
    loop {
        let before = nullable.len();
        for (name, expr) in &rules {
            if is_nullable(expr, &nullable) {
                nullable.insert(*name);
            }
        }
        if before == nullable.len() {
            break;
        }
    }
    let lexical_patterns = lexical::patterns(&rules, &lexical_roots, &nullable)?;
    let reachable = lexical::parser_rules(&rules, &entries, &lexical_roots);
    let mut emitter = Emitter {
        rules: &rules,
        nullable,
        helpers: Vec::new(),
        ordinal: 0,
        predicates: predicates.unwrap_or_default().iter().copied().collect(),
        used_predicates: BTreeSet::new(),
        terminals: BTreeSet::new(),
    };
    let mut output = String::from(
        "// Generated from EBNF. Do not edit.\nuse terlan_grammar::tree::SyntaxNode;\nuse terlan_grammar::Rule;\ngrammar;\n\n",
    );
    for rule in &grammar.rules {
        if !lexical_roots.is_empty() && !reachable.contains(rule.name.as_str()) {
            continue;
        }
        let helper = if lexical_patterns.contains_key(rule.name.as_str()) {
            let terminal = format!("@lexical:{}", rule.name);
            emitter.terminals.insert(terminal.clone());
            let helper = format!("EbnfGeneratedLexical{}", emitter.ordinal);
            emitter.ordinal += 1;
            let literal = quoted(&terminal);
            emitter.helpers.push(format!("#[inline]\n{helper}: Vec<SyntaxNode> = <start:@L> {literal} <end:@R> => vec![SyntaxNode::terminal({literal}, start, end)];\n"));
            helper
        } else {
            emitter.expression(rule.name.as_str(), &rule.expr)?
        };
        let public = if entries.contains(&rule.name.as_str()) {
            "pub "
        } else {
            ""
        };
        if public.is_empty() && inline::lexical_alias(rule.name.as_str(), &rules, &lexical_roots) {
            output.push_str("#[inline]\n");
        }
        let identity = match rule.name.as_rule().rust_variant() {
            Some(variant) => format!("Rule::{variant}"),
            None => format!("Rule::External({})", quoted(rule.name.as_str())),
        };
        output.push_str(&format!(
            "{public}{}: SyntaxNode = <start:@L> <children:{helper}> <end:@R> => SyntaxNode::rule({}, start, end, children);\n",
            rule.name, identity,
        ));
    }
    for helper in emitter.helpers {
        output.push_str(&helper);
    }
    let terminals: Vec<_> = emitter.terminals.into_iter().collect();
    let mut scanner_source = None;
    if predicates.is_some() {
        if emitter.used_predicates != emitter.predicates {
            return Err(GenerationError {
                rule: String::new(),
                start: 0,
                end: 0,
                message: "scanner contract contains an unused predicate".into(),
            });
        }
        output.insert_str(0, "use super::scanner_tokens::Token;\n");
        output.push_str(
            "\nextern {\n type Location = usize;\n type Error = String;\n enum Token {\n",
        );
        let mut scanner = String::from("// Generated terminal ABI. Do not edit.\n#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum Token {\n");
        for (id, terminal) in terminals.iter().enumerate() {
            output.push_str(&format!("{} => Token::T{id},\n", quoted(terminal)));
            scanner.push_str(&format!("T{id},\n"));
        }
        output.push_str("}\n}\n");
        scanner.push_str("}\npub const TERMINALS: &[(&str, Token)] = &[\n");
        for (id, terminal) in terminals.iter().enumerate() {
            scanner.push_str(&format!("({}, Token::T{id}),\n", quoted(terminal)));
        }
        scanner.push_str("];\n");
        scanner.push_str("pub const LEXICAL_RULES: &[(&str, Token)] = &[\n");
        for (name, pattern) in &lexical_patterns {
            if let Some(id) = terminals
                .iter()
                .position(|terminal| *terminal == format!("@lexical:{name}"))
            {
                scanner.push_str(&format!("({}, Token::T{id}),\n", quoted(pattern)));
            }
        }
        scanner.push_str("];\n");
        scanner_source = Some(scanner);
    }
    Ok(GeneratedParser {
        source: output,
        terminals,
        scanner_source,
    })
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with("EbnfGenerated")
}
fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("string serialization")
}
fn error(rule: &str, expr: &EbnfGrammarExpr, message: &str) -> GenerationError {
    GenerationError {
        rule: rule.into(),
        start: expr.span.start,
        end: expr.span.end,
        message: message.into(),
    }
}
fn is_nullable(expr: &EbnfGrammarExpr, nullable: &BTreeSet<&str>) -> bool {
    match &expr.kind {
        Kind::Nonterminal { name } => nullable.contains(name.as_str()),
        Kind::Sequence { items } => items.iter().all(|item| is_nullable(item, nullable)),
        Kind::Alternation { items } => items.iter().any(|item| is_nullable(item, nullable)),
        Kind::Group { expr } | Kind::OneOrMore { expr } => is_nullable(expr, nullable),
        Kind::Optional { .. } | Kind::Repetition { .. } => true,
        _ => false,
    }
}
struct Emitter<'a> {
    rules: &'a BTreeMap<&'a str, &'a EbnfGrammarExpr>,
    nullable: BTreeSet<&'a str>,
    helpers: Vec<String>,
    ordinal: usize,
    predicates: BTreeSet<&'a str>,
    used_predicates: BTreeSet<&'a str>,
    terminals: BTreeSet<String>,
}
impl Emitter<'_> {
    fn expression(
        &mut self,
        rule: &str,
        expr: &EbnfGrammarExpr,
    ) -> Result<String, GenerationError> {
        let name = format!("EbnfGenerated{}", self.ordinal);
        self.ordinal += 1;
        let body = match &expr.kind {
            Kind::Nonterminal { name } => {
                if !self.rules.contains_key(name.as_str()) {
                    return Err(error(rule, expr, &format!("undefined rule `{name}`")));
                }
                format!("<node:{name}> => vec![node]")
            }
            Kind::Terminal { value } => {
                if value.is_empty() {
                    return Err(error(
                        rule,
                        expr,
                        "empty terminal is not a token; use an empty sequence",
                    ));
                }
                if value.starts_with("@predicate:") || value.starts_with("@lexical:") {
                    return Err(error(rule, expr, "reserved scanner terminal prefix"));
                }
                self.terminals.insert(value.clone());
                let value = quoted(value);
                format!("<start:@L> {value} <end:@R> => vec![SyntaxNode::terminal({value}, start, end)]")
            }
            Kind::Sequence { items } => {
                let mut captures = Vec::new();
                let mut values = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let helper = self.expression(rule, item)?;
                    captures.push(format!("<part{i}:{helper}>"));
                    values.push(format!("part{i}"));
                }
                if items.is_empty() {
                    "=> Vec::new()".into()
                } else {
                    format!(
                        "{} => [{}].into_iter().flatten().collect()",
                        captures.join(" "),
                        values.join(", ")
                    )
                }
            }
            Kind::Alternation { items } => {
                let mut alternatives = Vec::new();
                for item in items {
                    let helper = self.expression(rule, item)?;
                    alternatives.push(format!("<nodes:{helper}> => nodes"));
                }
                alternatives.join(",\n")
            }
            Kind::Group { expr } => {
                let helper = self.expression(rule, expr)?;
                format!("<nodes:{helper}> => nodes")
            }
            Kind::Optional { expr } => {
                let helper = self.expression(rule, expr)?;
                format!("<nodes:{helper}?> => nodes.unwrap_or_default()")
            }
            Kind::Repetition { expr: inner } | Kind::OneOrMore { expr: inner } => {
                if is_nullable(inner, &self.nullable) {
                    return Err(error(rule, expr, "repetition body can match empty input"));
                }
                let helper = self.expression(rule, inner)?;
                let op = if matches!(expr.kind, Kind::OneOrMore { .. }) {
                    "+"
                } else {
                    "*"
                };
                format!("<parts:{helper}{op}> => parts.into_iter().flatten().collect()")
            }
            Kind::Special { text } if self.predicates.contains(text.as_str()) => {
                let predicate = *self.predicates.get(text.as_str()).expect("bound predicate");
                self.used_predicates.insert(predicate);
                let terminal = format!("@predicate:{text}");
                self.terminals.insert(terminal.clone());
                let terminal = quoted(&terminal);
                format!("<start:@L> {terminal} <end:@R> => vec![SyntaxNode::terminal({terminal}, start, end)]")
            }
            Kind::CharacterClass { .. } | Kind::Special { .. } => {
                return Err(error(
                    rule,
                    expr,
                    "lexical predicate requires an explicit scanner binding",
                ));
            }
        };
        self.helpers.push(format!(
            "\n#[inline]\n{name}: Vec<SyntaxNode> = {{\n{body},\n}};\n"
        ));
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terlan_grammar::ebnf::compile_ebnf;

    #[test]
    fn rejects_unmapped_and_invalid_grammar_without_fallback() {
        for (source, expected) in [
            ("Start ::= Missing .", "undefined rule"),
            ("Start ::= ? arbitrary source code ? .", "scanner binding"),
            ("Start ::= { [ \"x\" ] } .", "match empty"),
            ("Start ::= { Other } . Other ::= [ \"x\" ] .", "match empty"),
            ("Start ::= \"a\" . Start ::= \"b\" .", "duplicate rule"),
        ] {
            let grammar = compile_ebnf(source).unwrap();
            let error = generate(&grammar, &[Rule::External("Start")]).unwrap_err();
            assert!(error.message.contains(expected), "{error}");
        }
    }
    #[test]
    fn deterministic_output_depends_on_ebnf_productions() {
        let grammar = compile_ebnf("Start ::= [ \"x\" ] { \"y\" } .").unwrap();
        let output = generate(&grammar, &[Rule::External("Start")]).unwrap();
        assert_eq!(
            output,
            generate(&grammar, &[Rule::External("Start")]).unwrap()
        );
        let changed = compile_ebnf("Start ::= [ \"z\" ] { \"y\" } .").unwrap();
        assert_ne!(
            output,
            generate(&changed, &[Rule::External("Start")]).unwrap()
        );
    }

    #[test]
    fn lexical_contract_rejects_invalid_token_definitions() {
        for (source, expected) in [
            ("Start ::= Word . Word ::= [ \"a\" ] .", "match empty"),
            (
                "Start ::= Word . Word ::= \"a\" [ Word ] .",
                "recursive lexical",
            ),
            ("Start ::= Word . Word ::= Missing .", "undefined lexical"),
            ("Start ::= Word . Word ::= ? custom ? .", "not a regular"),
        ] {
            let grammar = compile_ebnf(source).unwrap();
            let error = generate_with_lexical_rules(
                &grammar,
                &[Rule::External("Start")],
                &[],
                &[Rule::External("Word")],
            )
            .unwrap_err();
            assert!(error.message.contains(expected), "{error}");
        }
    }

    #[test]
    fn scanner_terminals_cannot_impersonate_generated_tokens() {
        for prefix in ["@predicate:", "@lexical:"] {
            let grammar = compile_ebnf(&format!("Start ::= \"{prefix}Word\" .")).unwrap();
            let error =
                generate_with_scanner(&grammar, &[Rule::External("Start")], &[]).unwrap_err();
            assert!(error.message.contains("reserved scanner"), "{error}");
        }
    }
}
