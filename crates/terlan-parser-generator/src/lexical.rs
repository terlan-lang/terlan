//! Derives scanner regular expressions from the same authored EBNF productions.
//! Scanner configuration selects token boundaries, never replacement patterns.

use crate::{error, GenerationError};
use std::collections::{BTreeMap, BTreeSet};
use terlan_grammar::ebnf::{EbnfGrammarExpr, EbnfGrammarExprKind as Kind};

pub(crate) fn patterns(
    rules: &BTreeMap<&str, &EbnfGrammarExpr>,
    roots: &[&str],
    nullable: &BTreeSet<&str>,
) -> Result<BTreeMap<String, String>, GenerationError> {
    let mut output = BTreeMap::new();
    for name in roots {
        let expr = rules.get(name).ok_or_else(|| GenerationError {
            rule: (*name).into(),
            start: 0,
            end: 0,
            message: "undefined lexical rule".into(),
        })?;
        if nullable.contains(name) {
            return Err(error(name, expr, "lexical rule can match empty input"));
        }
        let regex = expand(name, expr, rules, &mut BTreeSet::from([*name]))?;
        output.insert((*name).into(), regex);
    }
    Ok(output)
}

fn expand<'a>(
    root: &str,
    expr: &'a EbnfGrammarExpr,
    rules: &BTreeMap<&'a str, &'a EbnfGrammarExpr>,
    active: &mut BTreeSet<&'a str>,
) -> Result<String, GenerationError> {
    Ok(match &expr.kind {
        Kind::Terminal { value } => {
            let mut escaped = String::new();
            for character in value.chars() {
                if "\\.^$|?*+()[]{}".contains(character) {
                    escaped.push('\\');
                }
                escaped.push(character);
            }
            escaped
        }
        Kind::Nonterminal { name } => {
            let child = rules
                .get(name.as_str())
                .ok_or_else(|| error(root, expr, "undefined lexical reference"))?;
            if !active.insert(name.as_str()) {
                return Err(error(
                    root,
                    expr,
                    "recursive lexical rule requires explicit regular factoring",
                ));
            }
            let expanded = expand(root, child, rules, active)?;
            active.remove(name.as_str());
            expanded
        }
        Kind::Sequence { items } => {
            let mut result = String::new();
            for item in items {
                result.push_str(&expand(root, item, rules, active)?);
            }
            result
        }
        Kind::Alternation { items } => {
            let parts = items
                .iter()
                .map(|item| expand(root, item, rules, active))
                .collect::<Result<Vec<_>, _>>()?;
            format!("(?:{})", parts.join("|"))
        }
        Kind::Group { expr } => format!("(?:{})", expand(root, expr, rules, active)?),
        Kind::Optional { expr } => format!("(?:{})?", expand(root, expr, rules, active)?),
        Kind::Repetition { expr } => format!("(?:{})*", expand(root, expr, rules, active)?),
        Kind::OneOrMore { expr } => format!("(?:{})+", expand(root, expr, rules, active)?),
        Kind::CharacterClass { .. } | Kind::Special { .. } => {
            return Err(error(
                root,
                expr,
                "lexical predicate is not a regular EBNF production",
            ))
        }
    })
}

/// Parser reachability stops at lexical roots: their character productions are
/// scanner input and must not become additional character tokens in the parser.
pub(crate) fn parser_rules<'a>(
    rules: &BTreeMap<&'a str, &'a EbnfGrammarExpr>,
    entries: &[&'a str],
    lexical: &[&str],
) -> BTreeSet<&'a str> {
    fn visit<'a>(expr: &'a EbnfGrammarExpr, names: &mut Vec<&'a str>) {
        match &expr.kind {
            Kind::Nonterminal { name } => names.push(name.as_str()),
            Kind::Sequence { items } | Kind::Alternation { items } => {
                for item in items {
                    visit(item, names);
                }
            }
            Kind::Optional { expr }
            | Kind::Repetition { expr }
            | Kind::Group { expr }
            | Kind::OneOrMore { expr } => visit(expr, names),
            _ => {}
        }
    }
    let mut pending = entries.to_vec();
    let mut found = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !found.insert(name) || lexical.contains(&name) {
            continue;
        }
        if let Some(expr) = rules.get(name) {
            visit(expr, &mut pending);
        }
    }
    found
}
