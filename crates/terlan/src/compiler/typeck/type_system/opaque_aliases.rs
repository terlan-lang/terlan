//! Internal compatibility view of opaque alias bodies.

use super::{substitute_type_vars, MapFieldType, Type, TypeAlias};
use crate::terlan_syntax::SyntaxModuleOutput;
use std::collections::{HashMap, HashSet};

/// Representation evidence available before interfaces are linked. Only the
/// declaring module can supply an opaque body, even if an import shares its name.
#[derive(Default)]
pub(crate) struct LocalOpaqueAliases<'a> {
    owner: &'a str,
    aliases: HashMap<String, TypeAlias>,
}

impl<'a> LocalOpaqueAliases<'a> {
    pub(crate) fn new(module: &'a SyntaxModuleOutput) -> Self {
        let aliases = crate::terlan_typeck::collect_syntax_type_aliases(module)
            .into_iter()
            .filter(|(_, alias)| alias.is_opaque)
            .collect();
        Self {
            owner: &module.module_name,
            aliases,
        }
    }

    pub(crate) fn representation(&self, ty: &Type) -> Option<Type> {
        let Type::Named { name, args, module } = ty else {
            return None;
        };
        if module.as_deref().is_some_and(|owner| owner != self.owner)
            || self.aliases.get(name)?.params.len() != args.len()
        {
            return None;
        }
        Some(reveal_opaque_aliases(ty, &self.aliases, self.owner))
    }
}

/// Reveals opaque alias bodies for internal compatibility checks.
///
/// Inputs:
/// - `ty`: type tree that may reference opaque aliases.
/// - `aliases`: known type aliases.
///
/// Output:
/// - Type tree with directly referenced local opaque aliases substituted.
///
/// Transformation:
/// - Replaces matching opaque aliases with parameter-substituted bodies and
///   recursively processes composite type children.
pub(in super::super) fn reveal_opaque_aliases(
    ty: &Type,
    aliases: &HashMap<String, TypeAlias>,
    current_module: &str,
) -> Type {
    Projection::new(aliases, current_module, ProjectionDepth::Storage).project(ty)
}

#[derive(Clone, Copy)]
enum ProjectionDepth {
    Declared,
    Storage,
}

struct Projection<'a> {
    aliases: &'a HashMap<String, TypeAlias>,
    module: &'a str,
    depth: ProjectionDepth,
    active: HashSet<String>,
}

impl<'a> Projection<'a> {
    fn new(
        aliases: &'a HashMap<String, TypeAlias>,
        module: &'a str,
        depth: ProjectionDepth,
    ) -> Self {
        Self {
            aliases,
            module,
            depth,
            active: HashSet::new(),
        }
    }

    fn project(&mut self, ty: &Type) -> Type {
        match ty {
            Type::Named { module, name, args }
                if module.as_deref().is_none_or(|owner| owner == self.module) =>
            {
                if let Some(alias) = self.aliases.get(name) {
                    if alias.is_opaque
                        && alias.params.len() == args.len()
                        && !self.active.contains(name)
                    {
                        // A representation may itself contain opaque values. Stop at
                        // the declared body when checking the owner's public result.
                        let args = match self.depth {
                            ProjectionDepth::Declared => args.clone(),
                            ProjectionDepth::Storage => {
                                args.iter().map(|arg| self.project(arg)).collect()
                            }
                        };
                        let mapping = alias.params.iter().cloned().zip(args).collect();
                        let body = substitute_type_vars(&alias.body, &mapping);
                        if matches!(self.depth, ProjectionDepth::Declared) {
                            return body;
                        }
                        self.active.insert(name.clone());
                        let revealed = self.project(&body);
                        self.active.remove(name);
                        return revealed;
                    }
                }
                Type::Named {
                    module: module.clone(),
                    name: name.clone(),
                    args: args.iter().map(|arg| self.project(arg)).collect(),
                }
            }
            Type::Named { module, name, args } => Type::Named {
                module: module.clone(),
                name: name.clone(),
                args: args.iter().map(|arg| self.project(arg)).collect(),
            },
            Type::Apply { constructor, args } => Type::Apply {
                constructor: *constructor,
                args: args.iter().map(|arg| self.project(arg)).collect(),
            },
            Type::Existential { params, body } => Type::Existential {
                params: params.clone(),
                body: Box::new(self.project(body)),
            },
            Type::List(inner) => Type::List(Box::new(self.project(inner))),
            Type::Tuple(items) => {
                Type::Tuple(items.iter().map(|item| self.project(item)).collect())
            }
            Type::Union(items) => {
                Type::Union(items.iter().map(|item| self.project(item)).collect())
            }
            Type::Map(fields) => Type::Map(
                fields
                    .iter()
                    .map(|field| MapFieldType {
                        key: field.key.clone(),
                        value: self.project(&field.value),
                        required: field.required,
                        readonly: field.readonly,
                    })
                    .collect(),
            ),
            Type::Function { params, ret } => Type::Function {
                params: params.iter().map(|param| self.project(param)).collect(),
                ret: Box::new(self.project(ret)),
            },
            Type::Callable {
                params,
                ret,
                effects,
            } => crate::terlan_typeck::types::callable_type(
                params.iter().map(|param| self.project(param)).collect(),
                self.project(ret),
                self.project(effects),
            ),
            Type::Array { size, elem } => Type::Array {
                size: *size,
                elem: Box::new(self.project(elem)),
            },
            other => other.clone(),
        }
    }
}

/// The owner may cross a representation boundary in either direction.
/// Revealing both sides together would let different nominal arguments
/// unify through a common representation, including inside containers.
pub(in super::super) fn unify_representation_return(
    expected: &Type,
    actual: &Type,
    aliases: &HashMap<String, TypeAlias>,
    module: &str,
    imported: &HashMap<String, super::QualifiedTypeName>,
    subst: &mut HashMap<super::TypeVarId, Type>,
) -> bool {
    let expected = super::apply_subst(expected, subst);
    let actual = super::apply_subst(actual, subst);
    // A public signature may qualify a provider type while the
    // representation spells it locally or through a transparent alias.
    let normalize = |ty: &Type| {
        let qualified = super::qualify_type_names(ty, imported);
        super::expand_resolved_aliases(&qualified, aliases)
    };
    for depth in [ProjectionDepth::Declared, ProjectionDepth::Storage] {
        let mut projection = Projection::new(aliases, module, depth);
        let revealed = projection.project(&actual);
        if revealed != actual
            && super::unify_return_type(&normalize(&expected), &normalize(&revealed), subst).is_ok()
        {
            return true;
        }
        let revealed = projection.project(&expected);
        if revealed != expected
            && super::unify_return_type(&normalize(&revealed), &normalize(&actual), subst).is_ok()
        {
            return true;
        }
    }
    false
}
