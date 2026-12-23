//! Resolve only the equation needed for a decreasing integer measure.
//! The proof never rewrites declaration identities or reads physical layouts.

use super::super::{CoreFunction, CoreType, CoreTypeDecl, CoreVisibility};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct IntegerDomains<'a> {
    module: &'a str,
    local: BTreeMap<&'a str, Option<&'a CoreTypeDecl>>,
}

impl<'a> IntegerDomains<'a> {
    pub(super) fn new(module: &'a str, types: &'a [CoreTypeDecl]) -> Self {
        let mut local = BTreeMap::new();
        for decl in types {
            local
                .entry(decl.name.as_str())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(decl));
        }
        Self { module, local }
    }

    pub(super) fn is_integer_parameter(&self, caller: &CoreFunction, index: usize) -> bool {
        caller
            .params
            .get(index)
            .and_then(|param| param.core_ty.as_ref())
            .is_some_and(|ty| self.is_integer(ty, &caller.generic_params))
    }

    /// Follow the outer type through local transparent declarations. A bound
    /// variable returns to the argument's lexical scope. This permits nested
    /// uses of an identity alias while still stopping recursive definitions.
    fn is_integer(&self, ty: &CoreType, binders: &[String]) -> bool {
        let mut current = ty;
        let mut active = BTreeSet::new();
        let mut scopes: Vec<(&CoreTypeDecl, &[CoreType])> = Vec::new();
        loop {
            let (name, args) = match current {
                CoreType::Int | CoreType::IntLiteral(_) => return true,
                CoreType::Named(name) => (name.as_str(), &[][..]),
                CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
                _ => return false,
            };
            if let Some(&(decl, arguments)) = scopes.last() {
                if let Some(slot) = decl
                    .parameter_names()
                    .iter()
                    .position(|param| param == name)
                {
                    if !args.is_empty() {
                        return false;
                    }
                    current = &arguments[slot];
                    scopes.pop();
                    active.remove(decl.name.as_str());
                    continue;
                }
            } else if binders.iter().any(|binder| binder == name) {
                return false;
            }
            // Never use a suffix match for a missing provider.
            let local = name
                .strip_prefix(self.module)
                .and_then(|suffix| suffix.strip_prefix('.'))
                .unwrap_or(name);
            let Some(&Some(decl)) = self.local.get(local) else {
                return false;
            };
            let Some(body) = &decl.core_body else {
                return false;
            };
            if decl.visibility == CoreVisibility::Opaque
                || decl.params.len() != args.len()
                || !active.insert(decl.name.as_str())
            {
                return false;
            }
            scopes.push((decl, args));
            current = body;
        }
    }
}
