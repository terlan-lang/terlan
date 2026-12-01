//! Maps proved TypeScript applications to generated method contracts.

use super::*;
use crate::commands::bind::ts_generated_artifact::sha256_hex;
use crate::support::js_binding_registry::MethodApplication;

pub(super) fn map_applications(
    declarations: &TsDeclarationFile,
    opaque_types: &BTreeSet<String>,
    witnesses: &mut BTreeSet<String>,
) -> (Vec<MethodApplication>, Vec<DomModulePlan>) {
    if declarations.method_applications.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let aliases: Vec<_> = declarations
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            TsDeclaration::TypeAlias(alias) if !alias.imported && alias.type_params.is_empty() => {
                Some(alias.as_ref())
            }
            _ => None,
        })
        .collect();
    let mut computed = ComputedTypes {
        occupied: declarations
            .declarations
            .iter()
            .filter_map(|declaration| match declaration {
                TsDeclaration::TypeAlias(alias) => Some(qualified_alias_source(alias)),
                _ => None,
            })
            .chain(opaque_types.iter().cloned())
            .collect(),
        generated: BTreeMap::new(),
    };
    let inputs: BTreeSet<_> = aliases
        .iter()
        .filter(|alias| record_variants::literal_tree(&alias.ty).is_some())
        .map(|alias| qualified_alias_source(alias))
        .collect();
    let record_types = aliases
        .iter()
        .filter(|alias| alias.ty.record_fields().is_some())
        .map(|alias| (qualified_alias_source(alias), &alias.ty))
        .collect::<BTreeMap<_, _>>();
    let applications = declarations
        .method_applications
        .iter()
        .filter_map(|application| {
            if !has_opaque_generic_result(&application.query.method, opaque_types) {
                return None;
            }
            match application.argument {
                MethodApplicationArgument::Value if !inputs.contains(&application.input) => {
                    return None
                }
                MethodApplicationArgument::Value => {}
                MethodApplicationArgument::Type => {
                    let ty = record_types.get(&application.input)?;
                    if matches!(ty, TsTypeRef::ProjectedRecord(_)) {
                        witnesses.insert(application.input.clone());
                    } else if !inputs.contains(&application.input) {
                        // A transparent record alias could lose TypeScript key identity.
                        return None;
                    }
                }
            }
            let mut query = application.query.clone();
            for (ty, namespace) in [
                (&mut query.receiver, &application.receiver_namespace),
                (&mut query.method.return_type, &application.result_namespace),
            ] {
                name_computed_records(ty, namespace, &aliases, witnesses);
                computed.name(ty, namespace);
            }
            let (TsTypeRef::Named(owner) | TsTypeRef::Generic { name: owner, .. }) =
                &query.receiver
            else {
                return None;
            };
            Some(MethodApplication {
                operation: format!("{owner}.{}", query.method.name),
                receiver: map_ts_type_to_terlan(&query.receiver).terlan_type?,
                input: application.input.clone(),
                output: map_ts_type_to_terlan(&query.method.return_type).terlan_type?,
            })
        })
        .collect::<BTreeSet<_>>();
    (
        applications.into_iter().collect(),
        computed
            .generated
            .into_values()
            .map(|entry| entry.module)
            .collect(),
    )
}

struct ComputedTypes {
    occupied: BTreeSet<String>,
    generated: BTreeMap<String, ComputedType>,
}

struct ComputedType {
    ty: TsTypeRef,
    module: DomModulePlan,
}

impl ComputedTypes {
    fn name(&mut self, ty: &mut TsTypeRef, namespace: &str) {
        if !matches!(ty, TsTypeRef::ProjectedRecord(_)) {
            ty.for_each_child_mut(|child| self.name(child, namespace));
            return;
        }
        let hash = sha256_hex(format!("{ty:?}").as_bytes());
        let mut name = format!("ComputedType{}", &hash[..16]);
        let namespace = binding_namespace(namespace);
        loop {
            let path = format!("{namespace}.{name}");
            if self
                .generated
                .get(&path)
                .is_some_and(|entry| entry.ty == *ty)
            {
                *ty = TsTypeRef::Named(path);
                return;
            }
            if self.occupied.insert(path.clone()) {
                let source_dir = namespace_to_source_dir(namespace);
                let module = DomModulePlan {
                    object_type: false,
                    constructible: false,
                    callback_mixin: false,
                    record_parameter: false,
                    record_variants: Vec::new(),
                    module_path: path.clone(),
                    source_interface: path.clone(),
                    doc: Some("Type computed from a checked TypeScript method application.".into()),
                    type_name: name.clone(),
                    type_params: Vec::new(),
                    type_constraints: Vec::new(),
                    host_parents: Vec::new(),
                    alias_target: None,
                    source_path: format!("{source_dir}/{name}.terl"),
                    interface_path: format!("{source_dir}/{name}.terli"),
                    summary_path: format!("std/summaries/{path}.typi"),
                    test_path: format!("{source_dir}/{name}Test.terl"),
                    members: Vec::new(),
                };
                self.generated.insert(
                    path.clone(),
                    ComputedType {
                        ty: ty.clone(),
                        module,
                    },
                );
                *ty = TsTypeRef::Named(path);
                return;
            }
            name.push('_');
        }
    }
}
