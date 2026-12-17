use super::*;
fn remote(id: u64) -> Term {
    Term::Handle { id, generation: 1 }
}
fn request(operation: &str, args: Vec<ReplValue>) -> PureNativeCapabilityRequest {
    PureNativeCapabilityRequest {
        capability: "package-native".into(),
        operation: format!("std.db.postgres.{operation}"),
        arguments: vec![],
        package_arguments: Some(args),
        result_type: crate::runtime::native_image::TvmBoundaryType::Unit,
    }
}
#[test]
fn reclamation_preserves_other_owners_and_releases_only_unreachable_rows_and_json() {
    let mut adapter = Adapter::default();
    let mut json_store = ResourceStore::default();
    let pool = adapter.insert(7, Kind::Pool, remote(100)).unwrap();
    let connection = adapter.insert(7, Kind::Connection, remote(101)).unwrap();
    let retained = adapter.insert(7, Kind::Row, remote(102)).unwrap();
    let expired = adapter.insert(7, Kind::Row, remote(103)).unwrap();
    let foreign = adapter.insert(8, Kind::Row, remote(104)).unwrap();
    let mut insert = |owner| {
        json_store
            .insert_for_owner(owner, ResourceValue::Json(json::null()))
            .unwrap()
    };
    let keep = insert(7);
    let drop_json = insert(7);
    let foreign_json = insert(8);
    let mut read = adapter
        .prepare(
            7,
            &request(
                "query_one",
                vec![
                    pool.clone(),
                    ReplValue::String("SELECT 1".into()),
                    ReplValue::List(vec![]),
                ],
            ),
            &json_store,
        )
        .unwrap()
        .unwrap();
    let row = source_handle(7, &retained, Kind::Row.name()).unwrap();
    adapter.reclaim(7, &[keep.id, row.id].into(), &mut json_store, &mut read);
    assert_eq!(read.arguments.last(), Some(&Term::List(vec![remote(103)])));
    assert!(adapter.remote(7, &pool, &[Kind::Pool]).is_ok());
    assert!(adapter.remote(7, &connection, &[Kind::Connection]).is_ok());
    assert!(adapter.remote(7, &retained, &[Kind::Row]).is_ok());
    assert!(adapter.remote(7, &expired, &[Kind::Row]).is_err());
    assert!(adapter.remote(8, &foreign, &[Kind::Row]).is_ok());
    assert!(json_store.json(keep).is_ok());
    assert!(json_store.json(drop_json).is_err());
    assert!(json_store.json(foreign_json).is_ok());
}

#[test]
fn database_handles_reject_foreign_owner_wrong_kind_stale_and_closed_actor() {
    let mut adapter = Adapter::default();
    let pool = adapter.insert(7, Kind::Pool, remote(1)).unwrap();
    assert!(adapter.remote(8, &pool, &[Kind::Pool]).is_err());
    assert!(adapter.remote(7, &pool, &[Kind::Row]).is_err());
    let mut forged = pool.clone();
    if let ReplValue::Record { fields, .. } = &mut forged {
        fields
            .iter_mut()
            .find(|(field, _)| field == "$native_generation")
            .unwrap()
            .1 = ReplValue::Int(2);
    }
    assert!(adapter.remote(7, &forged, &[Kind::Pool]).is_err());
    adapter.close_owner(7);
    let fresh = adapter.insert(7, Kind::Pool, remote(1)).unwrap();
    assert_ne!(pool, fresh);
    assert!(adapter.remote(7, &pool, &[Kind::Pool]).is_err());
    assert_eq!(adapter.remote(7, &fresh, &[Kind::Pool]).unwrap(), remote(1));
}
#[test]
fn batches_preserve_transaction_targets_and_reject_foreign_owners() {
    let mut adapter = Adapter::default();
    let connection = adapter.insert(7, Kind::Connection, remote(2)).unwrap();
    let row = adapter.insert(7, Kind::Row, remote(3)).unwrap();
    let store = ResourceStore::default();
    let sql = ReplValue::String("SELECT ';'; SELECT 2;".into());
    let batch = request("batch_execute", vec![connection.clone(), sql.clone()]);
    assert!(adapter.prepare(8, &batch, &store).is_err());
    assert!(adapter
        .prepare(7, &request("batch_execute", vec![row, sql.clone()]), &store)
        .is_err());
    let pending = adapter.prepare(7, &batch, &store).unwrap().unwrap();
    assert_eq!(pending.operation, "runtime.postgres.batch_execute");
    assert_eq!(
        pending.arguments,
        vec![remote(2), Term::Text("SELECT ';'; SELECT 2;".into())]
    );
    assert!(matches!(pending.projection, Projection::Unit));
    adapter
        .prepare(7, &request("rollback", vec![connection]), &store)
        .unwrap();
    assert!(adapter.prepare(7, &batch, &store).is_err());
}

