//! Singleton aliases match using the scrutinee's physical representation.

use super::super::NativeIrResult;
use super::{
    bool_and, bool_or, encode_managed_variant_is_operation, equality, option_constructor_plan,
    option_element_type, project, Arc, CoreType, NativeConstructorLayouts, NativeExpr, NativeType,
    PatternPlan,
};

pub(super) fn atom_plan(
    atom: &str,
    value: NativeExpr,
    value_type: NativeType,
    core_type: Option<&CoreType>,
    constructors: &NativeConstructorLayouts,
    depth: usize,
) -> NativeIrResult<PatternPlan> {
    if let (NativeType::ManagedRef(semantic), Some(union)) = (value_type, core_type) {
        if super::super::union_values::is_boxed(union) {
            // Boxed unions group singleton atoms into one physical Atom payload.
            // Its layout discriminant selects the payload kind, not the atom.
            let Some((_, layout)) = super::super::union_values::layouts(union)?
                .into_iter()
                .find(|(kind, _)| *kind == NativeType::Atom)
            else {
                return Ok(PatternPlan {
                    predicate: NativeExpr::Bool(false),
                    bindings: vec![],
                });
            };
            let discriminant = layout.discriminant().ok_or_else(|| {
                "error[native_ir.atom_layout]: boxed atom has no discriminant".to_string()
            })?;
            let selected = NativeExpr::ManagedOperation {
                encoded: Arc::from(encode_managed_variant_is_operation(semantic, discriminant)),
                args: vec![value.clone()],
            };
            let payload = project(value, semantic, 0, NativeType::Atom)?;
            return Ok(PatternPlan {
                predicate: bool_and(
                    selected,
                    equality(
                        payload,
                        NativeExpr::AtomLiteral(Arc::from(atom)),
                        NativeType::Atom,
                    )
                    .predicate,
                ),
                bindings: vec![],
            });
        }
    }
    if atom == "none" {
        if let Some(element) = option_element_type(core_type) {
            return option_constructor_plan(
                "None",
                &[],
                value,
                value_type,
                element,
                constructors,
                depth,
            )
            .map_err(Into::into);
        }
    }
    let immediate = equality(
        value.clone(),
        NativeExpr::AtomLiteral(Arc::from(atom)),
        NativeType::Atom,
    );
    if let (NativeType::ManagedRef(semantic), Some(CoreType::Union(variants))) =
        (value_type, core_type)
    {
        if let Some(discriminant) = variants
            .iter()
            .position(|variant| matches!(variant, CoreType::AtomLiteral(name) if name == atom))
            .and_then(|index| u32::try_from(index).ok())
        {
            return Ok(PatternPlan {
                predicate: bool_or(
                    immediate.predicate,
                    NativeExpr::ManagedOperation {
                        encoded: Arc::from(encode_managed_variant_is_operation(
                            semantic,
                            discriminant,
                        )),
                        args: vec![value],
                    },
                ),
                bindings: vec![],
            });
        }
    }
    if let NativeType::ManagedRef(semantic) = value_type {
        let discriminant = constructors.values().find_map(|layout| {
            if layout.result != value_type || !layout.parameters.is_empty() {
                return None;
            }
            let variant = layout.descriptor.variant_name()?;
            if crate::terlan_syntax::type_name_to_atom_payload(variant) != atom {
                return None;
            }
            layout.descriptor.discriminant()
        });
        if let Some(discriminant) = discriminant {
            return Ok(PatternPlan {
                predicate: NativeExpr::ManagedOperation {
                    encoded: Arc::from(encode_managed_variant_is_operation(semantic, discriminant)),
                    args: vec![value],
                },
                bindings: vec![],
            });
        }
    }
    Ok(immediate)
}
