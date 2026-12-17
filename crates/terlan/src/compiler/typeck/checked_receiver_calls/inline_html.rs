//! Carry each checked interpolation into the ordinary template render plan.
//! Slot expressions stay in the enclosing function and keep lexical scope.

use super::{CoreExpr, CoreType, SyntaxExprOutput, ACTIVE};
use crate::terlan_html::{HtmlAttr, HtmlAttrValue, HtmlElement, HtmlNode, HtmlSlot, HtmlTemplate};
use crate::terlan_syntax::{SyntaxHtmlAttrValueOutput, SyntaxHtmlNodeOutput};
use crate::terlan_typeck::{CoreRecordExprField, CoreTemplateProp, CoreTemplateRenderPlan};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Blocks {
    checked: BTreeMap<(usize, usize, String), Option<Vec<CoreType>>>,
    plans: BTreeMap<String, CoreTemplateRenderPlan>,
}

fn key(expr: &SyntaxExprOutput) -> (usize, usize, String) {
    (
        expr.span.start,
        expr.span.end,
        expr.text.clone().unwrap_or_default(),
    )
}

pub(crate) fn record(expr: &SyntaxExprOutput, types: Option<Vec<CoreType>>) {
    ACTIVE.with(|active| {
        if let Some(calls) = active.borrow_mut().as_mut() {
            calls
                .html
                .checked
                .entry(key(expr))
                .and_modify(|prior| {
                    // Inconsistent speculative typing cannot authorize a renderer.
                    if *prior != types {
                        *prior = None;
                    }
                })
                .or_insert(types);
        }
    });
}

pub(crate) fn plans() -> Vec<CoreTemplateRenderPlan> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|calls| calls.html.plans.values().cloned().collect())
            .unwrap_or_default()
    })
}

pub(crate) fn lower(expr: &SyntaxExprOutput) -> Option<CoreExpr> {
    let site = key(expr);
    let (index, types) = ACTIVE.with(|active| {
        let active = active.borrow();
        let checked = &active.as_ref()?.html.checked;
        let types = checked.get(&site)?.as_ref()?.clone();
        Some((checked.keys().position(|key| key == &site)?, types))
    })?;
    let name = format!("$inline_html_{index}");
    let mut block = Block {
        types: types.into_iter(),
        props: Vec::new(),
        fields: Vec::new(),
    };
    let template = HtmlTemplate::new(block.nodes(&expr.html_nodes)?);
    if block.types.next().is_some() {
        return None;
    }
    let plan = CoreTemplateRenderPlan {
        name: name.clone(),
        source_path: format!("inline:{}..{}", site.0, site.1),
        props: block.props,
        expressions: Vec::new(),
        template,
    };
    ACTIVE.with(|active| {
        if let Some(calls) = active.borrow_mut().as_mut() {
            calls.html.plans.insert(name.clone(), plan);
        }
    });
    Some(CoreExpr::TemplateInstantiate {
        name,
        fields: block.fields,
    })
}

struct Block {
    types: std::vec::IntoIter<CoreType>,
    props: Vec<CoreTemplateProp>,
    fields: Vec<CoreRecordExprField>,
}

impl Block {
    fn slot(&mut self, expr: &SyntaxExprOutput) -> Option<HtmlSlot> {
        let key = format!("slot{}", self.props.len());
        self.props.push(CoreTemplateProp {
            name: key.clone(),
            ty: self.types.next()?,
            default: None,
        });
        self.fields.push(CoreRecordExprField {
            key: key.clone(),
            required: true,
            value: crate::terlan_typeck::core_expr_lowering::core_expr_from_syntax(expr)?,
        });
        Some(HtmlSlot {
            expression: key.clone(),
            path: vec![key],
            span: None,
        })
    }

    fn nodes(&mut self, nodes: &[SyntaxHtmlNodeOutput]) -> Option<Vec<HtmlNode>> {
        nodes
            .iter()
            .map(|node| {
                Some(match node {
                    SyntaxHtmlNodeOutput::Text { text } => HtmlNode::Text(text.clone()),
                    SyntaxHtmlNodeOutput::Expr { expr } => HtmlNode::Slot(self.slot(expr)?),
                    SyntaxHtmlNodeOutput::NamedSlot { .. } => return None,
                    SyntaxHtmlNodeOutput::Element { element } => {
                        // Component calls require separate checked component dispatch.
                        if element.name.starts_with(char::is_uppercase) {
                            return None;
                        }
                        let mut attrs = Vec::new();
                        for attr in &element.attrs {
                            let value = match &attr.value {
                                None => None,
                                Some(SyntaxHtmlAttrValueOutput::Text { text }) => {
                                    Some(HtmlAttrValue::Text(text.clone()))
                                }
                                Some(SyntaxHtmlAttrValueOutput::Expr { expr }) => {
                                    Some(HtmlAttrValue::Slot(self.slot(expr)?))
                                }
                            };
                            attrs.push(HtmlAttr {
                                name: attr.name.clone(),
                                value,
                            });
                        }
                        HtmlNode::Element(HtmlElement {
                            name: element.name.clone(),
                            attrs,
                            children: self.nodes(&element.children)?,
                        })
                    }
                })
            })
            .collect()
    }
}
