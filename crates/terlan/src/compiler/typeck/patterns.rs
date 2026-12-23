use std::collections::HashMap;

use crate::terlan_syntax::{SyntaxPatternKind, SyntaxPatternOutput};

use super::{
    alias_constructor_schemes, apply_subst, bind_var, expand_type_aliases,
    instantiate_constructor_scheme, is_literal_atom, max_type_var, next_constructor_type_var,
    next_function_type_var, normalize_union, parse_interface_constructor_schemes, parse_type_expr,
    portable_list_element, portable_map_elements, pretty_type, split_module_name, unify,
    ConstructorScheme, ExprInferContext, MapFieldType, Type, TypeAlias, TypeVarId,
};

mod binary_layout;
mod constructor_coverage;
mod constructors;
pub(super) use constructor_coverage::resolve_coverage_pattern;
use constructors::{
    check_structural_constructor_pattern, check_syntax_constructor_pattern,
    constructor_pattern_atom_name,
};
mod finite_coverage;
pub(super) use finite_coverage::{
    has_finite_fields, list_lengths, list_partition, product_domain, subtract_finite_pattern,
    subtract_value_pattern, unrestricted_pattern, ListCoverage,
};
mod string_capture;
use binary_layout::check_binary_layout_pattern;
use string_capture::check_string_capture_pattern;

fn binding_type<'a>(declared: &'a Type, expanded: &'a Type) -> &'a Type {
    if declared != expanded && super::type_system::record_property_at::is_indexed_receiver(expanded)
    {
        // Indexed host calls use the declaration metadata for their record
        // arguments, including keys and optional fields erased by alias expansion.
        return declared;
    }
    expanded
}

fn collection_pattern_types<'a>(
    expected: &'a Type,
    ctx: Option<&ExprInferContext<'_>>,
) -> Option<(&'a Type, &'a Type)> {
    if let (
        Type::Named {
            module: None, name, ..
        },
        Some(ctx),
    ) = (expected, ctx)
    {
        if ctx.struct_schemes.contains_key(name) || ctx.struct_fields.contains_key(name) {
            return None;
        }
        if let Some(owner) = ctx.imported_type_names.get(name) {
            if owner.module.as_deref() != Some("std.collections.Map") || owner.name != "Map" {
                return None;
            }
        }
    }
    portable_map_elements(expected)
}

fn keyed_field_type<'a>(
    expected: &'a Type,
    key: &str,
    ctx: Option<&ExprInferContext<'_>>,
) -> Result<&'a Type, String> {
    match expected {
        Type::Map(fields) => fields
            .iter()
            .find(|f| f.key == key)
            .map(|f| &f.value)
            .ok_or_else(|| format!("unknown map key {key}")),
        Type::Dynamic | Type::Term => Ok(&Type::Dynamic),
        _ => {
            let (key_type, value) = collection_pattern_types(expected, ctx)
                .ok_or_else(|| format!("expected {} found map pattern", pretty_type(expected)))?;
            match key_type {
                Type::Binary => Ok(value),
                Type::Int if key.parse::<i64>().is_ok() => Ok(value),
                _ => Err(format!(
                    "map pattern key `{key}` cannot be matched as {}",
                    pretty_type(key_type)
                )),
            }
        }
    }
}

