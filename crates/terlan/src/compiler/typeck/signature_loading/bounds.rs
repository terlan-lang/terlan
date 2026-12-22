//! Shared constraints for source and imported callable signatures.

use super::*;

/// A callable may constrain both its generic parameters and individual arguments.
pub(in super::super) fn parse_callable_bounds(
    generic_params: &[String],
    generic_bounds: &[String],
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<Vec<FunctionBound>> {
    let mut bounds = parse_generic_bounds(generic_bounds, vars, alias_names)?;
    bounds.extend(parse_structural_implication_bounds(
        generic_params,
        vars,
        alias_names,
    )?);
    Some(bounds)
}

/// Parses structural implications carried by generic parameter declarations.
///
/// Structural evidence uses the ordinary function-bound pipeline internally,
/// but its reserved bound name cannot collide with a source trait. The first
/// argument is the constrained type variable and the second is its required
/// closed field shape or qualified upper bound.
pub(in super::super) fn parse_structural_implication_bounds(
    generic_params: &[String],
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<Vec<FunctionBound>> {
    generic_params
        .iter()
        .filter(|param| param.contains("=>"))
        .map(|param| {
            let (subject, target) = param.split_once("=>")?;
            let subject = normalize_type_param_name(subject);
            let subject = Type::Var(*vars.get(&subject)?);
            let mut shape_vars = vars.clone();
            let mut next_var = shape_vars.values().copied().max().map_or(0, |id| id + 1);
            let shape =
                parse_type_expr(target.trim(), alias_names, &mut shape_vars, &mut next_var)?;
            matches!(
                shape,
                Type::Map(_)
                    | Type::Named {
                        module: Some(_),
                        ..
                    }
            )
            .then_some(FunctionBound {
                trait_name: STRUCTURAL_IMPLICATION_BOUND.to_string(),
                trait_args: vec![subject, shape],
            })
        })
        .collect()
}

/// Parses source generic constraints into function bounds.
///
/// Inputs:
/// - `generic_bounds`: raw source bound strings from a callable declaration.
/// - `vars`: generic type variables visible in that declaration.
/// - `alias_names`: visible type names used while parsing bound arguments.
///
/// Output:
/// - Function-bound list that can be checked during callable body inference.
///
/// Transformation:
/// - Supports both `T: Trait` and direct trait-reference forms, splits
///   top-level `+` constraints, and fills omitted trait arguments with the
///   constrained type variable.
pub(in super::super) fn parse_generic_bounds(
    generic_bounds: &[String],
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<Vec<FunctionBound>> {
    let mut bounds = Vec::new();
    for bound in generic_bounds {
        if let Some((left, right)) = bound.split_once(':') {
            let type_var = normalize_type_param_name(left.trim());
            let &type_var_id = vars.get(&type_var)?;

            let trait_expressions = split_top_level_plus(right.trim());
            if trait_expressions.is_empty() {
                return None;
            }
            for trait_expr in trait_expressions {
                let mut parsed_bound =
                    parse_function_bound_trait_ref(&trait_expr, vars, alias_names)?;
                if parsed_bound.trait_args.is_empty() {
                    parsed_bound.trait_args.push(Type::Var(type_var_id));
                }
                bounds.push(parsed_bound);
            }
            continue;
        }

        bounds.push(parse_function_bound_trait_ref(bound, vars, alias_names)?);
    }

    Some(bounds)
}

/// Converts one trait-reference constraint into a function bound.
///
/// Inputs:
/// - `trait_ref`: trait reference text such as `Eq[A]` or `Show[String]`.
/// - `vars`: generic type variables visible in the callable signature.
/// - `alias_names`: type aliases visible to type-expression parsing.
///
/// Output:
/// - `Some(FunctionBound)` when the trait reference parses and every type
///   argument can be converted to a typechecker `Type`.
/// - `None` when the reference is malformed or contains unsupported type
///   syntax.
///
/// Transformation:
/// - Parses the trait reference, preserves the trait name, and lowers type
///   arguments into semantic type payloads without attaching the bound to a
///   specific parameter name. This is the canonical `[Eq[A]]` constraint-list
///   path.
fn parse_function_bound_trait_ref(
    trait_ref: &str,
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<FunctionBound> {
    let trait_instance = parse_trait_instance_from_text(trait_ref)?;
    let mut bound_arg_vars = vars.clone();
    let mut next_bound_arg_var = bound_arg_vars.len();
    let mut args = Vec::new();

    for raw_arg in &trait_instance.type_args {
        args.push(parse_type_expr(
            raw_arg,
            alias_names,
            &mut bound_arg_vars,
            &mut next_bound_arg_var,
        )?);
    }

    Some(FunctionBound {
        trait_name: trait_instance.name,
        trait_args: args,
    })
}
