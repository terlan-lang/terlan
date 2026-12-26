//! Materialize local struct defaults before checking and lowering expressions.
//! Both phases see the same ordered, single-evaluation field dependencies.
use crate::terlan_syntax::{
    SyntaxDeclarationPayload as Decl, SyntaxExprFieldOutput, SyntaxExprKind as Kind,
    SyntaxExprOutput as Expr, SyntaxModuleOutput, SyntaxPatternKind, SyntaxPatternOutput,
};
use std::collections::HashMap;

struct Schema {
    fields: Vec<(String, Option<Expr>)>,
    explicit: bool,
}

pub(super) fn materialize(module: &mut SyntaxModuleOutput) {
    let mut schemas = HashMap::new();
    for declaration in &module.declarations {
        if let Decl::Struct { name, fields, .. } = &declaration.payload {
            if !fields.iter().any(|field| field.default.is_some()) {
                continue;
            }
            let fields = fields
                .iter()
                .map(|field| {
                    let key = if field.is_private {
                        format!("#{}", field.name)
                    } else {
                        field.name.clone()
                    };
                    (key, field.default.clone())
                })
                .collect();
            schemas.insert(
                name.clone(),
                Schema {
                    fields,
                    explicit: false,
                },
            );
        }
    }
    if schemas.is_empty() {
        return;
    }
    for declaration in &module.declarations {
        if let Decl::Constructor { name, .. } = &declaration.payload {
            if let Some(schema) = schemas.get_mut(name) {
                schema.explicit = true;
            }
        }
    }
    for declaration in &mut module.declarations {
        crate::value_lifecycle::visit_declaration_expr_roots_mut(
            &mut declaration.payload,
            |expr| fill(expr, &schemas, &mut Vec::new()),
        );
    }
}

fn fill<'a>(expr: &mut Expr, schemas: &'a HashMap<String, Schema>, active: &mut Vec<&'a str>) {
    expr.visit_children_mut(&mut |child| fill(child, schemas, active));
    let literal = expr.kind == Kind::RecordConstruct;
    let target = if literal {
        expr.text.as_ref()
    } else if expr.kind == Kind::Call
        && expr.remote.is_none()
        && expr.arg_names.len() + 1 == expr.children.len()
        && expr.arg_names.iter().all(Option::is_some)
    {
        expr.children
            .first()
            .filter(|head| matches!(head.kind, Kind::Var | Kind::Atom))
            .and_then(|head| head.text.as_ref())
    } else {
        None
    };
    let Some((name, schema)) = target.and_then(|name| schemas.get_key_value(name)) else {
        return;
    };
    // Explicit constructor arguments and delegation still have their own defaults.
    if (!literal && schema.explicit) || active.contains(&name.as_str()) {
        return;
    }
    active.push(name);
    let mut labels: Vec<_> = if literal {
        expr.fields.iter().map(|field| field.key.clone()).collect()
    } else {
        expr.arg_names.iter().flatten().cloned().collect()
    };
    let mut prefix = 0;
    for (position, (key, default)) in schema.fields.iter().enumerate() {
        let Some(default) = default else { continue };
        if labels.contains(key) {
            continue;
        }
        let mut value = default.clone();
        substitute(
            &mut value,
            &schema.fields[..position],
            &labels,
            &mut prefix,
            active.len(),
        );
        fill(&mut value, schemas, active);
        labels.push(key.clone());
        if literal {
            expr.fields.push(SyntaxExprFieldOutput {
                key: key.clone(),
                required: false,
                value: Box::new(value),
            });
        } else {
            expr.children.push(value);
            expr.arg_names.push(Some(key.clone()));
        }
        expr.arity += 1;
    }
    active.pop();
    if prefix != 0 {
        bind_prefix(expr, prefix, active.len() + 1);
    }
}

// A default may only project earlier fields, with the original visibility spelling.
// The generated variables use a namespace unavailable to source bindings.
fn substitute(
    expr: &mut Expr,
    earlier: &[(String, Option<Expr>)],
    labels: &[String],
    prefix: &mut usize,
    depth: usize,
) {
    if expr.kind == Kind::FieldAccess
        && matches!(expr.children.as_slice(),
        [base] if base.kind == Kind::Var && base.text.as_deref() == Some("self"))
    {
        let Some(field) = expr.text.as_ref() else {
            return;
        };
        let index = labels
            .iter()
            .position(|label| label == field)
            .filter(|_| earlier.iter().any(|(key, _)| key == field));
        let name = match index {
            Some(index) => {
                *prefix = (*prefix).max(index + 1);
                format!("$struct_field_{depth}_{index}")
            }
            None => format!("$unavailable_field_{field}"),
        };
        let span = expr.span;
        *expr = Expr::placeholder();
        expr.span = span;
        expr.text = Some(name);
    } else {
        expr.visit_children_mut(&mut |child| substitute(child, earlier, labels, prefix, depth));
    }
}

// Evaluate in source order up to the last projected field. Leave the other
// initializers in their normal field context, including contextual lambdas.
fn bind_prefix(expr: &mut Expr, count: usize, depth: usize) {
    let mut block = Expr::placeholder();
    block.kind = Kind::Let;
    block.span = expr.span;
    block.arity = count;
    for index in 0..count {
        let slot = if expr.kind == Kind::RecordConstruct {
            expr.fields[index].value.as_mut()
        } else {
            &mut expr.children[index + 1]
        };
        let mut local = Expr::placeholder();
        local.span = slot.span;
        local.text = Some(format!("$struct_field_{depth}_{index}"));
        block.patterns.push(SyntaxPatternOutput {
            span: None,
            kind: SyntaxPatternKind::Var,
            text: local.text.clone(),
            arity: 0,
            children: Vec::new(),
            fields: Vec::new(),
            expanded_from: Vec::new(),
        });
        block.let_guards.push(None);
        block.children.push(std::mem::replace(slot, local));
    }
    block
        .children
        .push(std::mem::replace(expr, Expr::placeholder()));
    *expr = block;
}
