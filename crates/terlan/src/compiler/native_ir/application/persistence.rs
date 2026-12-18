//! Attach checked, closed state evidence to supervised persistence operations.
//! Never reconstruct type arguments from values, which can be empty or erased.
use super::super::expression::{managed_semantic_contract, normalize_recursive_managed_type};
use crate::terlan_typeck::{
    visit_core_expr_mut, CoreExpr, CoreIntrinsicCall, CoreIntrinsicId, CoreModule,
    CoreTupleTypeElem, CoreType,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

const MODULE: &str = "std.vm.Supervisor";

/// Run after generic specialization and concrete record layout retention.
pub(super) fn seal(cores: &mut [CoreModule]) -> Result<(), String> {
    if !cores.iter().any(|core| core.module == MODULE) {
        return Ok(());
    }
    let mut layouts = HashMap::new();
    for core in cores.iter() {
        for decl in &core.types {
            if let Some(ty @ CoreType::Struct { .. }) = &decl.core_body {
                layouts.insert(managed_semantic_contract(ty), ty.clone());
            }
        }
    }
    let mut status = Ok(());
    for core in cores {
        for function in &mut core.functions {
            for clause in &mut function.clauses {
                if let Some(expr) = &mut clause.body.core_expr {
                    visit_core_expr_mut(expr, &mut |expr| {
                        if let CoreExpr::Intrinsic(call) = expr {
                            if status.is_ok() {
                                status = attach(call, &layouts);
                            }
                        }
                    });
                }
            }
        }
    }
    status
}

fn attach(call: &mut CoreIntrinsicCall, layouts: &HashMap<String, CoreType>) -> Result<(), String> {
    let CoreIntrinsicId::NativeOperation {
        operation,
        parameter_types,
    } = &mut call.id
    else {
        return Ok(());
    };
    let (position, expected) = match operation.as_str() {
        "std.vm.supervisor.persistence" => (1, "std.vm.Supervisor.PersistentSchema"),
        "std.vm.supervisor.typed_checkpoint" | "std.vm.supervisor.typed_restore" => {
            (0, "std.vm.Supervisor.Persistence")
        }
        _ => return Ok(()),
    };
    let Some(CoreType::Apply { constructor, args }) = parameter_types.get(position) else {
        return Err(format!("error[native_ir.persistence_binding]: {operation} requires {expected}[State], found {parameter_types:?}"));
    };
    let [state] = args.as_slice() else {
        return Err("error[native_ir.persistence_binding]: missing concrete state".into());
    };
    if constructor != expected {
        return Err(format!(
            "error[native_ir.persistence_binding]: expected {expected}, got {constructor}"
        ));
    }
    if operation == "std.vm.supervisor.typed_checkpoint"
        && parameter_types.get(2).map(managed_semantic_contract)
            != Some(managed_semantic_contract(state))
    {
        return Err(
            "error[native_ir.persistence_binding]: checkpoint argument differs from binding".into(),
        );
    }
    let digest = fingerprint(state, layouts)?;
    call.args.push(CoreExpr::Binary(format!("{digest:?}")));
    parameter_types.push(CoreType::String);
    Ok(())
}

/// Include every reachable nominal layout once, independent of module order.
/// The semantic root differentiates same-shaped types and empty containers.
fn fingerprint(state: &CoreType, layouts: &HashMap<String, CoreType>) -> Result<String, String> {
    let root = normalize_recursive_managed_type(state);
    let mut reachable = BTreeMap::new();
    let mut pending = vec![state];
    while let Some(ty) = pending.pop() {
        if matches!(
            ty,
            CoreType::Named(_) | CoreType::Apply { .. } | CoreType::Struct { .. }
        ) {
            let key = managed_semantic_contract(ty);
            if let Some(layout) = layouts.get(&key) {
                if reachable.insert(key, layout).is_none() {
                    pending.push(layout);
                }
            }
        }
        match ty {
            CoreType::Apply { args, .. } | CoreType::Union(args) => pending.extend(args),
            CoreType::List(element) => pending.push(element.as_ref()),
            CoreType::Tuple(items) => {
                for item in items {
                    let (CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. }) = item;
                    pending.push(ty);
                }
            }
            CoreType::Struct { fields, .. } => {
                for field in fields.iter() {
                    if field.name.starts_with("$native_") {
                        return Err(
                            "error[native_ir.persistence_binding]: native resource in state".into(),
                        );
                    }
                    pending.push(&field.ty);
                }
            }
            CoreType::Map(fields) => pending.extend(fields.iter().map(|f| &f.value)),
            CoreType::Arrow { .. } | CoreType::Deferred | CoreType::Dynamic | CoreType::Term => {
                return Err(
                    "error[native_ir.persistence_binding]: state must be closed data".into(),
                );
            }
            _ => {}
        }
    }
    let encoded = serde_json::to_vec(&("terlan.persistence.v1", root, reachable))
        .map_err(|err| format!("error[native_ir.persistence_binding]: {err}"))?;
    Ok(Sha256::digest(encoded)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terlan_typeck::CoreStructTypeField;

    #[test]
    fn type_identity_includes_reachable_fields_and_nominal_owner() {
        let state = CoreType::Named("app.Item".into());
        let container = CoreType::List(Box::new(state.clone()));
        let mut layouts = HashMap::new();
        let record = |ty| CoreType::Struct {
            name: "app.Item".into(),
            fields: std::sync::Arc::from([CoreStructTypeField {
                name: "id".into(),
                ty,
                is_private: false,
            }]),
        };
        layouts.insert(managed_semantic_contract(&state), record(CoreType::Int));
        let first = fingerprint(&container, &layouts).unwrap();
        layouts.insert("unrelated".into(), record(CoreType::Float));
        assert_eq!(first, fingerprint(&container, &layouts).unwrap());
        layouts.insert(managed_semantic_contract(&state), record(CoreType::String));
        assert_ne!(first, fingerprint(&container, &layouts).unwrap());
        let other = CoreType::List(Box::new(CoreType::Named("other.Item".into())));
        assert_ne!(first, fingerprint(&other, &layouts).unwrap());
        assert!(fingerprint(&CoreType::Dynamic, &layouts).is_err());
    }
}