/// Returns whether a pattern covers one variant of an expected union.
///
/// Inputs:
/// - `pattern`: syntax-output pattern to test.
/// - `variant`: one possible expected type variant.
/// - `aliases`: local and imported aliases used for expansion.
///
/// Output:
/// - `true` when the pattern structurally subsumes the variant.
///
/// Transformation:
/// - Expands aliases and compares wildcard, literal, constructor, tuple, list,
///   and map pattern shapes recursively.
pub(super) fn syntax_pattern_subsumes_variant(
    pattern: &SyntaxPatternOutput,
    variant: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> bool {
    let variant = expand_type_aliases(variant, aliases);
    if pattern.kind == SyntaxPatternKind::Constructor
        && pattern
            .text
            .as_deref()
            .is_some_and(|name| name.starts_with("$const:"))
    {
        return pattern
            .children
            .first()
            .is_some_and(|child| syntax_pattern_subsumes_variant(child, &variant, aliases));
    }
    if pattern.kind == SyntaxPatternKind::Constructor
        && constructor_pattern_alias_subsumes_variant(pattern, &variant, aliases)
    {
        return true;
    }
    match (pattern.kind, variant) {
        (SyntaxPatternKind::Wildcard, _)
        | (SyntaxPatternKind::Var, _)
        | (SyntaxPatternKind::Ignore, _)
        | (SyntaxPatternKind::Placeholder, _) => true,
        (SyntaxPatternKind::Alias, ty) => pattern
            .children
            .first()
            .is_some_and(|inner| syntax_pattern_subsumes_variant(inner, &ty, aliases)),
        (SyntaxPatternKind::Int, Type::LiteralInt(value)) => pattern.integer_value() == Some(value),
        (SyntaxPatternKind::Int, Type::Int | Type::Union(_)) => true,
        (SyntaxPatternKind::Float, Type::Float | Type::Union(_)) => true,
        (
            SyntaxPatternKind::String | SyntaxPatternKind::StringPattern,
            Type::Binary | Type::Union(_),
        ) => true,
        (SyntaxPatternKind::Atom, Type::LiteralAtom(b)) => {
            pattern.text.as_deref().is_some_and(|a| a == b.as_str())
        }
        (SyntaxPatternKind::Atom, Type::Atom) => true,
        (SyntaxPatternKind::Constructor, Type::Tuple(variant_items)) => {
            let Some(Type::LiteralAtom(head)) = variant_items.first() else {
                return false;
            };
            let Some(name) = pattern.text.as_deref() else {
                return false;
            };
            constructor_pattern_atom_name(name) == *head
                && pattern.children.len() == variant_items.len().saturating_sub(1)
                && pattern
                    .children
                    .iter()
                    .zip(variant_items.iter().skip(1))
                    .all(|(p, t)| syntax_pattern_subsumes_variant(p, t, aliases))
        }
        (SyntaxPatternKind::Constructor, Type::LiteralAtom(head)) => {
            pattern.text.as_deref().is_some_and(|name| {
                pattern.children.is_empty() && constructor_pattern_atom_name(name) == head
            })
        }
        (SyntaxPatternKind::Tuple, Type::Tuple(variant_items)) => {
            if pattern.children.len() != variant_items.len() {
                return false;
            }
            pattern
                .children
                .iter()
                .zip(variant_items.iter())
                .all(|(p, t)| syntax_pattern_subsumes_variant(p, t, aliases))
        }
        // Length coverage for a list requires the complete set of clauses.
        (SyntaxPatternKind::List, Type::List(item)) => {
            pattern.children.is_empty() && matches!(*item, Type::Never)
        }
        (SyntaxPatternKind::Map, Type::Map(fields)) => pattern.fields.iter().all(|field| {
            fields.iter().any(|entry| {
                entry.required
                    && entry.key == field.key
                    && finite_coverage::covers_values(&field.value, &entry.value, aliases, 0)
            })
        }),
        // Even a well-typed collection may be empty.
        (SyntaxPatternKind::Map, ty) => {
            pattern.fields.is_empty() && portable_map_elements(&ty).is_some()
        }
        (SyntaxPatternKind::Record, Type::Named { module, name, .. }) => {
            let identity = module.map_or(name.clone(), |module| format!("{module}.{name}"));
            pattern.text.as_deref() == Some(identity.as_str())
                && pattern.fields.iter().all(|field| {
                    matches!(
                        field.value.kind,
                        SyntaxPatternKind::Var
                            | SyntaxPatternKind::Wildcard
                            | SyntaxPatternKind::Ignore
                            | SyntaxPatternKind::Placeholder
                    )
                })
        }
        (_, Type::Union(variants)) => variants
            .iter()
            .any(|v| syntax_pattern_subsumes_variant(pattern, v, aliases)),
        _ => false,
    }
}

fn constructor_pattern_alias_subsumes_variant(
    pattern: &SyntaxPatternOutput,
    variant: &Type,
    aliases: &HashMap<String, TypeAlias>,
) -> bool {
    let Some(name) = pattern.text.as_deref() else {
        return false;
    };
    let Some(schemes) = alias_constructor_schemes(name, aliases) else {
        return false;
    };

    schemes.into_iter().any(|scheme| {
        if pattern.children.len() != scheme.fixed_params.len() {
            return false;
        }

        let mut subst = HashMap::new();
        if unify(&scheme.ret, variant, &mut subst).is_err() {
            return false;
        }

        pattern
            .children
            .iter()
            .zip(scheme.fixed_params.iter())
            .all(|(child, param)| {
                let expected = apply_subst(param, &subst);
                syntax_pattern_subsumes_variant(child, &expected, aliases)
            })
    })
}

/// Flattens a type into the variants relevant for exhaustiveness checks.
///
/// Inputs:
/// - `ty`: expected type being matched.
///
/// Output:
/// - Normalized, flattened variant list.
///
/// Transformation:
/// - Expands aliases with an empty alias environment, normalizes unions,
///   flattens nested unions, and drops `Never`.
pub(super) fn as_exhaustive_union_variants(ty: &Type) -> Vec<Type> {
    match normalize_union(vec![expand_type_aliases(ty, &HashMap::new())]) {
        Type::Union(items) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    Type::Union(nested) => {
                        out.extend(nested);
                    }
                    other => out.push(other),
                }
            }
            out
        }
        Type::Never => Vec::new(),
        other => vec![other],
    }
}

