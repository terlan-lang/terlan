use std::collections::HashMap;

use crate::terlan_syntax::span::Span;

/// Identifier for an inference type variable.
///
/// Inputs:
/// - Allocated by type inference when a fresh type variable is required.
///
/// Output:
/// - Stable numeric id used inside `Type::Var`.
///
/// Transformation:
/// - Keeps type variables compact and comparable without storing source names.
pub type TypeVarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
/// Variants representing fixed array size.
pub enum ArraySize {
    Known(usize),
    Param(TypeVarId),
}

impl ArraySize {
    pub(crate) fn substitute(self, mapping: &HashMap<TypeVarId, Type>) -> Self {
        let Self::Param(id) = self else {
            return self;
        };
        match mapping.get(&id) {
            Some(Type::LiteralInt(value)) => usize::try_from(*value)
                .map(Self::Known)
                .unwrap_or(Self::Param(id)),
            Some(Type::Var(next)) => Self::Param(*next),
            _ => Self::Param(id),
        }
    }

    pub(crate) fn rename(self, mapping: &HashMap<TypeVarId, TypeVarId>) -> Self {
        match self {
            Self::Known(_) => self,
            Self::Param(id) => Self::Param(mapping.get(&id).copied().unwrap_or(id)),
        }
    }
}

/// Internal Terlan type model used by type checking.
///
/// Inputs:
/// - Parsed type annotations, inferred expression shapes, and imported type
///   metadata.
///
/// Output:
/// - Structural or named type representation consumed by inference,
///   diagnostics, CoreIR lowering, and backend checks.
///
/// Transformation:
/// - Normalizes source-level type forms into a compact enum while preserving
///   enough structure for generics, unions, maps, functions, and literals.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Type {
    Int,
    Float,
    Number,
    Binary,
    Atom,
    Bool,
    Term,
    Dynamic,
    Never,

    LiteralAtom(String),
    LiteralInt(i64),
    LiteralBool(bool),

    Var(TypeVarId),
    Placeholder,
    Apply {
        constructor: TypeVarId,
        args: Vec<Type>,
    },
    Existential {
        params: Vec<TypeVarId>,
        body: Box<Type>,
    },
    List(Box<Type>),
    Tuple(Vec<Type>),
    Union(Vec<Type>),
    Map(Vec<MapFieldType>),
    Array {
        size: ArraySize,
        elem: Box<Type>,
    },

    Named {
        module: Option<String>,
        name: String,
        args: Vec<Type>,
    },

    Function {
        params: Vec<Type>,
        ret: Box<Type>,
    },
    Callable {
        params: Vec<Type>,
        ret: Box<Type>,
        effects: Box<Type>,
    },
}

/// Authority for the built-in row constructors, including reconstructed
/// signatures after type substitution and import qualification.
pub(crate) use crate::terlan_hir::CALLABLE_MODULE;

/// Only canonical rows participate in effect-set normalization and inclusion.
pub(crate) fn effect_members(ty: &Type) -> Option<&[Type]> {
    match ty {
        Type::Named {
            module: Some(module),
            name,
            args,
        } if module == CALLABLE_MODULE && name == "Effects" => Some(args),
        _ => None,
    }
}

/// Returns the canonical closed empty callable-effect row.
pub(crate) fn empty_effect_row() -> Type {
    Type::Named {
        module: Some(CALLABLE_MODULE.to_string()),
        name: "EmptyEffects".to_string(),
        args: Vec::new(),
    }
}

/// Reports whether a type denotes the closed empty callable-effect row.
pub(crate) fn is_empty_effect_row(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Named {
            module,
            name,
            args,
        } if name == "EmptyEffects"
            && args.is_empty()
            && module.as_deref() == Some(CALLABLE_MODULE)
    )
}

/// Constructs a callable, retaining pure arrows as the compact empty-row form.
pub(crate) fn callable_type(params: Vec<Type>, ret: Type, effects: Type) -> Type {
    let effects = normalize_effect_row(effects);
    if is_empty_effect_row(&effects) {
        Type::Function {
            params,
            ret: Box::new(ret),
        }
    } else {
        Type::Callable {
            params,
            ret: Box::new(ret),
            effects: Box::new(effects),
        }
    }
}

fn normalize_effect_row(mut effects: Type) -> Type {
    if effect_members(&effects).is_none() {
        return effects;
    }
    if let Type::Named { args, .. } = &mut effects {
        args.sort_by_key(pretty_type);
        args.dedup();
        if args.is_empty() {
            return empty_effect_row();
        }
    }
    effects
}

/// Field entry in an internal map type.
///
/// Inputs:
/// - Source map field key, value type, and required/optional marker.
///
/// Output:
/// - Hashable map-field type metadata.
///
/// Transformation:
/// - Records typed map field shape without depending on backend map
///   representation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub struct MapFieldType {
    pub(crate) key: String,
    pub(crate) value: Type,
    pub(crate) required: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) readonly: bool,
}

/// Visibility metadata for one struct field during typechecking.
///
/// Inputs:
/// - Source struct field declaration metadata from syntax output.
///
/// Output:
/// - Boolean privacy flag keyed separately from field type information.
///
/// Transformation:
/// - Preserves the source visibility rule without changing the internal `Type`
///   representation used by inference and unification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StructFieldVisibility {
    pub(crate) is_private: bool,
}

