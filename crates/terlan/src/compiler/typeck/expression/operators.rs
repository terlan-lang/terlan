use super::*;

#[cfg(test)]
#[path = "operators_test.rs"]
mod tests;

/// Accept known numeric operands directly. Only unresolved operands need
/// a constraint, with Number as the expected type.
fn check_numeric_operand(value: &Type, subst: &mut HashMap<TypeVarId, Type>) -> Result<(), String> {
    if is_numeric_operand(&apply_subst(value, subst)) {
        return Ok(());
    }
    unify(&Type::Number, value, subst)
}

/// Infers a binary operator expression.
///
/// Inputs:
/// - `expr`: syntax-output binary operator expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - Operator result type, or `Dynamic` for malformed operators.
///
/// Transformation:
/// - Infers both operands, parses the operator token, and delegates to binary
///   type rules.
pub(super) fn infer_syntax_binary_op(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let op = syntax_binary_op(expr.operator.as_deref());
    let left_type = expr
        .children
        .first()
        .map(|left| infer_syntax_expr(left, locals, ctx, subst, errors))
        .unwrap_or(Type::Dynamic);
    let right_type = expr
        .children
        .get(1)
        .map(|right| {
            if matches!(op, SyntaxBinaryOp::And) {
                if let Some(left) = expr.children.first() {
                    let right_locals = guard_scope(left, locals, ctx, subst);
                    return infer_syntax_expr(right, &right_locals, ctx, subst, errors);
                }
            }
            infer_syntax_expr(right, locals, ctx, subst, errors)
        })
        .unwrap_or(Type::Dynamic);
    infer_syntax_binary_types(&op, &left_type, &right_type, ctx.aliases, subst, errors)
}

/// Infers a unary operator expression.
///
/// Inputs:
/// - `expr`: syntax-output unary operator expression.
/// - `locals`, `ctx`, `subst`, and `errors`: active expression inference state.
///
/// Output:
/// - Unary operator result type.
///
/// Transformation:
/// - Infers the operand, then applies numeric or boolean unary constraints.
pub(super) fn infer_syntax_unary_op(
    expr: &SyntaxExprOutput,
    locals: &HashMap<String, Type>,
    ctx: &ExprInferContext,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    let inner_type = expr
        .children
        .first()
        .map(|inner| infer_syntax_expr(inner, locals, ctx, subst, errors))
        .unwrap_or(Type::Dynamic);
    infer_unary_operator(
        expr.operator.as_deref().unwrap_or(""),
        &inner_type,
        subst,
        errors,
    )
}

/// Applies unary operator type rules.
///
/// Inputs:
/// - `op`: unary operator token.
/// - `value`: inferred operand type.
/// - `subst` and `errors`: active substitution and diagnostic state.
///
/// Output:
/// - Operator result type.
///
/// Transformation:
/// - Constrains numeric negation to numbers and logical negation to booleans.
fn infer_unary_operator(
    op: &str,
    value: &Type,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    match op {
        "-" => {
            if let Err(message) = check_numeric_operand(value, subst) {
                errors.push(message);
            }
            let normalized = apply_subst(value, subst);
            if is_int_like(&normalized) {
                Type::Int
            } else if matches!(normalized, Type::Float) {
                Type::Float
            } else {
                Type::Number
            }
        }
        "not" | "!" => {
            if let Err(message) = unify(&Type::Bool, value, subst) {
                errors.push(message);
            }
            Type::Bool
        }
        "~" => {
            if let Err(message) = unify(&Type::Int, value, subst) {
                errors.push(message);
            }
            Type::Int
        }
        _ => Type::Dynamic,
    }
}

