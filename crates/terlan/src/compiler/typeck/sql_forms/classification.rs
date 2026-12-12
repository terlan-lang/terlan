/// Operation class returned by the selected SQL verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SqlQueryKind {
    Select,
    Insert,
    Update,
    Delete,
    Ddl,
    Transaction,
    Other,
}

/// Transaction context required to execute a validated SQL statement safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SqlTransactionRequirement {
    AutocommitAllowed,
    ActiveTransactionRequired,
    VmManagedControl,
}

impl SqlTransactionRequirement {
    /// Returns the stable label carried by diagnostics and CoreIR contracts.
    pub(crate) fn as_diagnostic_label(self) -> &'static str {
        match self {
            Self::AutocommitAllowed => "autocommit_allowed",
            Self::ActiveTransactionRequired => "active_transaction_required",
            Self::VmManagedControl => "vm_managed_control",
        }
    }

    /// Returns the wrapper blocker for transaction control owned by the VM.
    pub(crate) fn wrapper_blocker(self) -> Option<&'static str> {
        (self == Self::VmManagedControl).then_some(
            "SQL transaction control is VM-owned; use the typed database transaction API",
        )
    }
}

impl SqlQueryKind {
    /// Returns the stable label used by diagnostics and validation reports.
    pub(crate) fn as_diagnostic_label(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Insert => "insert",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Ddl => "ddl",
            Self::Transaction => "transaction",
            Self::Other => "other",
        }
    }
}