#[test]
fn transaction_handle_is_revoked_before_terminal_submission() {
    let mut adapter = Adapter::default();
    let connection = adapter.insert(7, Kind::Connection, remote(2)).unwrap();
    let store = ResourceStore::default();
    let pending = adapter
        .prepare(7, &request("commit", vec![connection.clone()]), &store)
        .unwrap()
        .unwrap();
    assert_eq!(pending.operation, "runtime.postgres.commit");
    assert!(adapter
        .prepare(7, &request("rollback", vec![connection]), &store)
        .is_err());
}

#[test]
fn malformed_database_calls_cannot_revoke_a_valid_transaction() {
    let mut adapter = Adapter::default();
    let connection = adapter.insert(7, Kind::Connection, remote(2)).unwrap();
    let store = ResourceStore::default();
    for operation in ["commit", "rollback", "begin", "transaction", "unknown"] {
        for args in [vec![], vec![connection.clone(), ReplValue::Unit]] {
            assert!(adapter
                .prepare(7, &request(operation, args), &store)
                .err()
                .expect("malformed call must fail before resource access")
                .contains("postgres.arguments"));
            assert_eq!(
                adapter.remote(7, &connection, &[Kind::Connection]).unwrap(),
                remote(2)
            );
        }
    }
    assert_eq!(
        crate::std_native_packages::postgres::operation_arity("std.db.postgres.transaction"),
        None
    );
    assert_eq!(
        crate::std_native_packages::postgres::operation_arity("app.postgres.commit"),
        None
    );
}
#[test]
fn json_crosses_process_boundary_as_text_and_retains_owner_on_return() {
    let mut adapter = Adapter::default();
    let pool = adapter.insert(7, Kind::Pool, remote(1)).unwrap();
    let mut store = ResourceStore::default();
    let value = json::parse("{\"answer\":42}").unwrap();
    let handle = store
        .insert_for_owner(7, ResourceValue::Json(value.clone()))
        .unwrap();
    let param = native_handle_value(7, handle, "std.data.Json.Json").unwrap();
    let pending = adapter
        .prepare(
            7,
            &request(
                "query",
                vec![
                    pool,
                    ReplValue::String("SELECT $1::jsonb".into()),
                    ReplValue::List(vec![param]),
                ],
            ),
            &store,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        pending.arguments[2],
        Term::List(vec![Term::Text("{\"answer\":42}".into())])
    );
    let result = adapter
        .complete(
            7,
            Projection::Json,
            Reply::Ok(Term::Text("{\"answer\":42}".into())),
            &mut store,
        )
        .unwrap();
    let ReplValue::Record { fields, .. } = result else {
        panic!("Ok record");
    };
    let handle = source_handle(7, &fields[0].1, "std.data.Json.Json").unwrap();
    assert_eq!(store.json(handle).unwrap(), &value);
    assert!(store.validate_owner(handle, 8).is_err());
}
#[test]
fn projections_reject_malformed_rows_and_use_closed_error_atoms() {
    let mut adapter = Adapter::default();
    let mut store = ResourceStore::default();
    assert!(adapter
        .complete(
            7,
            Projection::OptionalRow,
            Reply::Ok(Term::List(vec![remote(1), remote(2)])),
            &mut store
        )
        .is_err());
    let none = adapter
        .complete(
            7,
            Projection::OptionalRow,
            Reply::Ok(Term::List(vec![])),
            &mut store,
        )
        .unwrap();
    assert_eq!(
        none,
        result_ok(ReplValue::Record {
            name: "None".into(),
            fields: vec![]
        })
    );
    let error = adapter
        .complete(
            7,
            Projection::Int,
            Reply::Error {
                code: "untrusted.dynamic.atom".into(),
                message: "diagnostic".into(),
                offset: 0,
            },
            &mut store,
        )
        .unwrap();
    assert_eq!(
        error,
        result_error("postgres.operation".into(), "diagnostic".into())
    );
}

