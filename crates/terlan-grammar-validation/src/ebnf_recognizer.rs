//! Test-only EBNF membership oracle. Does not use the Terlan lexer or parser.
//!
//! Earley recognition handles ambiguity, left recursion and nullable repetition.
//! Lexical roots are matched atomically against expressions derived from the EBNF.
//! Unknown predicates and resource exhaustion are errors, never rejections.

use std::collections::{BTreeMap, HashSet};

use regex::Regex;
use terlan_grammar::OwnedRule;

use terlan_grammar::ebnf::{EbnfGrammarContract, EbnfGrammarExpr, EbnfGrammarExprKind as Kind};

#[path = "ebnf_string_recognizer.rs"]
mod strings;

const LEXICAL_ROOTS: &[OwnedRule] = &[
    OwnedRule::LowerIdent,
    OwnedRule::UpperIdent,
    OwnedRule::Binding,
    OwnedRule::Int,
    OwnedRule::Float,
];
// Global keywords from the language's lexical policy. Contextual words (as, mut,
// annotation, etc.) remain identifiers. Kept independent of compiler token kinds.
const RESERVED: &[&str] = &[
    "module",
    "pub",
    "const",
    "macro",
    "constructor",
    "export",
    "import",
    "type",
    "nominal",
    "opaque",
    "trait",
    "impl",
    "implements",
    "includes",
    "for",
    "template",
    "where",
    "extends",
    "struct",
    "case",
    "try",
    "catch",
    "after",
    "let",
    "if",
    "when",
    "with",
    "and",
    "in",
    "or",
    "div",
    "rem",
];
const EOF_PREDICATE: &str = "end of input after optional whitespace and comments";
const STRING_PREDICATE: &str = "any source character except unescaped terminator";
const QUOTED_STRING_PREDICATE: &str =
    "double-quoted text with balanced interpolation islands and backslash escapes";
const RAW_PREDICATE: &str = "opaque source text whose unescaped braces are balanced";
const SQL_PREDICATE: &str = "SQL payload with balanced braces and interpolation islands outside quoted text and nested comments";

#[derive(Clone)]
enum Symbol {
    Rule(usize),
    Literal(String),
    Lexical(OwnedRule, Regex),
    End,
    InternalEntry,
    RawText,
    AdjacentRawOpen,
    TightDot,
    SelectorDot,
    SqlRawText,
    QuotedString,
    Unsupported(String),
}

struct Production {
    lhs: usize,
    rhs: Vec<Symbol>,
}

/// Independent bounded EBNF recognizer used to check generated-parser agreement.
pub struct Recognizer {
    names: BTreeMap<OwnedRule, usize>,
    productions: Vec<Production>,
    by_rule: Vec<Vec<usize>>,
    punctuation: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Item {
    production: usize,
    dot: usize,
    origin: usize,
}

#[derive(Default)]
struct Column {
    items: Vec<Item>,
    seen: HashSet<Item>,
}

impl Column {
    fn insert(&mut self, item: Item, remaining: &mut usize) -> Result<(), String> {
        if self.seen.insert(item) {
            if *remaining == 0 {
                return Err("EBNF recognition exceeded its state budget".into());
            }
            *remaining -= 1;
            self.items.push(item);
        }
        Ok(())
    }
}

impl Recognizer {
    /// Builds the independent reference recognizer from validated EBNF productions.
    /// Returns an error for duplicate rules or unsupported lexical definitions.
    pub fn new(grammar: &EbnfGrammarContract) -> Result<Self, String> {
        let mut result = Self {
            names: BTreeMap::new(),
            productions: Vec::new(),
            by_rule: vec![Vec::new(); grammar.rules.len()],
            punctuation: Vec::new(),
        };
        for (id, rule) in grammar.rules.iter().enumerate() {
            if result.names.insert(rule.name.clone(), id).is_some() {
                return Err(format!("duplicate EBNF rule {}", rule.name));
            }
        }
        for rule in &grammar.rules {
            let lhs = result.names[&rule.name];
            let symbol = if LEXICAL_ROOTS.contains(&rule.name) {
                let pattern = lexical_pattern(grammar, &rule.expr, &mut vec![rule.name.clone()])?;
                Symbol::Lexical(
                    rule.name.clone(),
                    Regex::new(&format!("^(?:{pattern})$")).map_err(|e| e.to_string())?,
                )
            } else {
                result.lower(&rule.expr)?
            };
            result.add(lhs, vec![symbol]);
        }
        Ok(result)
    }

