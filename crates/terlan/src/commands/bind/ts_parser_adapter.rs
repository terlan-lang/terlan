#[path = "ts_parser_adapter/classes.rs"]
mod classes;
#[path = "ts_parser_adapter/declarations.rs"]
mod declarations;
#[path = "ts_parser_adapter/graph.rs"]
mod graph;
pub(super) use graph::indexed_methods::lookup_object as indexed_lookup_object;
pub(super) use graph::literal_method_program_name;
pub(super) use graph::readonly_objects::object as readonly_object;
#[path = "ts_parser_adapter/members.rs"]
mod members;
#[path = "ts_parser_adapter/types.rs"]
mod types;

pub(in crate::commands::bind) use declarations::*;
pub(in crate::commands::bind) use graph::{
    combine_union_types, load_declaration_graph, specialize_this_type, specialize_type_arguments,
    MethodProgram, TypeProgram,
};
