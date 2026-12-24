use std::collections::{HashMap, HashSet};

use crate::terlan_typeck::types::{callable_type, ArraySize};
use crate::terlan_typeck::{atom_type_literal_payload, MapFieldType, Type, TypeVarId};

use super::normalize_union;
use super::text::{
    compact_spaces, is_list_type, is_map_type_expr, is_tuple_type, split_module_name,
    split_top_level_arrow, split_top_level_csv, split_top_level_union, strip_wrapping_parens,
};

/// Parses a textual type expression into the internal type model.
///
/// Inputs:
/// - `input`: source text for a type expression.
/// - `aliases`: visible alias names that should stay named.
/// - `vars`: mutable mapping from type-variable names to ids.
/// - `next_var`: next available type-variable id.
///
/// Output:
/// - `Some(Type)` when the expression is recognized.
/// - `None` for malformed generic, array, map, or nested forms.
///
/// Transformation:
/// - Removes insignificant whitespace, recognizes literals and composite
///   types, and allocates type variables consistently through `vars`.
pub(crate) fn parse_type_expr(
    input: &str,
    aliases: &HashSet<String>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    parse_scoped_type(
        input,
        TypeNames {
            visible: aliases,
            owners: None,
        },
        vars,
        next_var,
    )
}

/// Use the declaring scope when a type's identity determines callable arity.
/// Resolution must precede decomposition of the domain into parameters.
pub(in crate::compiler::typeck) fn parse_declared_type(
    input: &str,
    aliases: &HashSet<String>,
    owners: &HashMap<String, super::QualifiedTypeName>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    parse_scoped_type(
        input,
        TypeNames {
            visible: aliases,
            owners: Some(owners),
        },
        vars,
        next_var,
    )
}

#[derive(Clone, Copy)]
struct TypeNames<'a> {
    visible: &'a HashSet<String>,
    owners: Option<&'a HashMap<String, super::QualifiedTypeName>>,
}

impl TypeNames<'_> {
    fn unbound(self, name: &str, vars: &HashMap<String, TypeVarId>) -> bool {
        !self.visible.contains(name)
            && !vars.contains_key(name)
            && !self.owners.is_some_and(|owners| owners.contains_key(name))
    }

    /// The portable spelling is implicit unless a binder or a declaration
    /// in this scope owns it. A helper import from the standard provider
    /// and the provider's own declarations still denote intrinsic lists.
    fn intrinsic_list(self, vars: &HashMap<String, TypeVarId>) -> bool {
        if vars.contains_key("List") {
            return false;
        }
        let Some(owners) = self.owners else {
            return true;
        };
        let Some(owner) = owners.get("List") else {
            return true;
        };
        owner.name == "List"
            && (owner.module.as_deref() == Some("std.collections.List")
                || (owner.module.is_none()
                    && owners
                        .get("std.collections.List.List")
                        .is_some_and(|local| local.module.is_none() && local.name == "List")))
    }

    fn is_unit_domain(self, domain: &Type) -> bool {
        if let Type::Named {
            module: None,
            name,
            args,
        } = domain
        {
            if let Some(owner) = self.owners.and_then(|owners| owners.get(name)) {
                return args.is_empty()
                    && owner.module.as_deref() == Some("std.core.Unit")
                    && owner.name == "Unit";
            }
        }
        super::is_unit_named_type(domain)
    }
}