    fn add(&mut self, lhs: usize, rhs: Vec<Symbol>) {
        self.by_rule[lhs].push(self.productions.len());
        self.productions.push(Production { lhs, rhs });
    }

    fn lower(&mut self, expr: &EbnfGrammarExpr) -> Result<Symbol, String> {
        match &expr.kind {
            Kind::Nonterminal { name } => {
                return self
                    .names
                    .get(name)
                    .copied()
                    .map(Symbol::Rule)
                    .ok_or_else(|| format!("undefined EBNF rule {name}"))
            }
            Kind::Terminal { value } => {
                if value.len() > 1
                    && value
                        .chars()
                        .all(|c| !c.is_alphanumeric() && !c.is_whitespace())
                {
                    self.punctuation.push(value.clone());
                }
                return Ok(Symbol::Literal(value.clone()));
            }
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "semicolon separating expressions inside a lambda body"
                        | "semicolon separating if clauses"
                        | "semicolon separating constructor clauses"
                        | "trailing semicolon before a closing brace"
                ) =>
            {
                return Ok(Symbol::Literal(";".into()))
            }
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "start of a named callable declaration"
                        | "start of a configuration declaration"
                ) =>
            {
                // Earley can keep the declaration and expression alternatives
                // alive together. The following authored declaration validates
                // the lookahead condition, without an LR boundary marker.
                let lhs = self.by_rule.len();
                self.by_rule.push(Vec::new());
                self.add(lhs, vec![]);
                return Ok(Symbol::Rule(lhs));
            }
            Kind::Special { text }
                if text.trim() == "annotation keyword introducing a schema declaration" =>
            {
                return Ok(Symbol::Literal("annotation".into()))
            }
            Kind::Special { text } if text.trim() == EOF_PREDICATE => return Ok(Symbol::End),
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "internal entry marker for configuration metadata"
                        | "internal entry marker for expression fragments"
                        | "internal entry marker for pattern fragments"
                        | "internal entry marker for type fragments"
                ) =>
            {
                return Ok(Symbol::InternalEntry)
            }
            Kind::Special { text } if text.trim() == RAW_PREDICATE => return Ok(Symbol::RawText),
            Kind::Special { text }
                if text.trim()
                    == "opening brace immediately adjacent to a custom raw macro name" =>
            {
                return Ok(Symbol::AdjacentRawOpen)
            }
            Kind::Special { text }
                if text.trim() == "dot followed by an opening brace after optional trivia" =>
            {
                return Ok(Symbol::SelectorDot)
            }
            Kind::Special { text }
                if text.trim() == "dot immediately followed by a name or private field marker" =>
            {
                return Ok(Symbol::TightDot)
            }
            Kind::Special { text }
                if text.trim() == "arrow starting a typed function or constructor body" =>
            {
                return Ok(Symbol::Literal("->".into()))
            }
            Kind::Special { text } if text.trim() == SQL_PREDICATE => {
                return Ok(Symbol::SqlRawText)
            }
            Kind::Special { text } if text.trim() == QUOTED_STRING_PREDICATE => {
                return Ok(Symbol::QuotedString)
            }
            // The independent membership oracle can defer the contextual lambda
            // decision to the enclosing EBNF production and its closing arrow.
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "opening parenthesis of a lambda expression"
                        | "opening parenthesis of an untyped function clause"
                        | "opening parenthesis of a receiver declaration"
                ) =>
            {
                return Ok(Symbol::Literal("(".into()));
            }
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "opening bracket of generic arguments followed by call parentheses"
                        | "opening bracket of a binary layout"
                ) =>
            {
                return Ok(Symbol::Literal("[".into()));
            }
            Kind::Special { text }
                if matches!(
                    text.trim(),
                    "opening brace of a nominal keyed value or pattern"
                        | "opening brace of a built-in HTML raw block"
                ) =>
            {
                return Ok(Symbol::Literal("{".into()));
            }
            Kind::Special { text }
                if text.trim() == "pattern followed by <- in binding position" =>
            {
                let pattern = *self
                    .names
                    .get(&OwnedRule::Pattern)
                    .ok_or("refutable prefix requires Pattern")?;
                let lhs = self.by_rule.len();
                self.by_rule.push(Vec::new());
                self.punctuation.push("<-".into());
                self.add(
                    lhs,
                    vec![Symbol::Rule(pattern), Symbol::Literal("<-".into())],
                );
                return Ok(Symbol::Rule(lhs));
            }
            Kind::Special { text } => return Ok(Symbol::Unsupported(text.clone())),
            Kind::CharacterClass { chars } => {
                return Ok(Symbol::Unsupported(format!("character class {chars}")))
            }
            _ => {}
        }
        let lhs = self.by_rule.len();
        self.by_rule.push(Vec::new());
        match &expr.kind {
            Kind::Sequence { items } => {
                let rhs = items
                    .iter()
                    .map(|item| self.lower(item))
                    .collect::<Result<_, _>>()?;
                self.add(lhs, rhs);
            }
            Kind::Alternation { items } => {
                for item in items {
                    let symbol = self.lower(item)?;
                    self.add(lhs, vec![symbol]);
                }
            }
            Kind::Group { expr } => {
                let symbol = self.lower(expr)?;
                self.add(lhs, vec![symbol]);
            }
            Kind::Optional { expr: inner }
            | Kind::Repetition { expr: inner }
            | Kind::OneOrMore { expr: inner } => {
                let symbol = self.lower(inner)?;
                if !matches!(&expr.kind, Kind::OneOrMore { .. }) {
                    self.add(lhs, vec![]);
                }
                self.add(lhs, vec![symbol.clone()]);
                if !matches!(&expr.kind, Kind::Optional { .. }) {
                    self.add(lhs, vec![symbol, Symbol::Rule(lhs)]);
                }
            }
            _ => unreachable!(),
        }
        Ok(Symbol::Rule(lhs))
    }

    /// Checks whether the complete source matches an entry rule.
    /// Inputs over 16 KiB, unknown entries, and exhausted recognition budgets fail.
    pub fn recognizes(&self, entry: OwnedRule, source: &str) -> Result<bool, String> {
        self.recognizes_with_budget(entry, source, 250_000)
    }

    fn recognizes_with_budget(
        &self,
        entry: OwnedRule,
        source: &str,
        mut budget: usize,
    ) -> Result<bool, String> {
        if source.len() > 16_384 {
            return Err("EBNF reference input exceeds 16 KiB".into());
        }
        let root = *self
            .names
            .get(&entry)
            .ok_or_else(|| format!("unknown entry rule {entry}"))?;
        let mut chart: Vec<Column> = (0..=source.len()).map(|_| Column::default()).collect();
        for &production in &self.by_rule[root] {
            chart[0].insert(
                Item {
                    production,
                    dot: 0,
                    origin: 0,
                },
                &mut budget,
            )?;
        }
        let mut unsupported = None;
        for position in 0..=source.len() {
            let mut cursor = 0;
            while cursor < chart[position].items.len() {
                let item = chart[position].items[cursor];
                cursor += 1;
                let production = &self.productions[item.production];
                match production.rhs.get(item.dot) {
                    None => {
                        if production.lhs == root
                            && item.origin == 0
                            && skip_trivia(source, position)? == source.len()
                        {
                            return Ok(true);
                        }
                        let waiting = chart[item.origin].items.clone();
                        for previous in waiting {
                            if matches!(self.productions[previous.production].rhs.get(previous.dot), Some(Symbol::Rule(rule)) if *rule == production.lhs)
                            {
                                chart[position].insert(
                                    Item {
                                        dot: previous.dot + 1,
                                        ..previous
                                    },
                                    &mut budget,
                                )?;
                            }
                        }
                    }
                    Some(Symbol::Rule(rule)) => {
                        for &production in &self.by_rule[*rule] {
                            chart[position].insert(
                                Item {
                                    production,
                                    dot: 0,
                                    origin: position,
                                },
                                &mut budget,
                            )?;
                        }
                        // A nullable completion may have been processed before this
                        // waiting item was inserted in the same column.
                        let nullable = chart[position].items.iter().any(|done| {
                            let candidate = &self.productions[done.production];
                            done.origin == position
                                && candidate.lhs == *rule
                                && done.dot == candidate.rhs.len()
                        });
                        if nullable {
                            chart[position].insert(
                                Item {
                                    dot: item.dot + 1,
                                    ..item
                                },
                                &mut budget,
                            )?;
                        }
                    }
                    Some(Symbol::Unsupported(description)) => {
                        unsupported = Some(description.clone())
                    }
                    Some(symbol) => {
                        if let Some(end) = self.scan(symbol, source, position)? {
                            chart[end].insert(
                                Item {
                                    dot: item.dot + 1,
                                    ..item
                                },
                                &mut budget,
                            )?;
                        }
                    }
                }
            }
        }
        match unsupported {
            Some(description) => Err(format!(
                "recognition requires unsupported EBNF predicate: {description}"
            )),
            None => Ok(false),
        }
    }

    fn scan(
        &self,
        symbol: &Symbol,
        source: &str,
        position: usize,
    ) -> Result<Option<usize>, String> {
        // Raw payloads include their leading whitespace and comments. The
        // closing brace belongs to BalancedRawBlock, not to this predicate.
        if matches!(symbol, Symbol::RawText) {
            return Ok(raw_text_end(source, position));
        }
        if matches!(symbol, Symbol::AdjacentRawOpen) {
            return Ok(source[position..].starts_with('{').then_some(position + 1));
        }
        if matches!(symbol, Symbol::SqlRawText) {
            return Ok(sql_raw_text_end(source, position));
        }
        let start = skip_trivia(source, position)?;
        let rest = &source[start..];
        let length = match symbol {
            Symbol::SelectorDot => {
                return Ok((rest.starts_with('.')
                    && source[skip_trivia(source, start + 1)?..].starts_with('{'))
                .then_some(start + 1))
            }
            Symbol::TightDot => {
                return Ok((rest.starts_with('.')
                    && rest[1..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '#'))
                .then_some(start + 1))
            }
            Symbol::QuotedString => return Ok(strings::quoted_end(rest).map(|end| start + end)),
            Symbol::End => return Ok((start == source.len()).then_some(start)),
            Symbol::Literal(value) if rest.starts_with(value) => {
                let end = value.len();
                if value.chars().last().is_some_and(ident_continue)
                    && rest[end..].chars().next().is_some_and(ident_continue)
                {
                    return Ok(None);
                }
                if self.punctuation.iter().any(|longer| {
                    longer.len() > end
                        && longer.starts_with(value.as_str())
                        && rest.starts_with(longer)
                }) {
                    return Ok(None);
                }
                end
            }
            Symbol::Lexical(name, pattern) => {
                let end = lexeme_end(rest);
                let value = &rest[..end];
                if end == 0
                    || !pattern.is_match(value)
                    || (matches!(name, OwnedRule::LowerIdent | OwnedRule::Binding)
                        && RESERVED.contains(&value))
                {
                    return Ok(None);
                }
                end
            }
            _ => return Ok(None),
        };
        Ok(Some(start + length))
    }
}

