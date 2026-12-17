//! Resource operations for VmPostgresLibpqWorker.

use super::*;

impl VmPostgresLibpqWorker {
    pub(super) fn request_conflicts(&self, request: &VmPostgresDriverRequest) -> bool {
        self.active
            .values()
            .any(|pending| pending.conflicts_with(&request.operation))
    }

    pub(super) fn pool_mut(
        &mut self,
        handle: VmPostgresDriverPool,
    ) -> Result<&mut PoolEntry, postgres::PostgresError> {
        self.pools.get_mut(&handle).ok_or_else(|| stale("pool"))
    }

    pub(super) fn allocate_resource_id(&mut self) -> Result<u64, postgres::PostgresError> {
        let id = self.next_resource_id.max(1);
        self.next_resource_id = id.checked_add(1).ok_or_else(|| {
            postgres::PostgresError::new(
                "postgres.driver.resource_overflow",
                "Postgres driver resource id overflow.",
            )
        })?;
        Ok(id)
    }
}

impl PendingIo {
    fn conflicts_with(&self, operation: &VmPostgresDriverOperation) -> bool {
        match operation {
            VmPostgresDriverOperation::Begin {
                driver_connection, ..
            } => self.owns_connection(*driver_connection),
            #[cfg(test)]
            VmPostgresDriverOperation::Prepare {
                driver_connection, ..
            } => self.owns_connection(*driver_connection),
            VmPostgresDriverOperation::Query {
                driver_target: VmPostgresDriverQueryTarget::Transaction(transaction),
                ..
            }
            | VmPostgresDriverOperation::Execute {
                driver_target: VmPostgresDriverQueryTarget::Transaction(transaction),
                ..
            }
            | VmPostgresDriverOperation::BatchExecute {
                driver_target: VmPostgresDriverQueryTarget::Transaction(transaction),
                ..
            }
            | VmPostgresDriverOperation::Commit {
                driver_transaction: transaction,
                ..
            }
            | VmPostgresDriverOperation::Rollback {
                driver_transaction: transaction,
                ..
            } => self.owns_transaction(*transaction),
            VmPostgresDriverOperation::Connect(_)
            | VmPostgresDriverOperation::Acquire { .. }
            | VmPostgresDriverOperation::Query {
                driver_target: VmPostgresDriverQueryTarget::Pool(_),
                ..
            }
            | VmPostgresDriverOperation::Execute {
                driver_target: VmPostgresDriverQueryTarget::Pool(_),
                ..
            }
            | VmPostgresDriverOperation::BatchExecute {
                driver_target: VmPostgresDriverQueryTarget::Pool(_),
                ..
            }
            | VmPostgresDriverOperation::Decode { .. } => false,
        }
    }

    fn owns_connection(&self, connection: VmPostgresDriverConnection) -> bool {
        match self.return_connection {
            ReturnConnection::Connection(active) => active == connection,
            ReturnConnection::Transaction {
                connection: active, ..
            } => active == connection,
            ReturnConnection::Acquire { .. } | ReturnConnection::Pool { .. } => false,
        }
    }

    fn owns_transaction(&self, transaction: VmPostgresDriverTransaction) -> bool {
        matches!(
            self.return_connection,
            ReturnConnection::Transaction {
                transaction: active,
                ..
            } if active == transaction
        )
    }
}
