use super::{CoreTupleTypeElem, CoreType};

/// Trait instance keys must agree between source declarations and checked calls.
/// Both String spellings lower to the checker's Binary type; other nominal
/// identities, field names and atom literals remain distinct.
pub(super) fn trait_dispatch_argument(ty: &CoreType) -> String {
    let mut ty = ty.clone();
    normalize_dispatch_strings(&mut ty);
    ty.contract_text()
}

fn normalize_dispatch_strings(ty: &mut CoreType) {
    if matches!(ty, CoreType::String)
        || matches!(ty, CoreType::Named(name) if matches!(name.as_str(), "std.core.String" | "std.core.String.String"))
    {
        *ty = CoreType::Binary;
        return;
    }
    match ty {
        CoreType::Apply { args, .. } | CoreType::Union(args) => {
            args.iter_mut().for_each(normalize_dispatch_strings);
        }
        CoreType::List(item) => normalize_dispatch_strings(item),
        CoreType::Tuple(items) => {
            for item in items {
                let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = item;
                normalize_dispatch_strings(ty);
            }
        }
        CoreType::Struct { fields, .. } => {
            for field in std::sync::Arc::make_mut(fields) {
                normalize_dispatch_strings(&mut field.ty);
            }
        }
        CoreType::Map(fields) => {
            for field in fields {
                normalize_dispatch_strings(&mut field.value);
            }
        }
        CoreType::Arrow {
            params,
            return_type,
        } => {
            params.iter_mut().for_each(normalize_dispatch_strings);
            normalize_dispatch_strings(return_type);
        }
        _ => {}
    }
}

impl CoreType {
    /// Visits nominal heads without rewriting field names or atom literals.
    pub(crate) fn visit_names_mut(&mut self, visit: &mut impl FnMut(&mut String)) {
        match self {
            Self::ValuedUnion { representation, .. } => representation.visit_names_mut(visit),
            Self::Named(name) => visit(name),
            Self::Apply { constructor, args } => {
                visit(constructor);
                args.iter_mut().for_each(|ty| ty.visit_names_mut(visit));
            }
            Self::List(item) => item.visit_names_mut(visit),
            Self::Tuple(items) => items.iter_mut().for_each(|item| match item {
                CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                    ty.visit_names_mut(visit);
                }
            }),
            Self::Struct { name, fields } => {
                visit(name);
                std::sync::Arc::make_mut(fields)
                    .iter_mut()
                    .for_each(|field| field.ty.visit_names_mut(visit));
            }
            Self::Map(fields) => fields
                .iter_mut()
                .for_each(|field| field.value.visit_names_mut(visit)),
            Self::Arrow {
                params,
                return_type,
            } => {
                params.iter_mut().for_each(|ty| ty.visit_names_mut(visit));
                return_type.visit_names_mut(visit);
            }
            Self::Union(types) => types.iter_mut().for_each(|ty| ty.visit_names_mut(visit)),
            Self::Int
            | Self::Float
            | Self::Number
            | Self::String
            | Self::Binary
            | Self::Atom
            | Self::Bool
            | Self::Term
            | Self::Deferred
            | Self::Dynamic
            | Self::Never
            | Self::AtomLiteral(_) => {}
        }
    }
}

impl CoreType {
    pub(crate) fn contains_dynamic(&self) -> bool {
        self.any_type(|ty| {
            matches!(ty, Self::Dynamic) || matches!(ty, Self::Named(name) if name == "Dynamic")
        })
    }

    pub(crate) fn contains_deferred(&self) -> bool {
        self.any_type(|ty| matches!(ty, Self::Deferred))
    }

    fn any_type(&self, predicate: fn(&Self) -> bool) -> bool {
        let nested = |ty: &Self| ty.any_type(predicate);
        predicate(self)
            || match self {
                Self::ValuedUnion { representation, .. } => nested(representation),
                Self::Apply { args, .. } | Self::Union(args) => args.iter().any(nested),
                Self::List(item) => nested(item),
                Self::Tuple(items) => items.iter().any(|item| match item {
                    CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => nested(ty),
                }),
                Self::Struct { fields, .. } => fields.iter().any(|field| nested(&field.ty)),
                Self::Map(fields) => fields.iter().any(|field| nested(&field.value)),
                Self::Arrow {
                    params,
                    return_type,
                } => params.iter().any(nested) || nested(return_type),
                Self::Int
                | Self::Float
                | Self::Number
                | Self::String
                | Self::Binary
                | Self::Atom
                | Self::Bool
                | Self::Term
                | Self::Dynamic
                | Self::Deferred
                | Self::Never
                | Self::AtomLiteral(_)
                | Self::Named(_) => false,
            }
    }
}