fn raw_text_end(source: &str, start: usize) -> Option<usize> {
    let mut characters = source[start..].char_indices().peekable();
    let mut depth = 0usize;
    while let Some((offset, character)) = characters.next() {
        match character {
            '\\' => {
                characters.next()?;
            }
            '"' | '\'' => loop {
                let (_, next) = characters.next()?;
                if next == '\\' {
                    characters.next()?;
                } else if next == character {
                    break;
                }
            },
            '/' if characters.peek().is_some_and(|(_, next)| *next == '/') => {
                for (_, next) in characters.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '/' if characters.peek().is_some_and(|(_, next)| *next == '*') => {
                characters.next();
                loop {
                    let (_, next) = characters.next()?;
                    if next == '*' && characters.peek().is_some_and(|(_, next)| *next == '/') {
                        characters.next();
                        break;
                    }
                }
            }
            '{' => depth += 1,
            '}' if depth == 0 => return Some(start + offset),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

// Independently implements the SQL lexical predicate; no compiler SQL helpers.
fn sql_raw_text_end(source: &str, mut index: usize) -> Option<usize> {
    let tag = Regex::new(r"^\$(?:[A-Za-z_][A-Za-z0-9_]*)?\$").expect("SQL delimiter pattern");
    let mut depth = 0usize;
    while index < source.len() {
        let rest = &source[index..];
        if rest.starts_with("--") {
            index += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            index += 2;
            let mut comments = 1usize;
            while comments > 0 {
                let tail = &source[index..];
                if tail.starts_with("/*") {
                    comments += 1;
                    index += 2;
                } else if tail.starts_with("*/") {
                    comments -= 1;
                    index += 2;
                } else {
                    index += tail.chars().next()?.len_utf8();
                }
            }
            continue;
        }
        let character = rest.chars().next()?;
        if matches!(character, '\'' | '"') {
            index += 1;
            loop {
                let next = source[index..].chars().next()?;
                index += next.len_utf8();
                if next == character {
                    if source[index..].starts_with(character) {
                        index += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        if rest.starts_with("${") {
            index = sql_interpolation_end(source, index + 2)?;
            continue;
        }
        if character == '$'
            && source[..index].chars().next_back().is_none_or(|previous| {
                !previous.is_alphanumeric() && previous != '_' && previous != '$'
            })
        {
            if let Some(delimiter) = tag.find(rest) {
                let tail = &rest[delimiter.end()..];
                index += delimiter.end() + tail.find(delimiter.as_str())? + delimiter.end();
                continue;
            }
        }
        match character {
            '\\' => index += source[index + 1..].chars().next()?.len_utf8(),
            '{' => depth += 1,
            '}' if depth == 0 => return Some(index),
            '}' => depth -= 1,
            _ => {}
        }
        index += character.len_utf8();
    }
    None
}

fn sql_interpolation_end(source: &str, mut index: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut quote = None;
    while let Some(character) = source[index..].chars().next() {
        index += character.len_utf8();
        if let Some(delimiter) = quote {
            if delimiter == '"' && character == '\\' {
                index += source[index..].chars().next()?.len_utf8();
            } else if character == delimiter {
                quote = None;
            }
        } else {
            match character {
                '\'' | '"' => quote = Some(character),
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn lexeme_end(source: &str) -> usize {
    let bytes = source.as_bytes();
    let Some(&first) = bytes.first() else {
        return 0;
    };
    if first == b'"' {
        let mut escaped = false;
        for (offset, c) in source[1..].char_indices() {
            if !escaped && c == '"' {
                return offset + 2;
            }
            escaped = !escaped && c == '\\';
        }
        return 0;
    }
    if first.is_ascii_alphabetic() || first == b'_' {
        return bytes
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
            .count();
    }
    if first.is_ascii_digit() {
        let mut end = 1;
        while end < bytes.len() {
            let c = bytes[end];
            if c.is_ascii_alphanumeric()
                || c == b'_'
                || (c == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit))
                || (matches!(c, b'+' | b'-')
                    && matches!(bytes[end - 1], b'e' | b'E')
                    && !source.starts_with("0x"))
            {
                end += 1;
            } else {
                break;
            }
        }
        return end;
    }
    0
}

fn skip_trivia(source: &str, mut position: usize) -> Result<usize, String> {
    loop {
        let rest = &source[position..];
        let trimmed = rest.trim_start_matches(char::is_whitespace);
        position += rest.len() - trimmed.len();
        if trimmed.starts_with("//") {
            position += trimmed.find('\n').unwrap_or(trimmed.len());
        } else if let Some(comment) = trimmed.strip_prefix("/*") {
            let end = comment
                .find("*/")
                .ok_or("unterminated block comment in EBNF input")?;
            position += end + 4;
        } else {
            return Ok(position);
        }
    }
}

fn lexical_pattern(
    grammar: &EbnfGrammarContract,
    expr: &EbnfGrammarExpr,
    stack: &mut Vec<OwnedRule>,
) -> Result<String, String> {
    Ok(match &expr.kind {
        Kind::Terminal { value } => regex::escape(value),
        Kind::Nonterminal { name } => {
            if stack.contains(name) {
                return Err(format!("recursive lexical rule {name}"));
            }
            let rule = grammar
                .rule(name.as_rule())
                .ok_or_else(|| format!("undefined lexical rule {name}"))?;
            stack.push(name.clone());
            let pattern = lexical_pattern(grammar, &rule.expr, stack)?;
            stack.pop();
            pattern
        }
        Kind::Sequence { items } | Kind::Alternation { items } => {
            let parts = items
                .iter()
                .map(|item| lexical_pattern(grammar, item, stack))
                .collect::<Result<Vec<_>, _>>()?;
            format!(
                "(?:{})",
                parts.join(if matches!(&expr.kind, Kind::Alternation { .. }) {
                    "|"
                } else {
                    ""
                })
            )
        }
        Kind::Optional { expr: inner }
        | Kind::Repetition { expr: inner }
        | Kind::OneOrMore { expr: inner }
        | Kind::Group { expr: inner } => {
            let suffix = match &expr.kind {
                Kind::Optional { .. } => "?",
                Kind::Repetition { .. } => "*",
                Kind::OneOrMore { .. } => "+",
                _ => "",
            };
            format!("(?:{}){suffix}", lexical_pattern(grammar, inner, stack)?)
        }
        Kind::Special { text } if text.trim() == STRING_PREDICATE => {
            r#"(?:\\[\s\S]|[^"\\])"#.into()
        }
        _ => return Err("this lexical grammar expression is not supported".to_string()),
    })
}

#[cfg(test)]
#[path = "ebnf_recognizer_test.rs"]
mod tests;