fn parse_scoped_type(
    input: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    let raw = input.trim();
    if let Some((params, body)) = split_existential_type(raw) {
        return parse_existential_type(params, body, aliases, vars, next_var);
    }

    let src = compact_spaces(input);
    if src.is_empty() {
        return None;
    }
    if src == "_" {
        return Some(Type::Placeholder);
    }
    if src == "true" {
        return Some(Type::LiteralBool(true));
    }
    if src == "false" {
        return Some(Type::LiteralBool(false));
    }
    if let Some(inner) = strip_wrapping_parens(&src) {
        return parse_scoped_type(inner.trim(), aliases, vars, next_var);
    }

    if let Some(atom) = atom_type_literal_payload(&src) {
        return Some(Type::LiteralAtom(atom));
    }

    if let Some((params, ret)) = split_top_level_arrow(&src) {
        let params = strip_wrapping_parens(&params).unwrap_or(params.as_str());
        let params = if params.trim().is_empty() {
            Vec::new()
        } else {
            split_top_level_csv(params)
                .into_iter()
                .map(|param| parse_scoped_type(param.trim(), aliases, vars, next_var))
                .collect::<Option<Vec<_>>>()?
        };
        let ret = parse_scoped_type(ret.trim(), aliases, vars, next_var)?;
        return Some(Type::Function {
            params,
            ret: Box::new(ret),
        });
    }

    if is_union_type(&src) {
        let variants = split_top_level_union(&src)
            .into_iter()
            .map(|variant| parse_scoped_type(variant.trim(), aliases, vars, next_var))
            .collect::<Option<Vec<_>>>()?;
        return Some(normalize_union(variants));
    }

    if is_list_type(&src) {
        let inner = &src[1..src.len() - 1];
        return Some(Type::List(Box::new(parse_scoped_type(
            inner.trim(),
            aliases,
            vars,
            next_var,
        )?)));
    }

    if let Some((base, args)) = split_named_type(&src) {
        if matches!(
            base,
            crate::terlan_hir::CALLABLE_MODULE | crate::terlan_hir::CALLABLE_TYPE_PATH
        ) || (base == "Callable" && aliases.unbound(base, vars))
        {
            let args = split_top_level_csv(&args);
            let [arguments, result, effects] = args.as_slice() else {
                return None;
            };
            let arguments = parse_scoped_type(arguments.trim(), aliases, vars, next_var)?;
            let params = match arguments {
                Type::Tuple(items) => items,
                domain if aliases.is_unit_domain(&domain) => Vec::new(),
                argument => vec![argument],
            };
            let result = parse_scoped_type(result.trim(), aliases, vars, next_var)?;
            let effects = parse_effect_row(effects.trim(), aliases, vars, next_var)?;
            return Some(callable_type(params, result, effects));
        }

        if base == "List" && aliases.intrinsic_list(vars) {
            let mut args = split_top_level_csv(&args).into_iter();
            let inner = args.next()?;
            if args.next().is_some() {
                return None;
            }
            return Some(Type::List(Box::new(parse_scoped_type(
                inner.trim(),
                aliases,
                vars,
                next_var,
            )?)));
        }

        // Explicitly declared or imported Array types keep their own identity
        // and arity (for example, the JavaScript-native Array[T] wrapper).
        if base == "Array" && aliases.unbound(base, vars) {
            let mut args = split_top_level_csv(&args).into_iter();
            let first = args.next()?;
            let second = args.next()?;
            if args.next().is_some() {
                return None;
            }

            let size = parse_scoped_type(first.trim(), aliases, vars, next_var)?;
            let size = match size {
                Type::LiteralInt(size_value) => ArraySize::Known(usize::try_from(size_value).ok()?),
                Type::Var(id) => ArraySize::Param(id),
                _ => return None,
            };
            let elem = parse_scoped_type(second.trim(), aliases, vars, next_var)?;
            return Some(Type::Array {
                size,
                elem: Box::new(elem),
            });
        }

        let args = split_top_level_csv(&args)
            .into_iter()
            .map(|arg| parse_scoped_type(arg.trim(), aliases, vars, next_var))
            .collect::<Option<Vec<_>>>()?;
        if let Some(constructor) = vars.get(base).copied() {
            return Some(Type::Apply { constructor, args });
        }
        let (module, name) = split_module_name(base);
        return Some(Type::Named { module, name, args });
    }

    if is_map_type_expr(&src) {
        return parse_map_type_expression(&src, aliases, vars, next_var);
    }

    if is_tuple_type(&src) {
        let inner = &src[1..src.len() - 1];
        return Some(Type::Tuple(
            split_top_level_csv(inner)
                .into_iter()
                .map(|item| parse_tuple_type_elem(item.trim(), aliases, vars, next_var))
                .collect::<Option<Vec<_>>>()?,
        ));
    }

    if crate::terlan_syntax::integer_literals::normalize_integer(&src).is_some() {
        return crate::terlan_syntax::integer_literals::parse_integer(&src).map(Type::LiteralInt);
    }
    Some(map_named_or_var(&src, aliases, vars, next_var))
}