/// Applies binary operator type rules.
///
/// Inputs:
/// - `op`: parsed binary operator.
/// - `left` and `right`: inferred operand types.
/// - `aliases`, `subst`, and `errors`: alias, substitution, and diagnostic
///   state.
///
/// Output:
/// - Operator result type.
///
/// Transformation:
/// - Enforces arithmetic, comparison, boolean, and division constraints and
///   returns the source-level operator result type.
fn infer_syntax_binary_types(
    op: &SyntaxBinaryOp,
    left: &Type,
    right: &Type,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
    errors: &mut Vec<String>,
) -> Type {
    match op {
        SyntaxBinaryOp::Add
            if is_string_concat_pair(&apply_subst(left, subst), &apply_subst(right, subst)) =>
        {
            Type::Binary
        }
        SyntaxBinaryOp::Add | SyntaxBinaryOp::Sub | SyntaxBinaryOp::Mul | SyntaxBinaryOp::Div => {
            if let Err(message) = check_numeric_operand(left, subst) {
                errors.push(format!("left side {}", message));
            }
            if let Err(message) = check_numeric_operand(right, subst) {
                errors.push(format!("right side {}", message));
            }

            let normalized_left = apply_subst(left, subst);
            let normalized_right = apply_subst(right, subst);
            if is_int_like(&normalized_left) && is_int_like(&normalized_right) {
                Type::Int
            } else if normalized_left == Type::Float || normalized_right == Type::Float {
                Type::Float
            } else {
                Type::Number
            }
        }
        SyntaxBinaryOp::DivRem
        | SyntaxBinaryOp::ShiftLeft
        | SyntaxBinaryOp::ShiftRight
        | SyntaxBinaryOp::BitAnd
        | SyntaxBinaryOp::BitXor
        | SyntaxBinaryOp::BitOr => {
            if let Err(message) = unify(&Type::Int, left, subst) {
                errors.push(format!("left side {}", message));
            }
            if let Err(message) = unify(&Type::Int, right, subst) {
                errors.push(format!("right side {}", message));
            }
            Type::Int
        }
        SyntaxBinaryOp::Eq
        | SyntaxBinaryOp::EqEq
        | SyntaxBinaryOp::EqEqEq
        | SyntaxBinaryOp::NotEq
        | SyntaxBinaryOp::NotEqEq => {
            if let Err(message) = unify_equality_types(left, right, aliases, subst) {
                errors.push(message);
            }
            Type::Bool
        }
        SyntaxBinaryOp::Lt | SyntaxBinaryOp::Gt | SyntaxBinaryOp::LtEq | SyntaxBinaryOp::GtEq => {
            if let Err(message) = unify_ordered_types(left, right, aliases, subst) {
                errors.push(message);
            }
            Type::Bool
        }
        SyntaxBinaryOp::Range => {
            if let Err(message) = unify(&Type::Int, left, subst) {
                errors.push(format!("left side {}", message));
            }
            if let Err(message) = unify(&Type::Int, right, subst) {
                errors.push(format!("right side {}", message));
            }
            int_range_type()
        }
        SyntaxBinaryOp::In => {
            if let Err(message) = unify(&Type::Int, left, subst) {
                errors.push(format!("left side {}", message));
            }
            if let Err(message) = unify(&int_range_type(), right, subst) {
                errors.push(format!("right side {}", message));
            }
            Type::Bool
        }
        SyntaxBinaryOp::And | SyntaxBinaryOp::Or => {
            if let Err(message) = unify(&Type::Bool, left, subst) {
                errors.push(format!("left side {}", message));
            }
            if let Err(message) = unify(&Type::Bool, right, subst) {
                errors.push(format!("right side {}", message));
            }
            Type::Bool
        }
    }
}

/// Returns whether a type is the Terlan string/text representation.
///
/// Inputs:
/// - `ty`: inferred operand type.
///
/// Output:
/// - `true` for string literals and named `String` values.
///
/// Transformation:
/// - Treats the current compiler-internal `Binary` string representation and
///   explicit `String` type references as the same source-level string
///   surface for `Add[String, String, String]`.
fn is_string_like(ty: &Type) -> bool {
    matches!(ty, Type::Binary)
        || matches!(
            ty,
            Type::Named {
                name,
                ..
            } if name == "String"
        )
}

