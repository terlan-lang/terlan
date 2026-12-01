//! Preserves TypeScript number and boolean singletons at the JavaScript boundary.

use super::graph_types::join;
use super::{
    TsDeclaration, TsInterfaceAlias, TsInterfaceMember, TsMethodDeclaration, TsPrimitiveLiteral,
    TsPrimitiveLiteralValue, TsTypeRef,
};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::{TsNumberLiteral, TsPrimitiveType};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(declarations: &mut [TsDeclaration], root: &str) -> Vec<TsPrimitiveLiteral> {
    let namespace = join(root, "literals");
    let occupied = declarations
        .iter()
        .filter_map(|declaration| {
            let (owner, name) = match declaration {
                TsDeclaration::Interface(value) => (&value.namespace, &value.name),
                TsDeclaration::TypeAlias(value) => (&value.namespace, &value.name),
                TsDeclaration::Unsupported(_) => return None,
            };
            (owner == &namespace).then(|| terlan_type_name(name))
        })
        .collect();
    let mut projector = Projector {
        namespace,
        occupied,
        literals: BTreeMap::new(),
    };
    for declaration in declarations {
        match declaration {
            TsDeclaration::Interface(interface) => {
                for member in &mut interface.members {
                    match member {
                        TsInterfaceMember::Property(property) => projector.value(&mut property.ty),
                        TsInterfaceMember::Method(method) => projector.signature(method),
                        TsInterfaceMember::Unsupported(_) => {}
                    }
                }
                if let Some(TsInterfaceAlias::Callable {
                    optional_callback: Some(callback),
                    ..
                }) = &mut interface.alias
                {
                    projector.value(callback);
                }
            }
            TsDeclaration::TypeAlias(alias) => {
                projector.value(&mut alias.ty);
                for field in alias
                    .record_fields
                    .iter_mut()
                    .chain(&mut alias.record_getters)
                {
                    projector.value(&mut field.ty);
                }
                for method in &mut alias.indexed_methods {
                    projector.signature(method);
                }
                if let Some(query) = &mut alias.method_query {
                    projector.signature(&mut query.method);
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    projector.literals.into_values().collect()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LiteralKey {
    Number(u64),
    Boolean(bool),
}

struct Projector {
    namespace: String,
    occupied: BTreeSet<String>,
    literals: BTreeMap<LiteralKey, TsPrimitiveLiteral>,
}

impl Projector {
    fn signature(&mut self, method: &mut TsMethodDeclaration) {
        for parameter in &mut method.params {
            self.value(&mut parameter.ty);
        }
        self.value(&mut method.return_type);
    }

    fn value(&mut self, ty: &mut TsTypeRef) {
        match ty {
            TsTypeRef::NumberLiteral(number) => {
                if let Some(literal) = self.literal(number) {
                    *ty = TsTypeRef::BrandedPrimitive {
                        name: join(&literal.namespace, &literal.name),
                        primitive: TsPrimitiveType::Number,
                    };
                }
            }
            TsTypeRef::BooleanLiteral(value) => {
                let literal = self.intern(
                    LiteralKey::Boolean(*value),
                    if *value {
                        "BooleanTrue".into()
                    } else {
                        "BooleanFalse".into()
                    },
                    TsPrimitiveLiteralValue::Boolean(*value),
                );
                *ty = TsTypeRef::BrandedPrimitive {
                    name: join(&literal.namespace, &literal.name),
                    primitive: TsPrimitiveType::Boolean,
                };
            }
            TsTypeRef::Union(arms) => {
                let boolean = TsTypeRef::Primitive(TsPrimitiveType::Boolean);
                if arms.contains(&boolean)
                    || (arms.contains(&TsTypeRef::BooleanLiteral(false))
                        && arms.contains(&TsTypeRef::BooleanLiteral(true)))
                {
                    arms.retain(|arm| !matches!(arm, TsTypeRef::BooleanLiteral(_)));
                    if !arms.contains(&boolean) {
                        arms.push(boolean);
                    }
                    if arms.len() == 1 {
                        *ty = arms.pop().expect("one union arm");
                        return;
                    }
                }
                arms.iter_mut().for_each(|arm| self.value(arm));
            }
            TsTypeRef::Array(_)
            | TsTypeRef::ReadonlyArray(_)
            | TsTypeRef::Generic { .. }
            | TsTypeRef::Callback { .. }
            | TsTypeRef::MethodCallback { .. } => ty.for_each_child_mut(|child| self.value(child)),
            // Record and tuple constructors use their literal trees directly.
            // Unresolved type operators still need to see their original operands.
            _ => {}
        }
    }

    fn literal(&mut self, literal: &TsNumberLiteral) -> Option<&TsPrimitiveLiteral> {
        let number = literal.json_number()?;
        let base = match number.as_i64() {
            Some(integer) if integer < 0 => format!("NumberMinus{}", integer.unsigned_abs()),
            Some(integer) => format!("Number{integer}"),
            None => format!("NumberBits{:016X}", literal.bits()),
        };
        Some(self.intern(
            LiteralKey::Number(literal.bits()),
            base,
            TsPrimitiveLiteralValue::Number(number),
        ))
    }

    fn intern(
        &mut self,
        key: LiteralKey,
        base: String,
        value: TsPrimitiveLiteralValue,
    ) -> &TsPrimitiveLiteral {
        self.literals.entry(key).or_insert_with(|| {
            let name = std::iter::once(base.clone())
                .chain((2..).map(|index| format!("{base}_{index}")))
                .find(|name| {
                    !self.occupied.contains(name) && !self.occupied.contains(&format!("{name}Test"))
                })
                .expect("primitive literal modules have unbounded suffixes");
            self.occupied.insert(name.clone());
            self.occupied.insert(format!("{name}Test"));
            TsPrimitiveLiteral {
                namespace: self.namespace.clone(),
                name,
                value,
            }
        })
    }
}