/// Resolve short row names in callable position while the lexical bindings
/// are available. Later passes must preserve the identity chosen here.
fn parse_effect_row(
    source: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    use crate::terlan_typeck::types::{empty_effect_row, CALLABLE_MODULE};
    if source == "EmptyEffects" && aliases.unbound(source, vars) {
        return Some(empty_effect_row());
    }
    let mut row = parse_scoped_type(source, aliases, vars, next_var)?;
    if let Type::Named { module, name, .. } = &mut row {
        if module.is_none() && name == "Effects" && aliases.unbound(name, vars) {
            *module = Some(CALLABLE_MODULE.to_owned());
        }
    }
    Some(row)
}

/// Parses a split existential type into the internal model.
///
/// Inputs:
/// - `params`: raw comma-separated binder list.
/// - `body`: raw existential body text.
/// - `aliases`, `vars`, and `next_var`: visible type context.
///
/// Output:
/// - Internal existential type when every binder and the body are valid.
///
/// Transformation:
/// - Allocates binders in a nested type-variable scope, parses the body in
///   that scope, and leaves the caller's outer variable map unchanged.
fn parse_existential_type(
    params: String,
    body: String,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    let mut scoped_vars = vars.clone();
    let mut bound_params = Vec::new();
    for param in split_top_level_csv(&params) {
        let param = param.trim();
        if !is_type_var_identifier(param) {
            return None;
        }
        let id = fresh_type_var(param, &mut scoped_vars, next_var)?;
        bound_params.push(id);
    }
    if bound_params.is_empty() {
        return None;
    }
    let body = parse_scoped_type(body.trim(), aliases, &mut scoped_vars, next_var)?;
    Some(Type::Existential {
        params: bound_params,
        body: Box::new(body),
    })
}

/// Splits an existential type into binder list and body.
///
/// Inputs:
/// - `input`: compacted type expression text.
///
/// Output:
/// - `Some((params, body))` for `exists T, U. Body`.
/// - `None` when the expression is not an existential package type.
///
/// Transformation:
/// - Finds the first top-level dot after the `exists` keyword while respecting
///   nested delimiters in the eventual body text.
pub(crate) fn split_existential_type(input: &str) -> Option<(String, String)> {
    let rest = input.strip_prefix("exists ")?;
    let mut depth_p = 0usize;
    let mut depth_b = 0usize;
    let mut depth_br = 0usize;

    for (index, ch) in rest.char_indices() {
        match ch {
            '(' => depth_p += 1,
            ')' => depth_p = depth_p.saturating_sub(1),
            '[' => depth_b += 1,
            ']' => depth_b = depth_b.saturating_sub(1),
            '{' => depth_br += 1,
            '}' => depth_br = depth_br.saturating_sub(1),
            '.' if depth_p == 0 && depth_b == 0 && depth_br == 0 => {
                let params = rest[..index].trim();
                let body = rest[index + ch.len_utf8()..].trim();
                if params.is_empty() || body.is_empty() {
                    return None;
                }
                return Some((params.to_string(), body.to_string()));
            }
            _ => {}
        }
    }

    None
}

/// Parses one tuple type element.
///
/// Inputs:
/// - `input`: tuple element text, optionally `name: Type` or `_: Type`.
/// - `aliases`: visible alias names.
/// - `vars`: mutable type-variable mapping.
/// - `next_var`: next available type-variable id.
///
/// Output:
/// - Parsed element type, ignoring valid tuple field labels.
///
/// Transformation:
/// - Strips supported tuple labels before delegating to `parse_type_expr`.
fn parse_tuple_type_elem(
    input: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    if let Some((label, value)) = split_named_tuple_type_elem(input) {
        if label == "_" || is_lower_identifier(label) {
            return parse_scoped_type(value.trim(), aliases, vars, next_var);
        }
    }

    parse_scoped_type(input, aliases, vars, next_var)
}

