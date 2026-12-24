//! Preserve a record's type arguments before a list literal acquires its layout.
use super::super::generic_specialization::{contains_generic_parameter, unify};
use super::*;
use crate::terlan_typeck::CoreRecordExprField;

pub(super) fn specialize(
    name: &str,
    fields: &mut [CoreRecordExprField],
    variables: &HashMap<String, CoreType>,
    functions: &FunctionTypes,
    module: &str,
) -> Option<CoreType> {
    let (owner, local) = name.rsplit_once('.').unwrap_or((module, name));
    let Some(signature) = functions.get(&(owner.to_owned(), nominal_type_key(local), 0)) else {
        for field in fields {
            specialize_expr(&mut field.value, variables, functions, module);
        }
        return Some(CoreType::Named(name.to_owned()));
    };
    let params = &signature.generic_params;
    let mut inferred = Some(HashMap::new());
    for field in fields {
        let expected = named_field_type(&signature.result, &field.key);
        // An open field declaration must not replace a concrete list
        // witness with a type variable from the declaration's scope.
        if let Some(template) = expected.filter(|ty| contains_generic_parameter(ty, params)) {
            let actual = support::specialize_argument(
                &mut field.value,
                Some(template),
                variables,
                functions,
                module,
            );
            // Keep visiting siblings even if this field lacks evidence.
            inferred = inferred.and_then(|mut values| {
                unify(template, actual.as_ref()?, params, &mut values).ok()?;
                Some(values)
            });
        } else {
            if let Some(ty) = expected {
                specialize_expected_collection_new(&mut field.value, ty, functions, module);
                annotate_expected_structural_constructors(&mut field.value, ty);
            }
            specialize_expr(&mut field.value, variables, functions, module);
        }
    }
    if params.is_empty() {
        return Some(signature.result.clone());
    }
    // Missing or phantom arguments require the checked application from
    // monomorphization. A bare struct would permanently erase that identity.
    let values = inferred?;
    let mut args = params
        .iter()
        .map(|param| values.get(param).cloned())
        .collect::<Option<Vec<_>>>()?;
    if let CoreType::Struct { fields, .. } = &signature.result {
        super::super::dynamic_return::prepare_stored_arguments(
            fields.iter().map(|field| &field.ty),
            params,
            &mut args,
        );
    }
    Some(CoreType::Apply {
        constructor: format!("{owner}.{local}"),
        args,
    })
}
