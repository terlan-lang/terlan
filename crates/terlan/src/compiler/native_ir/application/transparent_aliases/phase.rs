//! Alias visibility across native specialization and storage layout.
use super::{record_pattern_keys, Alias, AliasInventory, CoreModule, HashMap};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Initial,
    BeforeSpecialization,
    Generated,
    Storage,
}

impl Phase {
    pub(super) fn inventory(self, cores: &[CoreModule]) -> AliasInventory {
        let aliases = cores
            .iter()
            .flat_map(|core| {
                let imports = core
                    .imports
                    .iter()
                    .map(|import| import.module.clone())
                    .collect::<Vec<_>>();
                core.types.iter().filter_map(move |declaration| {
                    let canonical = format!("{}.{}", core.module, declaration.name);
                    let task = super::super::super::task_values::declaration_storage(
                        &canonical,
                        &declaration.params,
                    );
                    let body = task.as_ref().or(declaration.core_body.as_ref())?;
                    if (self != Self::Storage || declaration.params.is_empty())
                        && task.is_none()
                        && matches!(
                            declaration.visibility,
                            crate::terlan_typeck::CoreVisibility::Opaque
                        )
                    {
                        return None;
                    }
                    let body = super::super::super::effect_values::storage_type(&canonical, body);
                    Some((
                        canonical,
                        Alias {
                            module: core.module.clone(),
                            imports: imports.clone(),
                            params: declaration.parameter_names(),
                            record_pattern_keys: record_pattern_keys(
                                core,
                                &declaration.name,
                                &body,
                            ),
                            body,
                            recursive: false,
                            resolved: Default::default(),
                        },
                    ))
                })
            })
            .collect::<HashMap<_, _>>();
        AliasInventory::new(aliases)
    }
}
