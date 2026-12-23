//! Resolve declaration-site conformance names once per provider scope.
//! Reachability, overload selection and specialization must agree even when
//! the implementing module declares the trait itself.

use crate::terlan_typeck::{
    core_type_from_text, CoreModule, CoreTraitConformance, CoreTraitMethodIdentity, CoreType,
};
use std::collections::HashSet;

pub(super) struct Scope<'a> {
    module: &'a str,
    types: HashSet<&'a str>,
}

impl<'a> Scope<'a> {
    pub(super) fn new(core: &'a CoreModule) -> Self {
        Self {
            module: &core.module,
            types: core.types.iter().map(|ty| ty.name.as_str()).collect(),
        }
    }

    pub(super) fn qualify(&self, ty: &mut CoreType, binders: &[String]) {
        ty.visit_names_mut(&mut |name| {
            if !name.contains('.') && self.types.contains(name.as_str()) && !binders.contains(name)
            {
                *name = format!("{}.{name}", self.module);
            }
        });
    }

    pub(super) fn instance(&self, fact: &CoreTraitConformance) -> Option<CoreType> {
        let mut ty = core_type_from_text(&fact.trait_ref)?;
        let name = match &mut ty {
            CoreType::Apply { constructor, args } => {
                for arg in args {
                    self.qualify(arg, &fact.generic_params);
                }
                constructor
            }
            CoreType::Named(name) => name,
            _ => return None,
        };
        // A trait does not appear in the nominal type table. Imported
        // providers are already qualified by the checked interface.
        if !name.contains('.') {
            *name = crate::terlan_hir::public_type_path(self.module, name);
        }
        Some(ty)
    }

    pub(super) fn method_owner(
        &self,
        fact: &CoreTraitConformance,
    ) -> Option<(CoreTraitMethodIdentity, CoreType)> {
        let (trait_name, type_args) = match self.instance(fact)? {
            CoreType::Apply { constructor, args } => (constructor, args),
            CoreType::Named(name) => (name, Vec::new()),
            _ => return None,
        };
        let mut owner = core_type_from_text(&fact.for_type)?;
        self.qualify(&mut owner, &fact.generic_params);
        Some((
            CoreTraitMethodIdentity {
                receiver_domain: None,
                has_receiver: true,
                trait_name,
                type_args,
                method: String::new(),
            },
            owner,
        ))
    }
}

pub(super) fn declaration_site_method_name(internal_name: &str) -> String {
    let Some((source_name, overload_index)) = internal_name.rsplit_once("__terlan_overload_")
    else {
        return internal_name.to_string();
    };
    if overload_index
        .chars()
        .all(|character| character.is_ascii_digit())
    {
        source_name.to_string()
    } else {
        internal_name.to_string()
    }
}