/// Extracts source constructor labels from a single-shape type alias.
///
/// Inputs:
/// - `variants`: source type variants from a type alias declaration or
///   interface summary.
///
/// Output:
/// - Tuple field labels after the leading atom tag for eligible tagged tuple
///   aliases.
/// - Empty vector for atom aliases or non-eligible aliases.
///
/// Transformation:
/// - Reads labels from source text before tuple labels are erased by the
///   internal `Type` model, preserving only lowercase constructor argument
///   names that can be used by named call-site arguments.
pub(crate) fn alias_constructor_param_names_from_variants(variants: &[String]) -> Vec<String> {
    if variants.len() != 1 {
        return Vec::new();
    }
    let src = compact_spaces(&variants[0]);
    if is_union_type(&src) || !(src.starts_with('{') && src.ends_with('}')) {
        return Vec::new();
    }

    let inner = &src[1..src.len() - 1];
    let mut items = split_top_level_csv(inner).into_iter();
    let Some(tag) = items.next() else {
        return Vec::new();
    };
    if atom_type_literal_payload(tag.trim()).is_none() {
        return Vec::new();
    }

    let mut labels = Vec::new();
    for item in items {
        let Some((label, _ty)) = split_named_tuple_type_elem(item.trim()) else {
            return Vec::new();
        };
        if !is_lower_identifier(label) {
            return Vec::new();
        }
        labels.push(label.to_string());
    }
    labels
}

/// Splits a named tuple type element at its top-level colon.
///
/// Inputs:
/// - `input`: tuple element text.
///
/// Output:
/// - `Some((label, value))` when a top-level label separator is found.
/// - `None` when the colon is absent or nested inside another construct.
///
/// Transformation:
/// - Tracks bracket depth and quoted strings so nested colons are preserved.
pub(crate) fn split_named_tuple_type_elem(input: &str) -> Option<(&str, &str)> {
    let mut depth_p = 0usize;
    let mut depth_b = 0usize;
    let mut depth_br = 0usize;
    let mut quote = None;
    let mut escape = false;

    for (i, ch) in input.char_indices() {
        if let Some(quote_ch) = quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == quote_ch {
                quote = None;
            }
            continue;
        }

        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth_p += 1,
            ')' => depth_p = depth_p.saturating_sub(1),
            '[' => depth_b += 1,
            ']' => depth_b = depth_b.saturating_sub(1),
            '{' => depth_br += 1,
            '}' => depth_br = depth_br.saturating_sub(1),
            ':' if i > 0 && depth_p == 0 && depth_b == 0 && depth_br == 0 => {
                return Some((&input[..i], &input[i + ch.len_utf8()..]));
            }
            _ => {}
        }
    }

    None
}

