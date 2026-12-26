use super::{CoreMapTypeField, CoreStructTypeField, CoreTupleTypeElem, CoreType};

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
        || matches!(ty, CoreType::Named(name) if CoreType::is_qualified_string_name(name))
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
    /// Bare names still require lexical resolution in source signatures.
    pub(crate) fn is_qualified_string_name(name: &str) -> bool {
        matches!(name, "std.core.String" | "std.core.String.String")
    }

    /// The checker erases String to Binary. Restore only leaves proven by
    /// the signature, retaining inferred arguments in every other position.
    /// A declaration variable cannot prove the layout of its substitution.
    pub(crate) fn with_declared_text_layout(&self, declared: &Self) -> Option<Self> {
        if !self.any_type(|ty| matches!(ty, Self::Binary)) {
            return Some(self.clone());
        }
        if matches!(self, Self::Binary) {
            return matches!(declared, Self::String | Self::Binary).then(|| declared.clone());
        }
        // Compare the heads including field keys, nominal owners and arity
        // before pairing children using the shared Core type traversal.
        let mut children = Vec::new();
        let head = declared.map_children(|ty| {
            children.push(ty.clone());
            Self::Deferred
        });
        if self.map_children(|_| Self::Deferred) != head {
            return None;
        }
        let mut children = children.into_iter();
        let result = self.map_children(|child| {
            children
                .next()
                .and_then(|ty| child.with_declared_text_layout(&ty))
                .unwrap_or(Self::Deferred)
        });
        (!result.contains_deferred()).then_some(result)
    }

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
            | Self::IntLiteral(_)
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
        self.any_type(Self::is_dynamic_type)
    }

    pub(crate) fn is_dynamic_type(&self) -> bool {
        matches!(self, Self::Dynamic) || matches!(self, Self::Named(name) if name == "Dynamic")
    }

    /// A concrete storage witness excludes both explicit dynamic values
    /// and slots for which operand inference has yet to supply evidence.
    pub(crate) fn contains_dynamic_or_deferred(&self) -> bool {
        self.any_type(|ty| ty.is_dynamic_type() || matches!(ty, Self::Deferred))
    }

    pub(crate) fn contains_deferred(&self) -> bool {
        self.any_type(|ty| matches!(ty, Self::Deferred))
    }

    /// Test the entire signature, including types nested in callbacks and fields.
    pub(crate) fn any_type(&self, predicate: impl FnMut(&Self) -> bool) -> bool {
        self.any_type_within(predicate, |_| true)
    }

    /// Visit each owner, expanding shared fields once per query. A query can
    /// stop at a declaration boundary such as a valued union's representation.
    /// The immutable root keeps all field allocations alive for this walk.
    pub(crate) fn any_type_within(
        &self,
        mut predicate: impl FnMut(&Self) -> bool,
        descend: impl Fn(&Self) -> bool,
    ) -> bool {
        fn visit(
            ty: &CoreType,
            predicate: &mut impl FnMut(&CoreType) -> bool,
            descend: &impl Fn(&CoreType) -> bool,
            expanded: &mut std::collections::HashSet<*const CoreStructTypeField>,
        ) -> bool {
            if predicate(ty) {
                return true;
            }
            if !descend(ty) {
                return false;
            }
            if let CoreType::Struct { fields, .. } = ty {
                if !expanded.insert(fields.as_ptr()) {
                    return false;
                }
            }
            ty.any_child(|child| visit(child, predicate, descend, expanded))
        }
        visit(
            self,
            &mut predicate,
            &descend,
            &mut std::collections::HashSet::new(),
        )
    }

    /// Visit direct children in declaration order. The caller decides
    /// whether to descend through physical layouts such as valued unions.
    pub(crate) fn any_child(&self, mut nested: impl FnMut(&Self) -> bool) -> bool {
        match self {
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
            } => params.iter().any(&mut nested) || nested(return_type),
            Self::Int
            | Self::IntLiteral(_)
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

impl CoreType {
    /// Transform each direct child while retaining nominal identities, field
    /// metadata and shared record layouts. Callers control recursion so alias
    /// expansion can guard cycles at the declaration boundary.
    pub(crate) fn map_children(&self, mut map: impl FnMut(&Self) -> Self) -> Self {
        match self {
            Self::Apply { constructor, args } => Self::Apply {
                constructor: constructor.clone(),
                args: args.iter().map(map).collect(),
            },
            Self::ValuedUnion {
                owner,
                representation,
            } => Self::ValuedUnion {
                owner: owner.clone(),
                representation: Box::new(map(representation)),
            },
            Self::List(element) => Self::List(Box::new(map(element))),
            Self::Tuple(elements) => Self::Tuple(
                elements
                    .iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => CoreTupleTypeElem::Type(map(ty)),
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name: name.clone(),
                            ty: map(ty),
                        },
                    })
                    .collect(),
            ),
            Self::Struct { name, fields } => Self::Struct {
                name: name.clone(),
                fields: CoreStructTypeField::map_types(fields, map),
            },
            Self::Map(fields) => Self::Map(
                fields
                    .iter()
                    .map(|field| CoreMapTypeField {
                        key: field.key.clone(),
                        operator: field.operator.clone(),
                        readonly: field.readonly,
                        value: map(&field.value),
                    })
                    .collect(),
            ),
            Self::Arrow {
                params,
                return_type,
            } => Self::Arrow {
                params: params.iter().map(&mut map).collect(),
                return_type: Box::new(map(return_type)),
            },
            Self::Union(items) => Self::Union(items.iter().map(&mut map).collect()),
            Self::Int
            | Self::IntLiteral(_)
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
            | Self::Named(_) => self.clone(),
        }
    }
}
