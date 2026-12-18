//! Small nonrecursive token aliases can be expanded without introducing a second
//! grammar. Preserve their semantic actions (and named tree nodes), but avoid
//! forcing an LR reduction before the surrounding production can disambiguate.
use std::collections::{BTreeMap, BTreeSet};
use terlan_grammar::ebnf::{EbnfGrammarExpr, EbnfGrammarExprKind as Kind};

pub(crate) fn lexical_alias(
    name: &str,
    rules: &BTreeMap<&str, &EbnfGrammarExpr>,
    lexical: &[&str],
) -> bool {
    // Inline token aliases, not complete small productions. Their expansions
    // multiply at every use site; the former limit of 32 produced tens of
    // thousands of action functions in the source parser. Sixteen retains the
    // contextual-name aliases while keeping compound syntax as LR reductions.
    // The full grammar must still construct without conflicts.
    fn cost<'a>(
        expr: &'a EbnfGrammarExpr,
        rules: &BTreeMap<&'a str, &'a EbnfGrammarExpr>,
        lexical: &[&str],
        active: &mut BTreeSet<&'a str>,
    ) -> Option<usize> {
        let value = match &expr.kind {
            Kind::Terminal { .. } | Kind::Special { .. } => 1,
            Kind::Nonterminal { name } if lexical.contains(&name.as_str()) => 1,
            Kind::Nonterminal { name } => {
                if !active.insert(name.as_str()) {
                    return None;
                }
                let result = cost(rules.get(name.as_str())?, rules, lexical, active);
                active.remove(name.as_str());
                return result;
            }
            Kind::Group { expr } => return cost(expr, rules, lexical, active),
            Kind::Optional { expr } | Kind::Repetition { expr } | Kind::OneOrMore { expr } => {
                // LALRPOP retains its generated repetition nonterminal; only
                // the named wrapper is inlined, so expansion remains bounded.
                1 + cost(expr, rules, lexical, active)?
            }
            Kind::Alternation { items } => {
                let mut total = 0usize;
                for item in items {
                    total = total.checked_add(cost(item, rules, lexical, active)?)?;
                }
                total
            }
            Kind::Sequence { items } => {
                let mut total = 1usize;
                for item in items {
                    total = total.checked_mul(1 + cost(item, rules, lexical, active)?)?;
                }
                total
            }
            _ => return None,
        };
        (value <= 16).then_some(value)
    }
    lexical.contains(&name)
        || rules
            .get(name)
            .is_some_and(|expr| cost(expr, rules, lexical, &mut BTreeSet::from([name])).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use terlan_grammar::ebnf::compile_ebnf;
    #[test]
    fn expansion_is_finite_bounded_and_stops_at_lexical_roots() {
        let grammar = compile_ebnf("Name ::= Letter { Letter } . Letter ::= \"a\" | \"b\" . Alias ::= Name . Recursive ::= Recursive | \"x\" . Triplet ::= Letter Letter Letter . Huge ::= Letter Letter Letter Letter Letter Letter .").unwrap();
        let rules = grammar
            .rules
            .iter()
            .map(|rule| (rule.name.as_str(), &rule.expr))
            .collect();
        assert!(lexical_alias("Alias", &rules, &["Name"]));
        assert!(lexical_alias("Alias", &rules, &[]));
        assert!(lexical_alias("Letter", &rules, &[]));
        assert!(!lexical_alias("Recursive", &rules, &[]));
        assert!(!lexical_alias("Triplet", &rules, &[]));
        assert!(!lexical_alias("Huge", &rules, &[]));
    }
}
