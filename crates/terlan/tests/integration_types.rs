//! End-to-end type checking and native lowering through the compiler CLI.

#[path = "callable_identity.rs"]
mod callable_identity;
#[path = "clause_signatures.rs"]
mod clause_signatures;
#[path = "direct_receivers.rs"]
mod direct_receivers;
#[path = "enum_joins.rs"]
mod enum_joins;
#[path = "js_receiver_alias.rs"]
mod js_receiver_alias;
#[path = "list_cons.rs"]
mod list_cons;
#[path = "literal_diagnostics.rs"]
mod literal_diagnostics;
#[path = "nested_joins.rs"]
mod nested_joins;
#[path = "product_patterns.rs"]
mod product_patterns;
#[path = "receiver_capabilities.rs"]
mod receiver_capabilities;
#[path = "receiver_variables.rs"]
mod receiver_variables;
#[path = "selected_imports.rs"]
mod selected_imports;
#[path = "termination_contract.rs"]
mod termination_contract;
#[path = "typed_sql.rs"]
mod typed_sql;
