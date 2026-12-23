//! Stable Core type contracts used by semantic identities and compiler proofs.

use super::{CoreTupleTypeElem, CoreType};

fn separated<T>(out: &mut String, items: &[T], append: impl Fn(&T, &mut String)) {
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        append(item, out);
    }
}

impl CoreType {
    /// Write every nested type into the same buffer. Expanded record layouts
    /// can be many levels deep even for a short source signature.
    pub(crate) fn contract_text(&self) -> String {
        let mut out = String::new();
        self.append_contract(&mut out);
        out
    }

    fn append_contract(&self, out: &mut String) {
        match self {
            Self::Int => out.push_str("Int"),
            Self::IntLiteral(value) => {
                out.push_str("IntLiteral(");
                out.push_str(&value.to_string());
                out.push(')');
            }
            Self::Float => out.push_str("Float"),
            Self::Number => out.push_str("Number"),
            Self::String => out.push_str("String"),
            Self::Binary => out.push_str("Binary"),
            Self::Atom => out.push_str("Atom"),
            Self::Bool => out.push_str("Bool"),
            Self::Term => out.push_str("Term"),
            Self::Dynamic => out.push_str("Dynamic"),
            Self::Deferred => out.push_str("<deferred>"),
            Self::Never => out.push_str("Never"),
            Self::AtomLiteral(name) | Self::Named(name) => {
                out.push_str(if matches!(self, Self::Named(_)) {
                    "Named("
                } else {
                    "AtomLiteral("
                });
                out.push_str(name);
                out.push(')');
            }
            Self::ValuedUnion {
                owner,
                representation,
            } => {
                out.push_str("ValuedUnion(");
                out.push_str(owner);
                out.push(';');
                representation.append_contract(out);
                out.push(')');
            }
            Self::Apply { constructor, args } => {
                out.push_str("Apply(");
                out.push_str(constructor);
                out.push(';');
                separated(out, args, Self::append_contract);
                out.push(')');
            }
            Self::List(item) => {
                out.push_str("List(");
                item.append_contract(out);
                out.push(')');
            }
            Self::Tuple(items) => {
                out.push_str("Tuple(");
                separated(out, items, |item, out| match item {
                    CoreTupleTypeElem::Type(ty) => ty.append_contract(out),
                    CoreTupleTypeElem::Field { name, ty } => {
                        out.push_str("Field(");
                        out.push_str(name);
                        out.push(':');
                        ty.append_contract(out);
                        out.push(')');
                    }
                });
                out.push(')');
            }
            Self::Struct { name, fields } => {
                out.push_str("Struct(");
                out.push_str(name);
                out.push(';');
                separated(out, fields, |field, out| {
                    if field.is_private {
                        out.push('#');
                    }
                    out.push_str(&field.name);
                    out.push(':');
                    field.ty.append_contract(out);
                });
                out.push(')');
            }
            Self::Map(fields) => {
                out.push_str("Map(");
                separated(out, fields, |field, out| {
                    if field.readonly {
                        out.push_str("readonly ");
                    }
                    out.push_str(&field.key);
                    out.push_str(&field.operator);
                    field.value.append_contract(out);
                });
                out.push(')');
            }
            Self::Arrow {
                params,
                return_type,
            } => {
                out.push_str("Arrow(");
                separated(out, params, Self::append_contract);
                out.push(';');
                return_type.append_contract(out);
                out.push(')');
            }
            Self::Union(items) => {
                out.push_str("Union(");
                separated(out, items, Self::append_contract);
                out.push(')');
            }
        }
    }
}
