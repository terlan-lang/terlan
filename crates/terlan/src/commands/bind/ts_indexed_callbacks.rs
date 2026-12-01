//! Plans calls whose signature projects fields from a TypeScript type argument.

use super::*;

pub(super) fn map(
    alias: &TsTypeAliasDeclaration,
    module: &str,
    declarations: &BTreeMap<String, &TsDeclaration>,
) -> Option<DomMethodPlan> {
    let TsTypeRef::Callback {
        params,
        return_type,
    } = &alias.ty
    else {
        return None;
    };
    let mut fields = Vec::new();
    let mut resolve = |ty: &TsTypeRef| {
        let field = resolve_indexed_field(
            &alias.type_params,
            &alias.type_constraints,
            ty,
            declarations,
        )?;
        Some(push_field_projection(field, &mut fields))
    };
    let params = params
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            Some(TsParameterDeclaration {
                name: format!("argument_{}", index + 1),
                optional: false,
                rest: false,
                ty: rewrite_indexed_types(ty, &mut resolve)?,
            })
        })
        .collect::<Option<_>>()?;
    let return_type = rewrite_indexed_types(return_type, &mut resolve)?;
    if fields.is_empty() {
        return None;
    }
    let constraints = alias
        .type_constraints
        .iter()
        .map(|bound| {
            let Some(bound) = bound else {
                return Some(None);
            };
            mapped_record_bound(bound, declarations).map(Some)
        })
        .collect::<Option<Vec<_>>>()?;
    let signature = TsMethodDeclaration {
        name: "call_signature".into(),
        call_kind: TsCallKind::Call,
        explicit_this: false,
        const_type_params: Vec::new(),
        fixed_key: None,
        fixed_key_prefix: Vec::new(),
        partial: false,
        type_params: Vec::new(),
        type_constraints: Vec::new(),
        type_defaults: Vec::new(),
        doc: alias.doc.clone(),
        optional: false,
        params,
        return_type,
    };
    let receiver = variadic_calls::alias_receiver(module, &alias.type_params);
    let mut plan = map_method(&alias.name, &receiver, &signature, false, &mut Vec::new())?;
    plan.type_params
        .extend(fields.iter().map(|field| field.value.clone()));
    plan.type_constraints.resize(fields.len(), None);
    plan.type_params.extend(alias.type_params.iter().cloned());
    plan.type_constraints.extend(constraints);
    plan.raw_value_bounds
        .extend(fields.iter().map(|field| field.value.clone()));
    plan.field_projections = fields;
    Some(plan)
}
