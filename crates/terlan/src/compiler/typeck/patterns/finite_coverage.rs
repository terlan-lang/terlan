//! Pattern-directed refinement of finite fields without eager Cartesian products.

use super::*;

const MAX_REGIONS: usize = 4096;
const MAX_REFINEMENTS: usize = 65536;
const MAX_DEPTH: usize = 256;

#[cfg(test)]
#[path = "finite_coverage_test.rs"]
mod tests;

/// Distinguishes analysis exhaustion from excessive pattern nesting.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::compiler::typeck) enum FiniteCoverageError {
    AnalysisBudget,
    NestingBudget,
}

impl std::fmt::Display for FiniteCoverageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::AnalysisBudget => {
                "finite pattern coverage exceeds its analysis budget; add a covering pattern"
            }
            Self::NestingBudget => "finite pattern coverage exceeds its nesting budget",
        })
    }
}

impl std::error::Error for FiniteCoverageError {}

/// Coverage sees the same representation as each product pattern. Follow
/// only the paths the source actually inspects. The nominal scrutinee and
/// bindings, including aliases of the whole value, stay unchanged.
pub(in crate::compiler::typeck) fn product_domain<'a>(
    expected: &Type,
    patterns: impl Iterator<Item = &'a SyntaxPatternOutput>,
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    if ctx.opaque_representations.is_empty() {
        return None;
    }
    let mut domain = None;
    for pattern in patterns {
        if matches!(
            pattern.kind,
            SyntaxPatternKind::Tuple | SyntaxPatternKind::Alias | SyntaxPatternKind::Constructor
        ) {
            let ty = domain.get_or_insert_with(|| expand_type_aliases(expected, ctx.aliases));
            project_products(ty, pattern, ctx);
        }
    }
    domain
}

fn project_products(ty: &mut Type, pattern: &SyntaxPatternOutput, ctx: &ExprInferContext<'_>) {
    if let Some(inner) = nested_pattern(pattern) {
        return project_products(ty, inner, ctx);
    }
    if let Type::Union(variants) = ty {
        for variant in variants {
            project_products(variant, pattern, ctx);
        }
        return;
    }
    if pattern.kind == SyntaxPatternKind::Tuple {
        if let Some(product) = super::super::local_opaque_product(ty, ctx) {
            *ty = product;
        }
    }
    if let Type::Tuple(items) = ty {
        if let Some((offset, children)) = tuple_children(pattern, items) {
            for (child, field) in children.iter().zip(&mut items[offset..]) {
                project_products(field, child, ctx);
            }
        }
    }
}

/// Identifies finite products that need checking even when their outer type is one tuple.
pub(in crate::compiler::typeck) fn has_finite_fields(ty: &Type) -> bool {
    match ty {
        Type::Bool | Type::Union(_) => true,
        Type::Tuple(items) => items.iter().any(has_finite_fields),
        _ => false,
    }
}

/// Subtracts one unguarded pattern, refining only the finite coordinates it tests.
/// Resource exhaustion is an error, never evidence that an unmatched region is covered.
pub(in crate::compiler::typeck) fn subtract_finite_pattern(
    remaining: Vec<Type>,
    pattern: &SyntaxPatternOutput,
    aliases: &HashMap<String, TypeAlias>,
) -> Result<Vec<Type>, FiniteCoverageError> {
    let mut pending = remaining.into_iter().rev().collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut steps = 0;
    while let Some(region) = pending.pop() {
        steps += 1;
        if steps > MAX_REFINEMENTS || pending.len() + output.len() >= MAX_REGIONS {
            return Err(FiniteCoverageError::AnalysisBudget);
        }
        if covers(pattern, &region, aliases) {
            continue;
        }
        if let Some((left, right)) = refine(pattern, &region, aliases, 0)? {
            pending.push(right);
            pending.push(left);
        } else {
            output.push(region);
        }
    }
    Ok(output)
}

/// Retains variants whose values can fail a refutable binding. Open payloads
/// remain whole: success literals must never consume their entire scalar or
/// collection type. Boolean payloads also retain their source representation.
pub(in crate::compiler::typeck) fn subtract_value_pattern(
    remaining: Vec<Type>,
    pattern: &SyntaxPatternOutput,
    aliases: &HashMap<String, TypeAlias>,
) -> Result<Vec<Type>, FiniteCoverageError> {
    if remaining.len() > MAX_REGIONS {
        return Err(FiniteCoverageError::AnalysisBudget);
    }
    Ok(remaining
        .into_iter()
        .filter(|region| !covers_values(pattern, region, aliases, 0))
        .collect())
}