/// Returns whether two operands form a string concatenation pair.
///
/// Inputs:
/// - `left` and `right`: inferred operand types for `+`.
///
/// Output:
/// - `true` when either side is string-like and the other side is string-like
///   or a printable scalar.
///
/// Transformation:
/// - Keeps numeric `+` separate from display-oriented concatenation while
///   allowing common `"prefix" + value` print-path code without explicit
///   `to_string` calls.
fn is_string_concat_pair(left: &Type, right: &Type) -> bool {
    (is_string_like(left) && is_string_concat_operand(right))
        || (is_string_like(right) && is_string_concat_operand(left))
}

/// Returns whether a type can participate in string concatenation.
///
/// Inputs:
/// - `ty`: inferred operand type.
///
/// Output:
/// - `true` for strings and scalar values with stable textual rendering.
///
/// Transformation:
/// - Limits implicit display conversion to primitive scalar shapes so records,
///   collections, and functions still require explicit formatting APIs.
fn is_string_concat_operand(ty: &Type) -> bool {
    is_string_like(ty)
        || matches!(
            ty,
            Type::Int
                | Type::Float
                | Type::Number
                | Type::Bool
                | Type::Atom
                | Type::LiteralAtom(_)
                | Type::LiteralInt(_)
        )
}

/// Unifies equality operands with transparent alias expansion.
///
/// Inputs:
/// - `left` and `right`: inferred operand types from an equality expression.
/// - `aliases`: the visible type aliases for the current inference context.
/// - `subst`: the mutable type-variable substitution table.
///
/// Output:
/// - `Ok(())` when the operands are directly compatible, or compatible after
///   transparent alias expansion.
/// - The original direct-unification diagnostic when expansion still fails.
///
/// Transformation:
/// - Tries both operand directions because equality is symmetric while
///   assignment unification is directional for unions and subtypes.
/// - Retries with transparent aliases and commits only successful substitutions.
fn unify_equality_types(
    left: &Type,
    right: &Type,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    if let Err(original_message) = unify_equality_either_direction(left, right, subst) {
        if are_broadly_equal(left, right) {
            return Ok(());
        }
        // A local can already carry the unfolded body of a call's
        // declared alias. Compare each expansion with the checked peer
        // before opening its recursive references another level.
        let left_expanded = expand_type_aliases(left, aliases);
        if left_expanded == *right {
            return Ok(());
        }
        let right_expanded = expand_type_aliases(right, aliases);
        if right_expanded == *left {
            return Ok(());
        }
        if unify_equality_either_direction(&left_expanded, &right_expanded, subst).is_err()
            && !are_broadly_equal(&left_expanded, &right_expanded)
        {
            return Err(original_message);
        }
    }

    Ok(())
}

/// Tests operand compatibility without leaking substitutions from rejected trials.
fn unify_equality_either_direction(
    left: &Type,
    right: &Type,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let mut trial = subst.clone();
    let original_error = match unify(left, right, &mut trial) {
        Ok(()) => {
            *subst = trial;
            return Ok(());
        }
        Err(error) => error,
    };
    let mut trial = subst.clone();
    if unify(right, left, &mut trial).is_ok() {
        *subst = trial;
        Ok(())
    } else {
        Err(original_error)
    }
}

/// Assignment compatibility alone does not provide an ordering. In particular,
/// Dynamic accepts any value and matching aggregate types support equality only.
fn unify_ordered_types(
    left: &Type,
    right: &Type,
    aliases: &HashMap<String, TypeAlias>,
    subst: &mut HashMap<TypeVarId, Type>,
) -> Result<(), String> {
    let normalize = |ty| expand_type_aliases(&apply_subst(ty, subst), aliases);
    let left = normalize(left);
    let right = normalize(right);
    match (ordering_domain(&left), ordering_domain(&right)) {
        (Some(a), Some(b)) if a == b => Ok(()),
        (Some(_), None) if matches!(right, Type::Var(_)) => unify(&right, &left, subst),
        (None, Some(_)) if matches!(left, Type::Var(_)) => unify(&left, &right, subst),
        _ => Err(format!(
            "ordered comparison requires compatible scalar operands, found {} and {}",
            pretty_type(&left),
            pretty_type(&right)
        )),
    }
}

