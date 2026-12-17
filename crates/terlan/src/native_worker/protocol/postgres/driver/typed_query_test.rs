use super::*;
use crate::runtime::vm::postgres::docker_fixture_test::DockerPostgres;

const TYPED: &str = "runtime.postgres.typed_query";
const OWNER: u64 = 7;

fn request(target: &Value, sql: &str, cardinality: &str, fields: &[&str]) -> Vec<Value> {
    vec![
        target.clone(),
        Value::Text(sql.into()),
        Value::List(vec![]),
        Value::Text("autocommit_allowed".into()),
        Value::Text(cardinality.into()),
        Value::Text("fixture.Item".into()),
        Value::List(
            fields
                .iter()
                .map(|name| Value::Text((*name).into()))
                .collect(),
        ),
    ]
}

#[test]
fn typed_targets_are_validated_before_postgres_io() {
    assert!(super::super::super::admits(TYPED));
    let mut driver = Driver::default();
    let pool = driver
        .execute(
            OWNER,
            "runtime.postgres.connect",
            &[Value::Text("postgres://localhost/test".into())],
        )
        .unwrap();
    let mut query = request(
        &pool,
        "SELECT id FROM items FOR UPDATE",
        "many_rows",
        &["id"],
    );
    query[3] = Value::Text("active_transaction_required".into());
    assert_eq!(
        driver.execute(OWNER, TYPED, &query).unwrap_err(),
        error(
            "postgres.transaction_required",
            "typed SQL requires an active transaction"
        )
    );
    query[3] = Value::Text("vm_managed_control".into());
    assert_eq!(
        driver.execute(OWNER, TYPED, &query).unwrap_err(),
        shape_error()
    );
    query[3] = Value::Text("autocommit_allowed".into());
    assert!(driver.execute(OWNER + 1, TYPED, &query).is_err());
    let Value::Handle(stale) = &mut query[0] else {
        panic!("missing handle")
    };
    stale.generation += 1;
    assert!(driver.execute(OWNER, TYPED, &query).is_err());
}

fn execute(driver: &mut Driver, target: &Value, sql: &str) {
    driver
        .execute(
            OWNER,
            "runtime.postgres.execute",
            &[target.clone(), Value::Text(sql.into()), Value::List(vec![])],
        )
        .unwrap();
}

#[test]
#[ignore = "requires a local Docker daemon"]
fn typed_rows_share_transaction_and_savepoint_with_driver_calls() {
    let postgres = DockerPostgres::start().unwrap();
    let mut driver = Driver::default();
    let url = Value::Text(postgres.url("terlan"));
    let pool = driver
        .execute(OWNER, "runtime.postgres.connect", &[url])
        .unwrap();
    execute(
        &mut driver,
        &pool,
        "CREATE TABLE items (id BIGINT PRIMARY KEY, label TEXT)",
    );
    let tx = driver
        .execute(OWNER, "runtime.postgres.begin", std::slice::from_ref(&pool))
        .unwrap();
    execute(&mut driver, &tx, "INSERT INTO items VALUES (1,NULL)");
    let select = "SELECT id,label FROM items ORDER BY id";
    let fields = ["id", "label"];
    let read = request(&pool, select, "many_rows", &fields);
    let mut locked = request(
        &tx,
        "SELECT id,label FROM items WHERE id=$1 FOR UPDATE",
        "optional_one",
        &fields,
    );
    locked[2] = Value::List(vec![Value::Text("1".into())]);
    locked[3] = Value::Text("active_transaction_required".into());
    let row = Value::Record {
        name: "Item".into(),
        fields: vec![("id".into(), Value::Int(1)), ("label".into(), none())],
    };
    assert_eq!(
        driver.execute(OWNER, TYPED, &locked).unwrap(),
        Value::Record {
            name: "Some".into(),
            fields: vec![("value".into(), row.clone())]
        }
    );
    assert_eq!(
        driver.execute(OWNER, TYPED, &read).unwrap(),
        Value::List(vec![])
    );
    execute(&mut driver, &tx, "SAVEPOINT step");
    let insert = request(
        &tx,
        "INSERT INTO items VALUES (2,'temporary')",
        "affected_rows",
        &[],
    );
    assert_eq!(
        driver.execute(OWNER, TYPED, &insert).unwrap(),
        Value::Int(1)
    );
    let both = request(&tx, select, "many_rows", &fields);
    assert!(
        matches!(driver.execute(OWNER,TYPED,&both).unwrap(),Value::List(rows) if rows.len()==2)
    );
    let invalid = request(&tx, select, "many_rows", &["missing"]);
    assert!(driver.execute(OWNER, TYPED, &invalid).is_err());
    execute(&mut driver, &tx, "ROLLBACK TO SAVEPOINT step");
    driver
        .execute(OWNER, "runtime.postgres.commit", &[tx])
        .unwrap();
    assert!(driver.execute(OWNER, TYPED, &locked).is_err());
    let committed = Value::List(vec![row]);
    assert_eq!(driver.execute(OWNER, TYPED, &read).unwrap(), committed);
    let tx = driver
        .execute(OWNER, "runtime.postgres.begin", &[pool])
        .unwrap();
    let mut insert = insert;
    insert[0] = tx.clone();
    assert_eq!(
        driver.execute(OWNER, TYPED, &insert).unwrap(),
        Value::Int(1)
    );
    driver
        .execute(OWNER, "runtime.postgres.rollback", &[tx])
        .unwrap();
    assert!(driver.execute(OWNER, TYPED, &insert).is_err());
    assert_eq!(driver.execute(OWNER, TYPED, &read).unwrap(), committed);
}