/// Imported shapes already carry the defining module. Ordinary patterns
/// resolve against the consumer's selective imports and local declarations.
fn record_identity<'a>(
    name: &'a str,
    ctx: Option<&'a ExprInferContext<'_>>,
) -> (Option<&'a str>, &'a str) {
    if let Some((module, record)) = name.rsplit_once('.') {
        return (Some(module), record);
    }
    match ctx.and_then(|ctx| ctx.imported_type_names.get(name)) {
        Some(import) => (import.module.as_deref(), &import.name),
        None => (None, name),
    }
}

/// Shape constraints have independent inference variables. A list shares
/// one element across its head and tail. Nested patterns refine those
/// variables through the same checks as fully declared types.
fn structural_pattern_type(
    pattern: &SyntaxPatternOutput,
    ctx: Option<&ExprInferContext<'_>>,
    mut fresh: impl FnMut() -> Type,
) -> Option<Type> {
    match pattern.kind {
        SyntaxPatternKind::Record => {
            let ctx = ctx?;
            let local = pattern.text.as_deref()?;
            let (module, name) = record_identity(local, Some(ctx));
            let arity = super::expression::struct_arity(module, name, ctx)?;
            Some(Type::Named {
                module: module.map(str::to_owned),
                name: name.into(),
                args: (0..arity).map(|_| fresh()).collect(),
            })
        }
        SyntaxPatternKind::Tuple => Some(Type::Tuple(
            pattern.children.iter().map(|_| fresh()).collect(),
        )),
        SyntaxPatternKind::List | SyntaxPatternKind::ListCons => {
            Some(Type::List(Box::new(fresh())))
        }
        SyntaxPatternKind::Map => Some(Type::Map(
            pattern
                .fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: fresh(),
                    required: true,
                    readonly: false,
                })
                .collect(),
        )),
        _ => None,
    }
}

