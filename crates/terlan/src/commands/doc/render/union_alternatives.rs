use serde_json::{json, Value};

use super::{const_expr::render_const_expr_text, push_markdown_doc_block};
use crate::terlan_syntax::{SyntaxTypeOutput, SyntaxValuedUnionArmOutput};

pub(super) struct SyntaxTypeDocumentation<'a> {
    pub(super) name: &'a str,
    pub(super) params: &'a [String],
    pub(super) is_public: bool,
    pub(super) is_opaque: bool,
    pub(super) variants: &'a [SyntaxTypeOutput],
    pub(super) representation: Option<&'a SyntaxTypeOutput>,
    pub(super) valued_arms: &'a [SyntaxValuedUnionArmOutput],
}

/// Appends a type declaration documentation section.
pub(super) fn render_syntax_type_decl_docs_markdown(
    out: &mut String,
    docs: &[String],
    declaration: SyntaxTypeDocumentation<'_>,
) {
    let SyntaxTypeDocumentation {
        name,
        params,
        is_public,
        is_opaque,
        variants,
        representation,
        valued_arms,
    } = declaration;
    out.push_str(&format!("### `{}`\n\n", name));
    push_markdown_doc_block(out, docs);
    out.push_str("```terlan\n");
    out.push_str(if is_public { "pub " } else { "" });
    out.push_str(if is_opaque { "opaque " } else { "type " });
    out.push_str(name);
    if !params.is_empty() {
        out.push('[');
        out.push_str(&params.join(", "));
        out.push(']');
    }
    if let Some(representation) = representation {
        out.push_str(": ");
        out.push_str(&representation.text);
        out.push_str(" = ");
        out.push_str(
            &valued_arms
                .iter()
                .map(|arm| format!("{} = {}", arm.name, render_const_expr_text(&arm.value)))
                .collect::<Vec<_>>()
                .join(" | "),
        );
    } else if !variants.is_empty() {
        out.push_str(" = ");
        out.push_str(
            &variants
                .iter()
                .map(|variant| variant.text.as_str())
                .collect::<Vec<_>>()
                .join(" | "),
        );
    }
    out.push_str(".\n```\n\n");
    render_union_alternative_docs_markdown(out, variants, valued_arms);
}

/// Renders union alternatives as structured documentation JSON.
pub(super) fn render_type_alternatives_json(
    variants: &[SyntaxTypeOutput],
    valued_arms: &[SyntaxValuedUnionArmOutput],
) -> Vec<Value> {
    if !valued_arms.is_empty() {
        return valued_arms
            .iter()
            .map(|arm| {
                json!({
                    "name": arm.name,
                    "value": render_const_expr_text(&arm.value),
                    "docs": arm.docs,
                })
            })
            .collect();
    }
    if variants.len() <= 1 {
        return Vec::new();
    }
    variants
        .iter()
        .map(|variant| {
            json!({
                "name": variant.text,
                "docs": variant.docs,
            })
        })
        .collect()
}

/// Appends visible Markdown documentation for closed-union alternatives.
pub(super) fn render_union_alternative_docs_markdown(
    out: &mut String,
    variants: &[SyntaxTypeOutput],
    valued_arms: &[SyntaxValuedUnionArmOutput],
) {
    if valued_arms.is_empty() && variants.len() <= 1 {
        return;
    }
    out.push_str("#### Alternatives\n\n");
    if !valued_arms.is_empty() {
        for arm in valued_arms {
            push_markdown_alternative(out, &arm.name, &arm.docs);
        }
    } else {
        for variant in variants {
            push_markdown_alternative(out, &variant.text, &variant.docs);
        }
    }
    out.push('\n');
}

/// Appends one Markdown union-alternative entry.
fn push_markdown_alternative(out: &mut String, name: &str, docs: &[String]) {
    out.push_str(&format!("- `{name}`"));
    if !docs.is_empty() {
        out.push_str(": ");
        out.push_str(&docs.join("\n  "));
    }
    out.push('\n');
}