pub(super) fn covers_values(
    pattern: &SyntaxPatternOutput,
    ty: &Type,
    aliases: &HashMap<String, TypeAlias>,
    depth: usize,
) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    if let Some(child) = nested_pattern(pattern) {
        return covers_values(child, ty, aliases, depth + 1);
    }
    if matches!(
        pattern.kind,
        SyntaxPatternKind::Var
            | SyntaxPatternKind::Wildcard
            | SyntaxPatternKind::Ignore
            | SyntaxPatternKind::Placeholder
    ) {
        return true;
    }
    let expanded = expand_type_aliases(ty, aliases);
    if expanded != *ty {
        return covers_values(pattern, &expanded, aliases, depth + 1);
    }
    match ty {
        Type::Union(items) => items
            .iter()
            .all(|item| covers_values(pattern, item, aliases, depth + 1)),
        Type::Tuple(items) => tuple_children(pattern, items).is_some_and(|(offset, children)| {
            children
                .iter()
                .zip(&items[offset..])
                .all(|(child, ty)| covers_values(child, ty, aliases, depth + 1))
        }),
        Type::LiteralAtom(_) => syntax_pattern_subsumes_variant(pattern, ty, aliases),
        Type::Map(fields) if pattern.kind == SyntaxPatternKind::Map => {
            pattern.fields.iter().all(|field| {
                fields.iter().any(|entry| {
                    entry.key == field.key
                        && entry.required
                        && covers_values(&field.value, &entry.value, aliases, depth + 1)
                })
            })
        }
        _ => false,
    }
}

fn nested_pattern(pattern: &SyntaxPatternOutput) -> Option<&SyntaxPatternOutput> {
    (pattern.kind == SyntaxPatternKind::Alias
        || (pattern.kind == SyntaxPatternKind::Constructor
            && pattern
                .text
                .as_deref()
                .is_some_and(|name| name.starts_with("$const:"))))
    .then(|| pattern.children.first())
    .flatten()
}

fn tuple_children<'a>(
    pattern: &'a SyntaxPatternOutput,
    items: &[Type],
) -> Option<(usize, &'a [SyntaxPatternOutput])> {
    match pattern.kind {
        SyntaxPatternKind::Tuple if pattern.children.len() == items.len() => {
            Some((0, &pattern.children))
        }
        SyntaxPatternKind::Constructor => {
            let Some(Type::LiteralAtom(head)) = items.first() else {
                return None;
            };
            let name = pattern.text.as_deref()?;
            (constructor_pattern_atom_name(name) == *head
                && pattern.children.len() + 1 == items.len())
            .then_some((1, &pattern.children))
        }
        _ => None,
    }
}

fn covers(pattern: &SyntaxPatternOutput, ty: &Type, aliases: &HashMap<String, TypeAlias>) -> bool {
    if let Some(child) = nested_pattern(pattern) {
        return covers(child, ty, aliases);
    }
    // A literal selects values inside an open scalar domain; it cannot cover
    // that entire payload merely because the pattern has the right type.
    if matches!(ty, Type::Int | Type::Float | Type::Binary | Type::Atom) {
        return matches!(
            pattern.kind,
            SyntaxPatternKind::Var
                | SyntaxPatternKind::Wildcard
                | SyntaxPatternKind::Ignore
                | SyntaxPatternKind::Placeholder
        );
    }
    if let Type::Union(items) = ty {
        return items.iter().all(|item| covers(pattern, item, aliases));
    }
    if let Type::Tuple(items) = ty {
        if let Some((offset, children)) = tuple_children(pattern, items) {
            return children
                .iter()
                .zip(&items[offset..])
                .all(|(child, ty)| covers(child, ty, aliases));
        }
    }
    syntax_pattern_subsumes_variant(pattern, ty, aliases)
}

