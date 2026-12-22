//! Expose the finite set of named values only to case coverage. The type
//! checker and native lowering keep the nominal type and its representation.
use super::*;

pub(super) fn domain(
    expected: &Type,
    patterns: &mut [(SyntaxPatternOutput, bool)],
    ctx: &ExprInferContext<'_>,
) -> Option<Type> {
    let product = product_domain(expected, patterns.iter().map(|(pattern, _)| pattern), ctx);
    let mut names = HashSet::new();
    let mut records = false;
    for (pattern, _) in patterns {
        resolve_members(pattern, &mut names, &mut records);
    }
    if names.is_empty() && !records {
        return product;
    }
    // The scrutinee is in the caller's scope. A private enum has no exported
    // alias, so a global short-name search could pick an unrelated provider
    // before its local members are expanded.
    let mut ty = product.unwrap_or_else(|| expand_type_aliases(expected, ctx.aliases));
    expand_members(&mut ty, &names, ctx);
    Some(ty)
}

// A coverage atom identifies the member by owner and name. Never use its raw
// scalar value to cover a different union or a plain integer in the same case.
fn resolve_members(
    pattern: &mut SyntaxPatternOutput,
    names: &mut HashSet<String>,
    records: &mut bool,
) {
    *records |= pattern.kind == SyntaxPatternKind::Record;
    if pattern.kind == SyntaxPatternKind::Constructor {
        if let Some((owner, arm)) = pattern
            .text
            .as_deref()
            .and_then(|text| text.strip_prefix("$const:"))
            .and_then(|member| member.rsplit_once('.'))
        {
            names.insert(owner.to_owned());
            pattern.text = Some(format!("{owner}.{arm}"));
            pattern.kind = SyntaxPatternKind::Atom;
            pattern.children.clear();
            pattern.arity = 0;
            return;
        }
    }
    for child in &mut pattern.children {
        resolve_members(child, names, records);
    }
}

fn expand_members(ty: &mut Type, names: &HashSet<String>, ctx: &ExprInferContext<'_>) {
    match ty {
        Type::Tuple(items) | Type::Union(items) => {
            for item in items {
                expand_members(item, names, ctx);
            }
        }
        // An alias in a field signature may have qualified this same local
        // struct already. Direct parameter types can retain the short name.
        Type::Named {
            module: module @ None,
            name,
            ..
        } if ctx
            .interface_map
            .get(ctx.current_module)
            .is_some_and(|interface| interface.struct_fields.contains_key(name)) =>
        {
            *module = Some(ctx.current_module.to_owned());
        }
        Type::Named { module, name, args } if args.is_empty() => {
            let owner = match module {
                Some(provider) if provider != ctx.current_module => format!("{provider}.{name}"),
                _ => name.clone(),
            };
            if !names.contains(&owner) {
                return;
            }
            let member = |arm: &str| Type::LiteralAtom(format!("{owner}.{arm}"));
            let arms: Vec<_> = if let Some((provider, key)) = owner.rsplit_once('.') {
                let Some(union) = ctx
                    .interface_map
                    .get(provider)
                    .and_then(|interface| interface.valued_unions.get(key))
                else {
                    return;
                };
                union.arms.iter().map(|arm| member(&arm.name)).collect()
            } else {
                let Some(arms) = ctx.local_valued_unions.get(name) else {
                    return;
                };
                arms.iter().map(|arm| member(arm)).collect()
            };
            if !arms.is_empty() {
                *ty = Type::Union(arms);
            }
        }
        _ => {}
    }
}
