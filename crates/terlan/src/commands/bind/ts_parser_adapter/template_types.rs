//! Specializes TypeScript template literals over known declaration types.

use super::{ActiveAliases, Evaluator, TsPrimitiveType, TsTypeRef};
use std::collections::BTreeMap;

type Inferences = BTreeMap<String, TsTypeRef>;

pub(super) enum TemplateMatch {
    Matched(Inferences),
    Rejected,
    Unknown,
}

impl Evaluator {
    pub(super) fn expand_template(
        &self,
        strings: &[String],
        holes: &[TsTypeRef],
        active: &mut ActiveAliases,
    ) -> Option<TsTypeRef> {
        const MAX_ALTERNATIVES: usize = 256;
        let (first, suffixes) = strings.split_first()?;
        let mut templates = vec![Template::new(first.clone())];
        for (hole, suffix) in holes.iter().zip(suffixes) {
            let values = match self.operand(hole, active) {
                TsTypeRef::Never => return Some(TsTypeRef::Never),
                TsTypeRef::Union(values) => values,
                TsTypeRef::Primitive(TsPrimitiveType::Boolean) => {
                    vec![
                        TsTypeRef::BooleanLiteral(false),
                        TsTypeRef::BooleanLiteral(true),
                    ]
                }
                value => vec![value],
            };
            if templates.len().saturating_mul(values.len()) > MAX_ALTERNATIVES {
                return None;
            }
            templates = templates
                .into_iter()
                .flat_map(|template| {
                    values.iter().map(move |value| {
                        let mut template = template.clone();
                        template.append(value, suffix)?;
                        Some(template)
                    })
                })
                .collect::<Option<Vec<_>>>()?;
        }
        let mut alternatives = Vec::new();
        for template in templates {
            let ty = template.finish();
            if !alternatives.contains(&ty) {
                alternatives.push(ty);
            }
        }
        Some(match alternatives.len() {
            0 => TsTypeRef::Never,
            1 => alternatives.pop().unwrap(),
            _ => TsTypeRef::Union(alternatives),
        })
    }
}

#[derive(Clone)]
struct Template {
    strings: Vec<String>,
    holes: Vec<TsTypeRef>,
}

impl Template {
    fn new(first: String) -> Self {
        Self {
            strings: vec![first],
            holes: Vec::new(),
        }
    }

    fn append(&mut self, hole: &TsTypeRef, suffix: &str) -> Option<()> {
        use TsTypeRef::*;
        let text = self.strings.last_mut().unwrap();
        match hole {
            StringLiteral(value) => text.push_str(value),
            BooleanLiteral(value) => text.push_str(if *value { "true" } else { "false" }),
            Null => text.push_str("null"),
            Undefined => text.push_str("undefined"),
            InferString(_) | Primitive(TsPrimitiveType::String) => {
                self.holes.push(hole.clone());
                self.strings.push(String::new());
            }
            TemplateLiteral { strings, holes } => {
                let (first, rest) = strings.split_first()?;
                text.push_str(first);
                self.strings.extend(rest.iter().cloned());
                self.holes.extend(holes.iter().cloned());
            }
            _ => return None,
        }
        self.strings.last_mut().unwrap().push_str(suffix);
        Some(())
    }

    fn finish(mut self) -> TsTypeRef {
        if self.holes.is_empty() {
            return TsTypeRef::StringLiteral(self.strings.pop().unwrap());
        }
        if self.strings.iter().all(String::is_empty)
            && self
                .holes
                .iter()
                .all(|hole| *hole == TsTypeRef::Primitive(TsPrimitiveType::String))
        {
            return TsTypeRef::Primitive(TsPrimitiveType::String);
        }
        TsTypeRef::TemplateLiteral {
            strings: self.strings,
            holes: self.holes,
        }
    }
}

pub(super) fn match_template(value: &str, template: &TsTypeRef) -> TemplateMatch {
    let TsTypeRef::TemplateLiteral { strings, holes } = template else {
        return match template {
            TsTypeRef::Union(options) => match_alternatives(value, options),
            TsTypeRef::StringLiteral(literal) if literal == value => {
                TemplateMatch::Matched(Inferences::new())
            }
            TsTypeRef::StringLiteral(_) => TemplateMatch::Rejected,
            TsTypeRef::Never => TemplateMatch::Rejected,
            _ => TemplateMatch::Unknown,
        };
    };
    if !holes.iter().all(|hole| {
        matches!(
            hole,
            TsTypeRef::InferString(_) | TsTypeRef::Primitive(TsPrimitiveType::String)
        )
    }) {
        return TemplateMatch::Unknown;
    }
    let Some((prefix, suffixes)) = strings.split_first() else {
        return TemplateMatch::Unknown;
    };
    let Some((suffix, delimiters)) = suffixes.split_last() else {
        return TemplateMatch::Unknown;
    };
    let Some(mut remaining) = value
        .strip_prefix(prefix)
        .and_then(|value| value.strip_suffix(suffix))
    else {
        return TemplateMatch::Rejected;
    };
    let mut bindings = Inferences::new();
    for (index, hole) in holes.iter().enumerate() {
        let capture = match delimiters.get(index).map(String::as_str) {
            None => remaining,
            Some("") => {
                let Some(first) = remaining.chars().next() else {
                    return TemplateMatch::Rejected;
                };
                // TypeScript splits adjacent placeholders by UTF-16 code unit.
                if first.len_utf16() != 1 {
                    return TemplateMatch::Unknown;
                }
                let (capture, next) = remaining.split_at(first.len_utf8());
                remaining = next;
                capture
            }
            Some(delimiter) => {
                let Some((capture, next)) = remaining.split_once(delimiter) else {
                    return TemplateMatch::Rejected;
                };
                remaining = next;
                capture
            }
        };
        if let TsTypeRef::InferString(name) = hole {
            let capture = TsTypeRef::StringLiteral(capture.into());
            if bindings.insert(name.clone(), capture).is_some() {
                return TemplateMatch::Unknown;
            }
        }
    }
    TemplateMatch::Matched(bindings)
}

fn match_alternatives(value: &str, options: &[TsTypeRef]) -> TemplateMatch {
    let mut matched = None;
    for option in options {
        match match_template(value, option) {
            TemplateMatch::Rejected => {}
            TemplateMatch::Matched(bindings) => {
                if matched
                    .as_ref()
                    .is_some_and(|previous| *previous != bindings)
                {
                    return TemplateMatch::Unknown;
                }
                matched = Some(bindings);
            }
            TemplateMatch::Unknown => return TemplateMatch::Unknown,
        }
    }
    matched.map_or(TemplateMatch::Rejected, TemplateMatch::Matched)
}