#[test]
fn terminal_transaction_reply_preserves_unit_representation() {
    let mut adapter = Adapter::default();
    assert_eq!(
        adapter
            .complete(
                7,
                Projection::Unit,
                Reply::Ok(Term::Unit),
                &mut ResourceStore::default()
            )
            .unwrap(),
        result_ok(ReplValue::Unit)
    );
}

#[test]
fn connect_retires_unreachable_pool_and_row_but_keeps_open_transactions() {
    let mut adapter = Adapter::default();
    let mut store = ResourceStore::default();
    let old = adapter.insert(7, Kind::Pool, remote(100)).unwrap();
    let keep = adapter.insert(7, Kind::Pool, remote(101)).unwrap();
    let row = adapter.insert(7, Kind::Row, remote(102)).unwrap();
    let tx = adapter.insert(7, Kind::Connection, remote(103)).unwrap();
    let other = adapter.insert(8, Kind::Pool, remote(104)).unwrap();
    let config = ReplValue::Record {
        name: "Config".into(),
        fields: vec![(
            "url".into(),
            ReplValue::String("postgres://localhost/test".into()),
        )],
    };
    let mut connect = adapter
        .prepare(7, &request("connect", vec![config]), &store)
        .unwrap()
        .unwrap();
    let id = source_handle(7, &keep, Kind::Pool.name()).unwrap().id;
    adapter.reclaim(7, &[id].into(), &mut store, &mut connect);
    assert_eq!(
        connect.arguments.last(),
        Some(&Term::List(vec![remote(100), remote(102)]))
    );
    assert!(adapter.remote(7, &old, &[Kind::Pool]).is_err());
    assert!(adapter.remote(7, &row, &[Kind::Row]).is_err());
    assert!(adapter.remote(7, &keep, &[Kind::Pool]).is_ok());
    assert!(adapter.remote(7, &tx, &[Kind::Connection]).is_ok());
    assert!(adapter.remote(8, &other, &[Kind::Pool]).is_ok());
}

#[test]
fn typed_query_reuses_owned_resource_and_validates_kind_and_lifetime() {
    let mut adapter = Adapter::default();
    let store = ResourceStore::default();
    let connection = adapter.insert(7, Kind::Connection, remote(99)).unwrap();
    let row = adapter.insert(7, Kind::Row, remote(101)).unwrap();
    let mut call = request("typed_query", vec![connection.clone()]);
    call.arguments = vec![
        Term::Text("Item".into()),
        Term::Text("SELECT id FROM items WHERE id = $1".into()),
        Term::Text("select".into()),
        Term::Text("autocommit_allowed".into()),
        Term::Text("many_rows".into()),
        Term::List(vec![Term::Text("id".into())]),
        Term::Int(17),
    ];
    let projected = adapter.prepare(7, &call, &store).unwrap().unwrap();
    assert_eq!(projected.arguments[0], remote(99));
    assert_eq!(
        projected.arguments[2],
        Term::List(vec![Term::Text("17".into())])
    );
    assert!(adapter.prepare(8, &call, &store).is_err());
    call.package_arguments = Some(vec![row]);
    assert!(adapter.prepare(7, &call, &store).is_err());
    call.package_arguments = Some(vec![connection.clone()]);
    adapter
        .prepare(7, &request("rollback", vec![connection]), &store)
        .unwrap();
    assert!(adapter.prepare(7, &call, &store).is_err());
}
