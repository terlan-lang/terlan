use crate::database_schema::SchemaColumn;

/// One database-resolved output column in projection order.
#[derive(Debug, Clone, Eq, PartialEq, serde::Deserialize)]
pub(crate) struct SqlDatabaseProjectionColumn {
    pub(crate) output_name: String,
    pub(crate) source_column: SchemaColumn,
}