/// Checks a syntax pattern against an expected type.
///
/// Inputs:
/// - `pattern`: syntax-output pattern.
/// - `expected`: type expected by the matched expression.
/// - `aliases`: aliases available for structural expansion.
/// - `ctx`: optional expression context used for constructor-pattern lookup.
/// - `locals`: mutable binding environment updated by successful bindings.
/// - `subst`: mutable type-variable substitution map.
///
/// Output:
/// - `Ok(())` when the pattern is compatible, otherwise a diagnostic message.
///
/// Transformation:
/// - Expands aliases, recursively validates structural pattern children,
///   inserts pattern bindings after active substitutions are applied, and
///   applies constructor-pattern schemes when a constructor context is
///   available.
pub(super) fn check_syntax_pattern(
    pattern: &SyntaxPatternOutput,
    expected: &Type,
    aliases: &HashMap<String, TypeAlias>,
    ctx: Option<&ExprInferContext<'_>>,
    locals: &mut HashMap<String, Type>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let declared = expected;
    let mut expected = apply_subst(&expand_type_aliases(expected, aliases), subst);
    if pattern.kind == SyntaxPatternKind::Tuple {
        if let Some(product) =
            ctx.and_then(|ctx| super::constructors::local_opaque_product(&expected, ctx))
        {
            expected = product;
        }
    }
    if let Some(union) = pattern
        .text
        .as_deref()
        .and_then(|text| text.strip_prefix("$const:"))
        .and_then(|qualified| qualified.rsplit_once('.').map(|(union, _)| union))
    {
        let (module, name) = split_module_name(union);
        return unify(
            &expected,
            &Type::Named {
                module,
                name,
                args: Vec::new(),
            },
            subst,
        );
    }

    // A nominal pattern names its declaration even when the subject has
    // an open type. It proves the owner but supplies no generic arguments.
    let open_record =
        pattern.kind == SyntaxPatternKind::Record && matches!(expected, Type::Term | Type::Dynamic);
    if open_record || matches!(expected, Type::Var(_)) {
        let mut next = next_function_type_var(std::slice::from_ref(&expected), subst).max(
            locals
                .values()
                .filter_map(max_type_var)
                .max()
                .map_or(0, |id| id + 1),
        );
        if let Some(ctx) = ctx {
            next = ctx.fresh_start(next);
        }
        if let Some(shape) = structural_pattern_type(pattern, ctx, || {
            let fresh = Type::Var(next);
            next += 1;
            fresh
        }) {
            if let Some(ctx) = ctx {
                ctx.reserve_fresh_types([&shape]);
            }
            if let Type::Var(id) = expected {
                bind_var(id, shape.clone(), subst)?;
                return check_syntax_pattern(pattern, &shape, aliases, ctx, locals, subst);
            }
            expected = shape;
        } else if open_record {
            let name = pattern.text.as_deref().unwrap_or_default();
            return Err(format!(
                "record pattern requires a declared struct, found {name}"
            ));
        }
    }

    // The VM projects a list using one concrete layout. Check the entire
    // pattern against that member, including element tests and tail bindings.
    if matches!(
        pattern.kind,
        SyntaxPatternKind::List | SyntaxPatternKind::ListCons
    ) || (pattern.kind == SyntaxPatternKind::Atom
        && matches!(pattern.text.as_deref(), Some("[]" | "nil")))
    {
        let list = if let Type::Union(variants) = &expected {
            let mut lists = variants
                .iter()
                .filter(|ty| portable_list_element(ty).is_some());
            let first = lists.next();
            if lists.next().is_some() {
                return Err("list pattern requires one unambiguous List member".into());
            }
            first.unwrap_or(&expected)
        } else {
            &expected
        };
        let element = match list {
            Type::Dynamic | Type::Term => &Type::Dynamic,
            _ => portable_list_element(list)
                .ok_or_else(|| format!("expected {} found list pattern", pretty_type(&expected)))?,
        };
        if pattern.kind == SyntaxPatternKind::ListCons {
            let [head, tail] = pattern.children.as_slice() else {
                return Err("list prefix pattern requires a head and tail".into());
            };
            check_syntax_pattern(head, element, aliases, ctx, locals, subst)?;
            return check_syntax_pattern(tail, list, aliases, ctx, locals, subst);
        }
        for item in &pattern.children {
            check_syntax_pattern(item, element, aliases, ctx, locals, subst)?;
        }
        return Ok(());
    }

    if let (
        SyntaxPatternKind::Tuple | SyntaxPatternKind::Record | SyntaxPatternKind::Map,
        Type::Union(variants),
    ) = (&pattern.kind, &expected)
    {
        let mut candidates = Vec::new();
        for variant in variants {
            let mut candidate_locals = locals.clone();
            let mut candidate_subst = subst.clone();
            if check_syntax_pattern(
                pattern,
                variant,
                aliases,
                ctx,
                &mut candidate_locals,
                &mut candidate_subst,
            )
            .is_ok()
            {
                candidates.push((candidate_locals, candidate_subst));
            }
        }
        if merge_pattern_candidates(candidates, locals, subst) {
            return Ok(());
        }
        let shape = match pattern.kind {
            SyntaxPatternKind::Tuple => "tuple pattern".to_string(),
            SyntaxPatternKind::Map => "map pattern".to_string(),
            _ => format!(
                "record pattern {}",
                pattern.text.as_deref().unwrap_or_default()
            ),
        };
        return Err(format!("expected {} found {shape}", pretty_type(&expected)));
    }

    match pattern.kind {
        SyntaxPatternKind::Var => {
            locals.insert(
                pattern.text.clone().unwrap_or_default(),
                apply_subst(binding_type(declared, &expected), subst),
            );
            Ok(())
        }
        SyntaxPatternKind::Alias => {
            locals.insert(
                pattern.text.clone().unwrap_or_default(),
                apply_subst(binding_type(declared, &expected), subst),
            );
            let child = pattern
                .children
                .first()
                .ok_or_else(|| "alias pattern requires one child pattern".to_string())?;
            check_syntax_pattern(child, &expected, aliases, ctx, locals, subst)
        }
        SyntaxPatternKind::Wildcard
        | SyntaxPatternKind::Ignore
        | SyntaxPatternKind::Placeholder => Ok(()),
        // A case can inspect a known literal against several patterns.
        // Match the primitive domain here, not the assignment contract.
        SyntaxPatternKind::Int if matches!(expected, Type::LiteralInt(_)) => Ok(()),
        SyntaxPatternKind::Int if matches!(expected, Type::Union(_)) => {
            let value = pattern
                .integer_value()
                .ok_or_else(|| "invalid integer pattern".to_string())?;
            unify(&expected, &Type::LiteralInt(value), subst)
        }
        SyntaxPatternKind::Int => unify(&expected, &Type::Int, subst),
        SyntaxPatternKind::Float => unify(&expected, &Type::Float, subst),
        SyntaxPatternKind::String => unify(&expected, &Type::Binary, subst),
        SyntaxPatternKind::StringPattern => {
            check_string_capture_pattern(pattern, &expected, aliases, locals, subst)
        }
        SyntaxPatternKind::StringCapture => {
            Err("string capture nodes must appear inside a string pattern".to_string())
        }
        SyntaxPatternKind::BinaryLayout => {
            check_binary_layout_pattern(pattern, &expected, locals, subst)
        }
        SyntaxPatternKind::Atom => {
            let atom = pattern.text.as_deref().unwrap_or_default();
            if atom.starts_with('_') {
                return Ok(());
            }
            if atom == "true" || atom == "false" {
                return match expected {
                    Type::LiteralBool(_) => Ok(()),
                    _ => unify(&expected, &Type::Bool, subst),
                };
            }
            if is_literal_atom(atom) {
                unify(&expected, &Type::LiteralAtom(atom.to_string()), subst)
            } else {
                unify(&expected, &Type::Atom, subst)
            }
        }
        SyntaxPatternKind::Constructor => {
            if pattern
                .text
                .as_deref()
                .is_some_and(|name| name.starts_with("$const:"))
            {
                let child = pattern.children.first().ok_or_else(|| {
                    "constant value pattern requires its substituted literal".to_string()
                })?;
                return check_syntax_pattern(child, &expected, aliases, ctx, locals, subst);
            }
            if let Some(result) = check_structural_constructor_pattern(
                pattern, &expected, aliases, ctx, locals, subst,
            ) {
                return result;
            }
            check_syntax_constructor_pattern(pattern, &expected, aliases, ctx, locals, subst)
                .unwrap_or_else(|| {
                    Err(format!(
                        "expected {} found constructor pattern",
                        pretty_type(&expected)
                    ))
                })
        }
        SyntaxPatternKind::Tuple => match &expected {
            Type::Tuple(variant_items) => {
                if variant_items.len() != pattern.children.len() {
                    return Err(format!(
                        "tuple arity mismatch: expected {} elements, found {}",
                        variant_items.len(),
                        pattern.children.len()
                    ));
                }
                for (pattern_item, expected_item) in
                    pattern.children.iter().zip(variant_items.iter())
                {
                    check_syntax_pattern(pattern_item, expected_item, aliases, ctx, locals, subst)?;
                }
                Ok(())
            }
            Type::Dynamic | Type::Term => {
                for pattern_item in &pattern.children {
                    check_syntax_pattern(
                        pattern_item,
                        &Type::Dynamic,
                        aliases,
                        ctx,
                        locals,
                        subst,
                    )?;
                }
                Ok(())
            }
            _ => Err(format!(
                "expected {} found tuple pattern",
                pretty_type(&expected)
            )),
        },
        SyntaxPatternKind::List | SyntaxPatternKind::ListCons => unreachable!("checked above"),
        SyntaxPatternKind::Map => {
            if !matches!(&expected, Type::Map(_) | Type::Dynamic | Type::Term)
                && collection_pattern_types(&expected, ctx).is_none()
            {
                return Err(format!(
                    "expected {} found map pattern",
                    pretty_type(&expected)
                ));
            }
            for field in &pattern.fields {
                let field_type = keyed_field_type(&expected, &field.key, ctx)?;
                check_syntax_pattern(&field.value, field_type, aliases, ctx, locals, subst)?;
            }
            Ok(())
        }
        SyntaxPatternKind::MapField => {
            let (key, value) = match (
                pattern.text.as_deref(),
                pattern.children.first(),
                pattern.fields.first(),
            ) {
                (Some(key), Some(child), _) => (key, child),
                (_, _, Some(field)) => (field.key.as_str(), field.value.as_ref()),
                _ => return Err("keyed pattern field requires a key and value".into()),
            };
            check_syntax_pattern(
                value,
                keyed_field_type(&expected, key, ctx)?,
                aliases,
                ctx,
                locals,
                subst,
            )
        }
        SyntaxPatternKind::Record => match &expected {
            Type::Named {
                module,
                name: expected_name,
                args,
            } => {
                let name = pattern.text.as_deref().unwrap_or_default();
                let (owner, record) = record_identity(name, ctx);
                let current = ctx.map(|ctx| ctx.current_module);
                if record == expected_name && owner.or(current) == module.as_deref().or(current) {
                    // Empty patterns also require a declared record, even when
                    // there is no projected field to trigger field lookup.
                    let ctx =
                        ctx.ok_or_else(|| format!("missing declaration for struct {name}"))?;
                    if pattern.fields.is_empty()
                        && super::expression::struct_arity(module.as_deref(), expected_name, ctx)
                            .is_none()
                    {
                        return Err(format!(
                            "record pattern requires a declared struct, found {name}"
                        ));
                    }
                    for field in &pattern.fields {
                        let field_type = super::expression::checked_struct_field(
                            module.as_deref(),
                            expected_name,
                            args,
                            &field.key,
                            None,
                            ctx,
                        )?;
                        if open_record && field.value.kind != SyntaxPatternKind::Wildcard {
                            let mut unresolved = Vec::new();
                            super::type_system::collect_type_vars_in_order(
                                &field_type,
                                &mut unresolved,
                            );
                            if !unresolved.is_empty() {
                                return Err(format!(
                                    "field {} on {name} requires a concrete type argument",
                                    field.key
                                ));
                            }
                        }
                        check_syntax_pattern(
                            &field.value,
                            &field_type,
                            aliases,
                            Some(ctx),
                            locals,
                            subst,
                        )?;
                    }
                    Ok(())
                } else {
                    Err(format!(
                        "expected {} found record pattern {}",
                        pretty_type(&expected),
                        name
                    ))
                }
            }
            _ => Err(format!(
                "expected {} found record pattern {}",
                pretty_type(&expected),
                pattern.text.as_deref().unwrap_or_default()
            )),
        },
    }
}

type PatternCandidate = (HashMap<String, Type>, HashMap<TypeVarId, Type>);

/// A pattern can match several alternatives. Join the types of its bindings
/// after each match and keep only substitutions common to every match.
fn merge_pattern_candidates(
    mut candidates: Vec<PatternCandidate>,
    locals: &mut HashMap<String, Type>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> bool {
    if candidates.len() == 1 {
        (*locals, *subst) = candidates.pop().unwrap();
        return true;
    }
    let Some((first_locals, first_subst)) = candidates.first() else {
        return false;
    };
    for name in first_locals.keys() {
        if candidates
            .iter()
            .all(|(bindings, _)| bindings.get(name) == locals.get(name))
        {
            continue;
        }
        let types = candidates
            .iter()
            .filter_map(|(bindings, substitutions)| {
                bindings.get(name).map(|ty| apply_subst(ty, substitutions))
            })
            .collect();
        locals.insert(name.clone(), normalize_union(types));
    }
    for (variable, ty) in first_subst {
        if candidates
            .iter()
            .all(|(_, substitutions)| substitutions.get(variable) == Some(ty))
        {
            subst.insert(*variable, ty.clone());
        }
    }
    true
}
