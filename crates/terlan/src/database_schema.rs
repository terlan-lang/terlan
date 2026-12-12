//! Compiler facade for the shared schema snapshot contract.

pub(crate) use terlan_migrations::schema::*;

/// Typed VM row codec shared by schema validation and native decoding.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum DatabaseColumnCodec {
    Binary,
    Bool,
    Int,
    Json,
}

impl DatabaseColumnCodec {
    /// Resolves one stable Postgres catalog type to its Terlan row codec.
    pub(crate) fn for_schema_column(column: &SchemaColumn) -> Option<Self> {
        Self::resolve(
            Some((
                column.user_type_schema.as_str(),
                column.user_type_name.as_str(),
            )),
            None,
        )
    }

    /// Resolves either snapshot type identity or native OID through one table.
    pub(crate) fn resolve(
        schema_type: Option<(&str, &str)>,
        postgres_oid: Option<i64>,
    ) -> Option<Self> {
        match (schema_type, postgres_oid) {
            (Some(("pg_catalog", "bool")), None) | (None, Some(16)) => Some(Self::Bool),
            (Some(("pg_catalog", "int2" | "int4" | "int8" | "oid")), None)
            | (None, Some(20 | 21 | 23 | 26)) => Some(Self::Int),
            (Some(("pg_catalog", "json" | "jsonb")), None) | (None, Some(114 | 3802)) => {
                Some(Self::Json)
            }
            (Some(("pg_catalog", "bpchar" | "char" | "name" | "text" | "varchar")), None)
            | (None, Some(18 | 19 | 25 | 1042 | 1043)) => Some(Self::Binary),
            _ => None,
        }
    }

    /// Returns the canonical Terlan type spelling for diagnostics.
    pub(crate) const fn terlan_type_name(self) -> &'static str {
        match self {
            Self::Binary => "Binary",
            Self::Bool => "Bool",
            Self::Int => "Int",
            Self::Json => "Json",
        }
    }
}

#[cfg(test)]
#[path = "database_schema_test.rs"]
mod database_schema_test;