/// Parses a map type expression.
///
/// Inputs:
/// - `input`: candidate `{...}` map type text.
/// - `aliases`: visible alias names.
/// - `vars`: mutable type-variable mapping.
/// - `next_var`: next available type-variable id.
///
/// Output:
/// - `Some(Type::Map(_))` for valid map type syntax.
/// - `None` for non-map input or malformed fields.
///
/// Transformation:
/// - Splits top-level fields and parses each field type.
fn parse_map_type_expression(
    input: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<Type> {
    let src = input;
    if !is_map_type_expr(src) {
        return None;
    }

    let inner = &src[1..src.len() - 1];
    if inner.trim().is_empty() {
        return Some(Type::Map(Vec::new()));
    }

    let fields = split_top_level_csv(inner)
        .into_iter()
        .map(|field| parse_map_type_field(field.trim(), aliases, vars, next_var))
        .collect::<Option<Vec<_>>>()?;

    Some(Type::Map(fields))
}

/// Parses one map type field.
///
/// Inputs:
/// - `input`: field text using `:` as the map field separator.
/// - `aliases`: visible alias names.
/// - `vars`: mutable type-variable mapping.
/// - `next_var`: next available type-variable id.
///
/// Output:
/// - A map-field type descriptor with key, value type, and required flag.
///
/// Transformation:
/// - Splits the field separator and parses the value side as a type.
fn parse_map_type_field(
    input: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<MapFieldType> {
    let (raw_key, raw_value, required) = split_map_field(input)?;
    let key = raw_key.trim().to_string();
    let mut value = parse_scoped_type(raw_value.trim(), aliases, vars, next_var)?;
    let readonly = if let Type::Named {
        module: Some(module),
        name,
        args,
    } = &mut value
    {
        if module == "std.js.Record" && name == "ReadonlyField" && args.len() == 1 {
            value = args.remove(0);
            true
        } else {
            false
        }
    } else {
        false
    };
    Some(MapFieldType {
        key,
        value,
        required,
        readonly,
    })
}

/// Splits a map type field into key, value, and requiredness.
///
/// Inputs:
/// - `input`: map field text.
///
/// Output:
/// - `Some((key, value, true))` for top-level `:`.
/// - `None` when no top-level map-field separator exists.
///
/// Transformation:
/// - Tracks nested delimiters so separators inside type arguments are ignored.
pub(crate) fn split_map_field(input: &str) -> Option<(&str, &str, bool)> {
    let bytes = input.as_bytes();
    let mut depth_p = 0usize;
    let mut depth_b = 0usize;
    let mut depth_br = 0usize;

    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' => depth_p += 1,
            b')' => depth_p = depth_p.saturating_sub(1),
            b'[' => depth_b += 1,
            b']' => depth_b = depth_b.saturating_sub(1),
            b'{' => depth_br += 1,
            b'}' => depth_br = depth_br.saturating_sub(1),
            b':' if depth_p == 0 && depth_b == 0 && depth_br == 0 => {
                return Some((&input[..i], &input[i + 1..], true));
            }
            _ => {}
        }
    }

    None
}

