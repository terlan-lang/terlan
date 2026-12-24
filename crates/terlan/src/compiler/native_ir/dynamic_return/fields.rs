//! Existential fields of fixed-layout source declarations.
use crate::terlan_typeck::{
    CoreExpr, CoreModule, CoreStructTypeField, CoreTupleTypeElem, CoreType,
};

const DYNAMIC_FIELD: &str = "$aot.dynamic_field";
const TERM_FIELD: &str = "$aot.term_field";

pub(in crate::compiler::native_ir) fn is_open_field(ty: &CoreType) -> bool {
    matches!(ty, CoreType::Named(name) if matches!(name.as_str(), DYNAMIC_FIELD | TERM_FIELD))
}

fn field_storage(ty: &CoreType) -> CoreType {
    match ty {
        CoreType::Dynamic => CoreType::Named(DYNAMIC_FIELD.into()),
        CoreType::Term => CoreType::Named(TERM_FIELD.into()),
        other => other.clone(),
    }
}

/// A fixed field can receive unrelated native values at different construction
/// sites. Keep its source domain distinct and require a checked box at each
/// write. Generic parameters and inferred expression types still specialize
/// from their producers. Only explicit, direct fields have this contract.
pub(in crate::compiler::native_ir) fn prepare_field_storage(cores: &mut [CoreModule]) {
    for declaration in cores.iter_mut().flat_map(|core| &mut core.types) {
        if !declaration.params.is_empty() || declaration.visibility.is_opaque() {
            continue;
        }
        match &mut declaration.core_body {
            Some(CoreType::Struct { fields, .. }) => {
                *fields = CoreStructTypeField::map_types(fields, field_storage);
            }
            Some(CoreType::Union(variants))
                if variants
                    .iter()
                    .all(super::super::structured_case::is_tagged_variant) =>
            {
                for variant in variants {
                    if let CoreType::Tuple(fields) = variant {
                        for field in fields.iter_mut().skip(1) {
                            let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) =
                                field;
                            *ty = field_storage(ty);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Makes field erasure explicit so the ordinary checked-cast lowerer owns it.
pub(in crate::compiler::native_ir) fn boxed_field(
    value: &CoreExpr,
    expected: &CoreType,
) -> Option<CoreExpr> {
    if !matches!(expected, CoreType::Named(name) if name == super::super::effect_values::ERASED_VALUE_TYPE)
        && !is_open_field(expected)
    {
        return None;
    }
    Some(CoreExpr::Cast {
        expr: Box::new(value.clone()),
        target_type: expected.clone(),
    })
}