/// A union is ordered only if every possible pair belongs to one domain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OrderingDomain {
    Number,
    Bool,
    Atom,
    String,
    Unit,
}

fn ordering_domain(ty: &Type) -> Option<OrderingDomain> {
    match ty {
        Type::Int | Type::LiteralInt(_) | Type::Float | Type::Number => {
            Some(OrderingDomain::Number)
        }
        Type::Bool | Type::LiteralBool(_) => Some(OrderingDomain::Bool),
        Type::Atom | Type::LiteralAtom(_) => Some(OrderingDomain::Atom),
        Type::Union(arms) => {
            let (first, rest) = arms.split_first()?;
            let domain = ordering_domain(first)?;
            rest.iter()
                .all(|arm| ordering_domain(arm) == Some(domain))
                .then_some(domain)
        }
        _ if is_string_like(ty) => Some(OrderingDomain::String),
        _ if is_unit_named_type(ty) => Some(OrderingDomain::Unit),
        _ => None,
    }
}

/// Returns whether two non-identical literal or primitive types can be checked
/// for equality.
///
/// Inputs:
/// - `left` and `right`: inferred equality operand types after ordinary
///   unification failed.
///
/// Output:
/// - `true` when both operands are in the same equality-compatible family.
///
/// Transformation:
/// - Widens literal operands only for equality typing. This keeps exact
///   literal types available for patterns while allowing expressions such as
///   `{1, "a"} != {2, "a"}` to typecheck as ordinary structural equality.
fn are_broadly_equal(left: &Type, right: &Type) -> bool {
    left == right
        || (is_numeric_operand(left) && is_numeric_operand(right))
        || (is_atom_comparison_operand(left) && is_atom_comparison_operand(right))
        || (is_string_like(left) && is_string_like(right))
        || matches!((left, right), (Type::Bool, Type::Bool))
        || are_structurally_equal_compatible(left, right)
}

fn are_structurally_equal_compatible(left: &Type, right: &Type) -> bool {
    match (left, right) {
        (Type::List(left), Type::List(right)) => are_broadly_equal(left, right),
        (Type::Tuple(left), Type::Tuple(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| are_broadly_equal(left, right))
        }
        (Type::Map(left), Type::Map(right)) => {
            left.len() == right.len()
                && left.iter().all(|left_field| {
                    right
                        .iter()
                        .find(|right_field| {
                            right_field.key == left_field.key
                                && right_field.required == left_field.required
                        })
                        .is_some_and(|right_field| {
                            are_broadly_equal(&left_field.value, &right_field.value)
                        })
                })
        }
        (
            Type::Array {
                size: left_size,
                elem: left_elem,
            },
            Type::Array {
                size: right_size,
                elem: right_elem,
            },
        ) => left_size == right_size && are_broadly_equal(left_elem, right_elem),
        (
            Type::Named {
                module: left_module,
                name: left_name,
                args: left_args,
            },
            Type::Named {
                module: right_module,
                name: right_name,
                args: right_args,
            },
        ) => {
            left_module == right_module
                && left_name == right_name
                && left_args.len() == right_args.len()
                && left_args
                    .iter()
                    .zip(right_args)
                    .all(|(left, right)| are_broadly_equal(left, right))
        }
        _ => false,
    }
}

pub(super) fn is_numeric_operand(ty: &Type) -> bool {
    match ty {
        Type::Int | Type::LiteralInt(_) | Type::Float | Type::Number => true,
        Type::Union(arms) => !arms.is_empty() && arms.iter().all(is_numeric_operand),
        _ => false,
    }
}

