//! Expected-result annotations for structural Option, Result, and union constructors.

use crate::compiler::native_ir::standard_abi;
use crate::terlan_typeck::{CoreExpr, CoreTupleTypeElem, CoreType};

/// Attaches declared results before transparent aliases erase constructor identity.
pub(in crate::compiler::native_ir) fn annotate_function_result_constructors(
    core: &mut crate::terlan_typeck::CoreModule,
) {
    for function in &mut core.functions {
        let Some(expected) = function.core_return_type.as_ref() else {
            continue;
        };
        for clause in &mut function.clauses {
            if let Some(body) = clause.body.core_expr.as_mut() {
                annotate_expected_structural_constructors(body, expected);
            }
        }
    }
}
pub(crate) fn annotate_expected_structural_constructors(expr: &mut CoreExpr, expected: &CoreType) {
    // Every member needs the union carrier at call and return boundaries.
    // Reference members also change representation when a closed union is boxed.
    if super::super::union_values::is_boxed(expected) {
        if !matches!(expr, CoreExpr::Cast { target_type, .. } if target_type == expected) {
            *expr = CoreExpr::Cast {
                expr: Box::new(expr.clone()),
                target_type: expected.clone(),
            };
        }
        return;
    }
    if let (CoreExpr::Atom(atom), CoreType::Union(variants)) = (&*expr, expected) {
        if variants
            .iter()
            .any(|variant| matches!(variant, CoreType::AtomLiteral(name) if name == atom))
            && variants
                .iter()
                .any(|variant| !matches!(variant, CoreType::AtomLiteral(_)))
        {
            *expr = CoreExpr::Cast {
                expr: Box::new(expr.clone()),
                target_type: expected.clone(),
            };
            return;
        }
    }
    if let CoreExpr::Cast {
        expr: constructor,
        target_type,
    } = expr
    {
        if let CoreExpr::ConstructorCall { constructor, .. } = constructor.as_ref() {
            if structural_constructor_matches(constructor, expected) {
                *target_type = expected.clone();
                return;
            }
        }
    }
    if let CoreExpr::ConstructorCall { constructor, .. } = expr {
        if structural_constructor_matches(constructor, expected) {
            let constructor = std::mem::replace(expr, CoreExpr::Atom("Unit".to_string()));
            *expr = CoreExpr::Cast {
                expr: Box::new(constructor),
                target_type: expected.clone(),
            };
            return;
        }
    }
    match expr {
        CoreExpr::Lam { body, .. } => {
            if let CoreType::Arrow { return_type, .. } = expected {
                annotate_expected_structural_constructors(body, return_type);
            }
        }
        CoreExpr::Let { body, .. } => annotate_expected_structural_constructors(body, expected),
        CoreExpr::If { clauses } => {
            for clause in clauses {
                annotate_expected_structural_constructors(&mut clause.body, expected);
            }
        }
        CoreExpr::Case { clauses, .. } => {
            for clause in clauses {
                annotate_expected_structural_constructors(&mut clause.body, expected);
            }
        }
        CoreExpr::Try {
            body,
            of_clauses,
            catch_clauses,
            ..
        } => {
            annotate_expected_structural_constructors(body, expected);
            for clause in of_clauses.iter_mut().chain(catch_clauses) {
                annotate_expected_structural_constructors(&mut clause.body, expected);
            }
        }
        _ => {}
    }
}

fn structural_constructor_matches(constructor: &str, expected: &CoreType) -> bool {
    let name = constructor.rsplit('.').next().unwrap_or(constructor);
    match expected {
        CoreType::Apply { constructor, args }
            if standard_abi::option(constructor) && args.len() == 1 =>
        {
            matches!(name, "None" | "Some")
        }
        CoreType::Apply { constructor, args }
            if standard_abi::result(constructor) && args.len() == 2 =>
        {
            matches!(name, "Ok" | "Err")
        }
        CoreType::Union(variants) => variants.iter().any(|variant| {
            let CoreType::Tuple(elements) = variant else {
                return false;
            };
            let Some(first) = elements.first() else {
                return false;
            };
            let atom = match first {
                CoreTupleTypeElem::Type(CoreType::AtomLiteral(atom))
                | CoreTupleTypeElem::Field {
                    ty: CoreType::AtomLiteral(atom),
                    ..
                } => atom,
                _ => return false,
            };
            (name == "Err" && atom == "error")
                || crate::terlan_syntax::type_name_to_atom_payload(name) == *atom
        }),
        _ => false,
    }
}
