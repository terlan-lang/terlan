//! Keeps explicit JavaScript callback receivers in the generated host type.

use super::graph_types::{join, transform_member};
use super::{TsDeclaration, TsInterfaceAlias, TsInterfaceDeclaration, TsParseError, TsTypeRef};
use crate::commands::bind::ts_dom_module_mapping::terlan_type_name;
use crate::commands::bind::ts_type_mapping::TsPrimitiveType;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn project(declarations: &mut Vec<TsDeclaration>, root: &str) {
    let namespace = join(root, "callbacks");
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
        callbacks: BTreeMap::new(),
    };
    for declaration in declarations.iter_mut() {
        match declaration {
            TsDeclaration::Interface(value) => {
                for member in &mut value.members {
                    transform_member(member, &value.type_params, |_, ty| projector.visit(ty));
                }
                if let Some(TsInterfaceAlias::Callable {
                    optional_callback: Some(callback),
                    ..
                }) = &mut value.alias
                {
                    projector.visit(callback);
                }
            }
            TsDeclaration::TypeAlias(value) => {
                projector.visit(&mut value.ty);
                for field in value
                    .record_fields
                    .iter_mut()
                    .chain(&mut value.record_getters)
                {
                    projector.visit(&mut field.ty);
                }
                for method in value
                    .indexed_methods
                    .iter_mut()
                    .chain(value.method_query.iter_mut().map(|query| &mut query.method))
                {
                    for parameter in &mut method.params {
                        projector.visit(&mut parameter.ty);
                    }
                    projector.visit(&mut method.return_type);
                }
            }
            TsDeclaration::Unsupported(_) => {}
        }
    }
    declarations.extend(
        projector
            .callbacks
            .into_values()
            .map(|interface| TsDeclaration::Interface(Box::new(interface))),
    );
}

struct Projector {
    namespace: String,
    occupied: BTreeSet<String>,
    callbacks: BTreeMap<(usize, bool, bool), TsInterfaceDeclaration>,
}

impl Projector {
    fn visit(&mut self, ty: &mut TsTypeRef) {
        ty.for_each_child_mut(|child| self.visit(child));
        let TsTypeRef::ReceiverCallback {
            receiver,
            params,
            rest,
            return_type,
        } = ty
        else {
            return;
        };
        if rest.is_none() && receiver.as_ref() == &TsTypeRef::Primitive(TsPrimitiveType::Void) {
            *ty = TsTypeRef::Callback {
                params: std::mem::take(params),
                return_type: return_type.clone(),
            };
            return;
        }
        let returns_void = return_type.as_ref() == &TsTypeRef::Primitive(TsPrimitiveType::Void);
        let Some(args) = host_type_arguments(receiver, params, rest.as_deref(), return_type) else {
            return;
        };
        let variadic = rest.is_some();
        let arity = params.len() + usize::from(variadic);
        let callback = self
            .callbacks
            .entry((arity, returns_void, variadic))
            .or_insert_with(|| {
                let prefix = if returns_void {
                    "ReceiverProcedure"
                } else {
                    "ReceiverFunction"
                };
                let base = if variadic {
                    format!("{prefix}WithArguments")
                } else {
                    format!("{prefix}{arity}")
                };
                let name = std::iter::once(base.clone())
                    .chain((2..).map(|index| format!("{base}_{index}")))
                    .find(|name| {
                        !self.occupied.contains(name)
                            && !self.occupied.contains(&format!("{name}Test"))
                    })
                    .expect("receiver function modules have unbounded suffixes");
                self.occupied.insert(name.clone());
                self.occupied.insert(format!("{name}Test"));
                let mut type_params = vec!["Receiver".into()];
                type_params.extend((1..=arity).map(|index| format!("Argument{index}")));
                if !returns_void {
                    type_params.push("Result".into());
                }
                TsInterfaceDeclaration {
                    parents: Vec::new(),
                    plain_record: false,
                    implicit_index_signatures: false,
                    structural_record: false,
                    partial_projection: None,
                    constructor_object_bounds: Vec::new(),
                    type_constraints: Vec::new(),
                    raw_record_constructor: false,
                    alias: Some(TsInterfaceAlias::ReceiverFunction {
                        arity,
                        returns_void,
                        variadic,
                        fallback: TsParseError {
                            reason: "ts_bindgen.unsupported_callback_parameters",
                            message: "explicit receivers require declaration graph resolution"
                                .into(),
                        },
                    }),
                    namespace: self.namespace.clone(),
                    name,
                    doc: None,
                    type_defaults: vec![None; type_params.len()],
                    type_params,
                    members: Vec::new(),
                }
            });
        *ty = TsTypeRef::Generic {
            name: join(&callback.namespace, &callback.name),
            args,
        };
    }
}

pub(super) fn host_type_arguments(
    receiver: &TsTypeRef,
    params: &[TsTypeRef],
    rest: Option<&TsTypeRef>,
    return_type: &TsTypeRef,
) -> Option<Vec<TsTypeRef>> {
    let mut args = std::iter::once(receiver)
        .chain(params)
        .map(host_value)
        .collect::<Option<Vec<_>>>()?;
    if let Some(rest) = rest {
        let TsTypeRef::Array(item) = rest else {
            return None;
        };
        args.push(host_value(item)?);
    }
    if *return_type != TsTypeRef::Primitive(TsPrimitiveType::Void) {
        args.push(host_value(return_type)?);
    }
    Some(args)
}

fn host_value(ty: &TsTypeRef) -> Option<TsTypeRef> {
    use TsTypeRef::*;
    Some(match ty {
        Unknown | Any => Named("std.js.Unknown".into()),
        Null => Named("std.js.Null".into()),
        Undefined => Named("std.js.Undefined".into()),
        Object => Named("std.js.Object".into()),
        Primitive(TsPrimitiveType::Void) => return None,
        Never
        | Primitive(_)
        | Named(_)
        | BrandedPrimitive { .. }
        | StringLiteral(_)
        | NumberLiteral(_)
        | BooleanLiteral(_) => ty.clone(),
        Union(values) => Union(values.iter().map(host_value).collect::<Option<_>>()?),
        Generic { name, args } => Generic {
            name: name.clone(),
            args: args.iter().map(host_value).collect::<Option<_>>()?,
        },
        Array(value) => Array(Box::new(host_value(value)?)),
        ReadonlyArray(value) => Generic {
            name: "std.js.ReadonlyArray".into(),
            args: vec![host_value(value)?],
        },
        Callback {
            params,
            return_type,
        }
        | MethodCallback {
            params,
            return_type,
        } => Callback {
            params: params.iter().map(host_value).collect::<Option<_>>()?,
            return_type: Box::new(host_value(return_type)?),
        },
        _ => return None,
    })
}