/// Splits a generic named type into base name and argument text.
///
/// Inputs:
/// - `input`: candidate type text such as `Result[T, E]`.
///
/// Output:
/// - Base type name and raw argument list without outer brackets.
///
/// Transformation:
/// - Finds the first top-level `[` and validates the closing `]`.
pub(crate) fn split_named_type(input: &str) -> Option<(&str, String)> {
    let bytes = input.as_bytes();
    if !bytes.contains(&b'[') || !input.ends_with(']') {
        return None;
    }

    let mut depth = 0usize;
    for (i, byte) in bytes.iter().enumerate() {
        match *byte {
            b'[' => {
                if depth == 0 {
                    return split_named_type_inner(input, i);
                }
                depth += 1;
            }
            b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }

    None
}

/// Completes generic named-type splitting after the opening bracket is known.
///
/// Inputs:
/// - `input`: full type text.
/// - `open_index`: byte index of the top-level opening bracket.
///
/// Output:
/// - Base type name and raw argument list when both sides are non-empty enough.
///
/// Transformation:
/// - Trims the base name and removes the outer generic brackets.
pub(crate) fn split_named_type_inner(input: &str, open_index: usize) -> Option<(&str, String)> {
    if !input.ends_with(']') {
        return None;
    }

    let name = input[..open_index].trim();
    let args = input[open_index + 1..input.len() - 1].trim();

    if name.is_empty() {
        None
    } else {
        Some((name, args.to_string()))
    }
}

/// Reports whether type text contains a top-level union separator.
///
/// Inputs:
/// - `input`: compacted type-expression text.
///
/// Output:
/// - `true` when splitting on top-level `|` yields multiple variants.
///
/// Transformation:
/// - Delegates to the depth-aware union splitter.
pub(crate) fn is_union_type(input: &str) -> bool {
    split_top_level_union(input).len() > 1
}

/// Bare annotations resolve these names before consulting local declarations.
pub(crate) fn bare_builtin(text: &str) -> Option<Type> {
    Some(match text {
        "Int" => Type::Int,
        "Float" => Type::Float,
        "Number" => Type::Number,
        "Binary" => Type::Binary,
        "String" | "Text" => Type::Binary,
        "Atom" => Type::Atom,
        "Bool" => Type::Bool,
        "Term" => Type::Term,
        "Dynamic" => Type::Dynamic,
        "Never" => Type::Never,
        _ => return None,
    })
}

/// Maps a bare type token to a primitive, named type, literal, or type variable.
///
/// Inputs:
/// - `text`: compacted bare type token.
/// - `aliases`: visible alias names.
/// - `vars`: mutable type-variable mapping.
/// - `next_var`: next available type-variable id.
///
/// Output:
/// - Internal type corresponding to the token.
///
/// Transformation:
/// - Recognizes primitives first, then qualified names, aliases, fresh generic
///   variables, constructor atoms, and finally ordinary named types.
fn map_named_or_var(
    text: &str,
    aliases: TypeNames<'_>,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Type {
    if let Some(ty) = bare_builtin(text) {
        return ty;
    }
    match text {
        _ if text.contains('.') => {
            let (module, name) = split_module_name(text);
            Type::Named {
                module,
                name,
                args: Vec::new(),
            }
        }
        _ => {
            if let Some(existing) = vars.get(text) {
                return Type::Var(*existing);
            }
            if aliases.visible.contains(text) {
                return Type::Named {
                    module: None,
                    name: text.to_string(),
                    args: Vec::new(),
                };
            }
            if let Some(id) = fresh_type_var(text, vars, next_var) {
                Type::Var(id)
            } else if is_type_constructor_atom(text) {
                Type::LiteralAtom(text.to_string())
            } else {
                Type::Named {
                    module: None,
                    name: text.to_string(),
                    args: Vec::new(),
                }
            }
        }
    }
}

/// Allocates or returns a type variable for a bare uppercase type token.
///
/// Inputs:
/// - `text`: candidate type-variable name.
/// - `vars`: current variable-name mapping.
/// - `next_var`: next allocatable variable id.
///
/// Output:
/// - Existing or newly allocated variable id, or `None` for non-variable text.
///
/// Transformation:
/// - Accepts uppercase unqualified names and mutates the caller-owned mapping
///   so repeated uses of the same name share the same type variable id.
pub(crate) fn fresh_type_var(
    text: &str,
    vars: &mut HashMap<String, TypeVarId>,
    next_var: &mut TypeVarId,
) -> Option<TypeVarId> {
    if !text.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return None;
    }
    if text.contains('.') {
        return None;
    }
    if let Some(existing) = vars.get(text) {
        return Some(*existing);
    }

    let id = *next_var;
    vars.insert(text.to_string(), id);
    *next_var += 1;
    Some(id)
}

/// Validates a source type-variable identifier.
///
/// Inputs:
/// - `text`: candidate type variable name.
///
/// Output:
/// - `true` when the name is an uppercase unqualified type variable token.
///
/// Transformation:
/// - Mirrors `fresh_type_var` eligibility without mutating the variable table.
fn is_type_var_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_uppercase())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && !text.contains('.')
}

/// Validates a constructor-style atom payload.
///
/// Inputs:
/// - `name`: atom payload without source delimiters.
///
/// Output:
/// - `true` when the payload starts lowercase and uses allowed atom characters.
///
/// Transformation:
/// - Enforces Terlan's conservative atom spelling for type-literal payloads.
pub(crate) fn is_type_constructor_atom(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) => {
            if !c.is_ascii_lowercase() {
                return false;
            }
        }
        None => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '-')
}

/// Validates a lowercase Terlan identifier.
///
/// Inputs:
/// - `name`: candidate identifier text.
///
/// Output:
/// - `true` when the identifier starts lowercase and contains only ASCII
///   alphanumerics or underscores.
///
/// Transformation:
/// - Applies the value-level identifier shape used by tuple field labels.
pub(crate) fn is_lower_identifier(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Allocate declaration binders in source order before parsing an annotation.
pub(in crate::compiler::typeck) fn generic_type_variables(
    params: &[String],
) -> (HashMap<String, TypeVarId>, TypeVarId) {
    let vars = params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            (
                crate::terlan_typeck::normalize_type_param_name(param),
                index,
            )
        })
        .collect();
    (vars, params.len())
}