/// Diagnostic severity emitted by type checking.
///
/// Inputs:
/// - Typechecker rule outcome.
///
/// Output:
/// - Error or warning severity for CLI diagnostic rendering.
///
/// Transformation:
/// - Separates fatal type errors from advisory diagnostics without changing
///   diagnostic span/message shape.
#[derive(Debug, Clone)]
pub enum DiagSeverity {
    Error,
    Warning,
}

/// Typechecker diagnostic.
///
/// Inputs:
/// - Source span, diagnostic message, and severity.
///
/// Output:
/// - Public diagnostic consumed by CLI, LSP, tests, and release validation.
///
/// Transformation:
/// - Packages typechecker findings into a stable structure independent of
///   command-specific rendering.
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
    pub severity: DiagSeverity,
}

/// Renders a type into the stable, user-facing diagnostic spelling.
///
/// Inputs:
/// - `ty`: inferred, declared, or normalized Terlan type.
///
/// Output:
/// - A display string suitable for diagnostics, summaries, and release tests.
///
/// Transformation:
/// - Recursively maps structural and named type shapes to canonical source-like
///   text without exposing internal type-variable storage details beyond stable
///   `T{id}` placeholders.
pub fn pretty_type(ty: &Type) -> String {
    render_type(ty, false)
}

/// Source annotations use braces and retain the full nominal identity. Callers
/// check the parsed result before admitting a synthesized signature.
pub(super) fn signature_type(ty: &Type) -> String {
    render_type(ty, true)
}

fn render_type(ty: &Type, source: bool) -> String {
    let render = |child: &Type| render_type(child, source);
    match ty {
        Type::Int => "Int".to_string(),
        Type::Float => "Float".to_string(),
        Type::Number => "Number".to_string(),
        Type::Binary if source => "String".to_string(),
        Type::Binary => "Binary".to_string(),
        Type::Atom => "Atom".to_string(),
        Type::Bool => "Bool".to_string(),
        Type::Term => "Term".to_string(),
        Type::Dynamic => "Dynamic".to_string(),
        Type::Never => "Never".to_string(),
        Type::LiteralAtom(atom) if source && atom == "unit" => "Unit".to_string(),
        Type::LiteralAtom(atom) if source => format!("Atom[{atom:?}]"),
        Type::LiteralAtom(atom) => atom.to_string(),
        Type::LiteralInt(value) => format!("{}", value),
        Type::LiteralBool(value) => value.to_string(),
        Type::Var(id) => format!("T{}", id),
        Type::Placeholder => "_".to_string(),
        Type::Apply { constructor, args } => {
            format!(
                "T{}[{}]",
                constructor,
                args.iter().map(render).collect::<Vec<_>>().join(", ")
            )
        }
        Type::Existential { params, body } => format!(
            "exists {}. {}",
            params
                .iter()
                .map(|param| format!("T{}", param))
                .collect::<Vec<_>>()
                .join(", "),
            render(body)
        ),
        Type::List(inner) => format!("List[{}]", render(inner)),
        Type::Array { size, elem } => {
            let size = match size {
                ArraySize::Known(value) => value.to_string(),
                ArraySize::Param(id) => format!("T{id}"),
            };
            format!("Array[{}, {}]", size, render(elem))
        }
        Type::Tuple(items) => {
            let body = items.iter().map(render).collect::<Vec<_>>().join(", ");
            if source {
                format!("{{{body}}}")
            } else {
                format!("({body})")
            }
        }
        Type::Map(fields) => format!(
            "{}{{{}}}",
            if source { "" } else { "#" },
            fields
                .iter()
                .map(|field| { format!("{}: {}", field.key, render(&field.value)) })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Type::Union(items) => items.iter().map(render).collect::<Vec<_>>().join(" | "),
        Type::Named { module, name, args } => {
            let qualified = if let Some(module_name) = module {
                if source {
                    format!("{module_name}.{name}")
                } else {
                    crate::terlan_hir::public_type_path(module_name, name)
                }
            } else {
                name.clone()
            };
            if args.is_empty() {
                qualified
            } else {
                format!(
                    "{}[{}]",
                    qualified,
                    args.iter().map(render).collect::<Vec<_>>().join(", ")
                )
            }
        }
        Type::Function { params, ret } => {
            format!(
                "({}) -> {}",
                params.iter().map(render).collect::<Vec<_>>().join(", "),
                render(ret)
            )
        }
        Type::Callable {
            params,
            ret,
            effects,
        } => {
            let parameters = params.iter().map(render).collect::<Vec<_>>().join(", ");
            // A domain is an argument list. Keep the outer braces even for
            // one tuple argument, and qualify names in synthesized signatures.
            let (constructor, domain) = if source {
                let domain = if params.is_empty() {
                    "std.core.Unit.Unit".to_string()
                } else {
                    format!("{{{parameters}}}")
                };
                (crate::terlan_hir::CALLABLE_TYPE_PATH, domain)
            } else {
                ("Callable", format!("({parameters})"))
            };
            format!(
                "{constructor}[{domain}, {}, {}]",
                render(ret),
                render(effects)
            )
        }
    }
}
