//! Logical-node lifecycle and transport integration harness.

mod bootstrap;
pub(crate) mod lifecycle;
mod node_transport;

#[cfg(test)]
mod logical_node_test;