fn is_atom_comparison_operand(ty: &Type) -> bool {
    matches!(ty, Type::Atom | Type::LiteralAtom(_))
}

/// Checks whether a type can act as an integer.
///
/// Inputs:
/// - `ty`: inferred type.
///
/// Output:
/// - `true` for `Int` and integer literals.
///
/// Transformation:
/// - Branches can infer a finite set of integers. Only numeric operators
///   widen that set, leaving the assignment and pattern domains intact.
fn is_int_like(ty: &Type) -> bool {
    match ty {
        Type::Int | Type::LiteralInt(_) => true,
        Type::Union(arms) => !arms.is_empty() && arms.iter().all(is_int_like),
        _ => false,
    }
}

/// Returns the public source type for an inclusive integer range.
///
/// Inputs:
/// - None.
///
/// Output:
/// - `std.range.Range.Range` as a named source-level type.
///
/// Transformation:
/// - Reuses the concrete public standard-library type so `..` sugar does not
///   drift into a private compiler-only range type.
fn int_range_type() -> Type {
    Type::Named {
        module: Some("std.range.Range".to_string()),
        name: "Range".to_string(),
        args: Vec::new(),
    }
}

/// Binary operators recognized by expression type inference.
///
/// Inputs:
/// - Constructed from syntax-output operator text by `syntax_binary_op`.
///
/// Output:
/// - Internal operator category used to select type inference rules.
///
/// Transformation:
/// - Groups spelling variants such as `!=` and `/=` into one semantic branch
///   while preserving compatibility branches that still need diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyntaxBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    EqEq,
    EqEqEq,
    NotEq,
    NotEqEq,
    GtEq,
    Lt,
    Gt,
    LtEq,
    DivRem,
    ShiftLeft,
    ShiftRight,
    BitAnd,
    BitXor,
    BitOr,
    Range,
    In,
    And,
    Or,
}

/// Converts syntax-output operator text into an internal operator category.
///
/// Inputs:
/// - `operator`: optional operator spelling from a syntax-output binary
///   expression.
///
/// Output:
/// - Internal binary operator category.
///
/// Transformation:
/// - Maps supported arithmetic, comparison, and boolean spellings to the
///   inference enum, defaulting to assignment-style equality for missing or
///   unknown spellings to preserve existing recovery behavior.
fn syntax_binary_op(operator: Option<&str>) -> SyntaxBinaryOp {
    match operator.unwrap_or("=") {
        "+" => SyntaxBinaryOp::Add,
        "-" => SyntaxBinaryOp::Sub,
        "*" => SyntaxBinaryOp::Mul,
        "/" => SyntaxBinaryOp::Div,
        "=" => SyntaxBinaryOp::Eq,
        "==" => SyntaxBinaryOp::EqEq,
        "=:=" => SyntaxBinaryOp::EqEqEq,
        "!=" | "/=" => SyntaxBinaryOp::NotEq,
        "=/=" => SyntaxBinaryOp::NotEqEq,
        ">=" => SyntaxBinaryOp::GtEq,
        "<" => SyntaxBinaryOp::Lt,
        ">" => SyntaxBinaryOp::Gt,
        "<=" => SyntaxBinaryOp::LtEq,
        "div" | "rem" => SyntaxBinaryOp::DivRem,
        "<<" => SyntaxBinaryOp::ShiftLeft,
        ">>" => SyntaxBinaryOp::ShiftRight,
        "&" => SyntaxBinaryOp::BitAnd,
        "^" => SyntaxBinaryOp::BitXor,
        "|" => SyntaxBinaryOp::BitOr,
        ".." => SyntaxBinaryOp::Range,
        "in" => SyntaxBinaryOp::In,
        "and" => SyntaxBinaryOp::And,
        "or" => SyntaxBinaryOp::Or,
        _ => SyntaxBinaryOp::Eq,
    }
}
