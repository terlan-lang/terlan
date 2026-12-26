//! Execute verified SQL on the actor's existing PostgreSQL session.

use super::{
    client_error, error, handle, parameters, shape_error, Driver, Result, Value,
    VmPostgresDecodedValue,
};

impl Driver {
    pub(super) fn typed_query(&mut self, owner: u64, arguments: &[Value]) -> Result<Value> {
        let [target, Value::Text(sql), Value::List(params), Value::Text(requirement), Value::Text(cardinality), Value::Text(row_type), Value::List(projection), tail @ ..] =
            arguments
        else {
            return Err(shape_error());
        };
        let (pool, transaction) = self.target(owner, handle(target)?)?;
        match tail {
            [] => (),
            [Value::List(expired)] => self.release_resources(owner, expired, false)?,
            _ => return Err(shape_error()),
        }
        match requirement.as_str() {
            "autocommit_allowed" => (),
            "active_transaction_required" if transaction.is_some() => (),
            "active_transaction_required" => {
                return Err(error(
                    "postgres.transaction_required",
                    "typed SQL requires an active transaction",
                ))
            }
            _ => return Err(shape_error()),
        }
        let params = parameters(params)?;
        let client = self.pool(owner, pool)?;
        if cardinality == "affected_rows" && projection.is_empty() {
            let count = match transaction {
                Some(tx) => client.execute_transaction(tx, sql, params),
                None => client.execute(sql, params),
            }
            .map_err(client_error)?;
            return Ok(Value::Int(count));
        }
        let Some(name) = row_type.rsplit('.').next().filter(|name| !name.is_empty()) else {
            return Err(shape_error());
        };
        let columns = projection
            .iter()
            .map(|field| match field {
                Value::Text(column) if !column.is_empty() => Ok(column.as_str()),
                _ => Err(shape_error()),
            })
            .collect::<Result<Vec<_>>>()?;
        let rows = match (cardinality.as_str(), transaction) {
            ("many_rows", Some(tx)) => client.query_transaction(tx, sql, params),
            ("many_rows", None) => client.query(sql, params),
            ("optional_one", tx) => match tx {
                Some(tx) => client.query_one_transaction(tx, sql, params),
                None => client.query_one(sql, params),
            }
            .map(|row| row.into_iter().collect()),
            _ => return Err(shape_error()),
        }
        .map_err(client_error)?;

        // No driver row handles escape. Even a failed projection must return
        // their storage before the next statement on this connection.
        let decoded = rows
            .iter()
            .map(|row| {
                let fields = columns
                    .iter()
                    .map(|column| {
                        let cell = client.decode_dynamic(*row, column).map_err(client_error)?;
                        let value = match cell {
                            VmPostgresDecodedValue::Null => none(),
                            VmPostgresDecodedValue::Int(value) => Value::Int(value),
                            VmPostgresDecodedValue::Bool(value) => Value::Bool(value),
                            VmPostgresDecodedValue::String(value) => Value::Text(value),
                            VmPostgresDecodedValue::Json(value) => Value::Record {
                                name: crate::terlan_native_boundary::term::SQL_JSON_CELL.into(),
                                fields: vec![("value".into(), Value::Text(value))],
                            },
                        };
                        Ok(((*column).to_owned(), value))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Value::Record {
                    name: name.into(),
                    fields,
                })
            })
            .collect::<Result<Vec<_>>>();
        client.discard_rows(rows).map_err(client_error)?;
        let mut records = decoded?;
        if cardinality == "many_rows" {
            return Ok(Value::List(records));
        }
        Ok(match records.pop() {
            Some(row) => Value::Record {
                name: "Some".into(),
                fields: vec![("value".into(), row)],
            },
            None => none(),
        })
    }
}

fn none() -> Value {
    Value::Record {
        name: "None".into(),
        fields: Vec::new(),
    }
}

#[cfg(test)]
#[path = "typed_query_test.rs"]
mod tests;