/// Prove a list partition inside a residual product without combining rows
/// that constrain different sibling values. Only project through constructors
/// of this region, and only if every other field is covered in full.
pub(in crate::compiler::typeck) fn covers_list_partition(
    ty: &Type,
    patterns: &[&SyntaxPatternOutput],
    aliases: &HashMap<String, TypeAlias>,
    depth: usize,
) -> bool {
    if patterns.is_empty() || depth > MAX_DEPTH {
        return false;
    }
    let Type::Tuple(fields) = ty else {
        return portable_list_element(ty).is_some()
            && super::super::coverage_observations::complete_list_partition(patterns);
    };
    fields.iter().enumerate().any(|(index, field)| {
        if !matches!(field, Type::Tuple(_)) && portable_list_element(field).is_none() {
            return false;
        }
        let projected = patterns
            .iter()
            .filter_map(|pattern| {
                let mut pattern = *pattern;
                while let Some(inner) = nested_pattern(pattern) {
                    pattern = inner;
                }
                let (offset, children) = tuple_children(pattern, fields)?;
                let target = index.checked_sub(offset)?;
                children
                    .iter()
                    .enumerate()
                    .all(|(i, child)| i == target || covers(child, &fields[i + offset], aliases))
                    .then(|| &children[target])
            })
            .collect::<Vec<_>>();
        covers_list_partition(field, &projected, aliases, depth + 1)
    })
}

fn disjoint(
    pattern: &SyntaxPatternOutput,
    ty: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> bool {
    if let Some(child) = nested_pattern(pattern) {
        return disjoint(child, ty, aliases);
    }
    match ty {
        Type::LiteralAtom(atom) if pattern.kind == SyntaxPatternKind::Atom => {
            pattern.text.as_ref().is_some_and(|value| value != atom)
        }
        Type::LiteralAtom(_)
            if pattern.kind == SyntaxPatternKind::Constructor && pattern.children.is_empty() =>
        {
            // A constructor alias need not share its runtime atom's spelling.
            !syntax_pattern_subsumes_variant(pattern, ty, aliases)
        }
        Type::Tuple(items) => tuple_children(pattern, items).is_some_and(|(offset, children)| {
            children
                .iter()
                .zip(&items[offset..])
                .any(|(child, ty)| disjoint(child, ty, aliases))
        }),
        Type::Union(items) => items.iter().all(|item| disjoint(pattern, item, aliases)),
        _ => false,
    }
}

fn refine(
    pattern: &SyntaxPatternOutput,
    ty: &Type,
    aliases: &HashMap<String, TypeAlias>,
    depth: usize,
) -> Result<Option<(Type, Type)>, FiniteCoverageError> {
    if depth > MAX_DEPTH {
        return Err(FiniteCoverageError::NestingBudget);
    }
    if let Some(child) = nested_pattern(pattern) {
        return refine(child, ty, aliases, depth + 1);
    }
    if disjoint(pattern, ty, aliases) {
        return Ok(None);
    }
    match ty {
        Type::Bool
            if pattern.kind == SyntaxPatternKind::Atom
                && matches!(pattern.text.as_deref(), Some("true" | "false")) =>
        {
            Ok(Some((
                Type::LiteralAtom("true".to_owned()),
                Type::LiteralAtom("false".to_owned()),
            )))
        }
        Type::Union(items) if items.len() > 1 => Ok(Some((
            items[0].clone(),
            if items.len() == 2 {
                items[1].clone()
            } else {
                Type::Union(items[1..].to_vec())
            },
        ))),
        Type::Map(fields) if pattern.kind == SyntaxPatternKind::Map => {
            for field in &pattern.fields {
                let Some(index) = fields
                    .iter()
                    .position(|entry| entry.required && entry.key == field.key)
                else {
                    continue;
                };
                let ty = &fields[index].value;
                if covers(&field.value, ty, aliases) {
                    continue;
                }
                if let Some((left, right)) = refine(&field.value, ty, aliases, depth + 1)? {
                    let replace = |value| {
                        let mut refined = fields.clone();
                        refined[index].value = value;
                        Type::Map(refined)
                    };
                    return Ok(Some((replace(left), replace(right))));
                }
            }
            Ok(None)
        }
        Type::Tuple(items) => {
            if let Some((offset, children)) = tuple_children(pattern, items) {
                for (index, child) in children.iter().enumerate() {
                    let index = offset + index;
                    // A binding consumes its entire payload. Splitting that
                    // union would multiply unrelated tuple coordinates.
                    if covers(child, &items[index], aliases) {
                        continue;
                    }
                    if let Some((left, right)) = refine(child, &items[index], aliases, depth + 1)? {
                        let mut left_items = items.clone();
                        let mut right_items = items.clone();
                        left_items[index] = left;
                        right_items[index] = right;
                        return Ok(Some((Type::Tuple(left_items), Type::Tuple(right_items))));
                    }
                }
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}
