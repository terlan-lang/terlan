pub(super) use std::collections::{HashMap, HashSet};

pub(super) use crate::terlan_purity::infer_pure_callables;
pub(super) use crate::terlan_syntax::{
    span::Span, SyntaxDeclarationOutput, SyntaxDeclarationPayload, SyntaxExprKind,
    SyntaxModuleOutput, SyntaxParamOutput, SyntaxSourceKind,
};

mod imported_type_refs;
mod imports;
mod interface_conversion;
pub(crate) use interface_conversion::local_trait_signatures;
mod interface_loading;
mod interface_parse_cache;
mod interface_render;
pub(crate) use interface_render::render_callable_type_params;
mod model;
mod naming;
mod resolution;
mod shapes;
mod trait_parameters;
pub(crate) use trait_parameters::{
    avoid_trait_capture, dependency_receiver_diagnostics, first_order_trait,
    normalize_trait_parameters, receiver_position, receiver_positions, trait_application,
};
#[cfg(test)]
#[path = "shapes_test.rs"]
#[cfg(test)]
mod shapes_test;
#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use imported_type_refs::{
    collect_syntax_callable_type_refs, is_callable_type_name,
    qualify_syntax_type_text_with_binders, CALLABLE_MODULE, CALLABLE_TYPE_PATH,
};
pub(crate) use interface_loading::{install_interfaces, interface_payload_score};
pub use interface_loading::{
    load_discovery_interfaces_for_symbol_from_file_set, load_imported_interfaces_from_file_set,
    load_interfaces_from_dir, load_interfaces_from_file_set, parse_interface_dependency_entries,
};
pub(crate) use interface_parse_cache::{
    clear_interface_parse_cache, interface_parse_counts, parse_interface_text,
};
pub use model::{
    ConstFunctionSignature, ConstantSignature, ConstructorSignature, Diagnostic,
    ExpressionMacroSignature, FunctionSignature, FunctionSymbol, ImportedItem, ModuleInterface,
    ParamSignature, ResolveResult, ResolvedModule, ShapeSignature, StructFieldSignature,
    TraitConformanceSignature, TraitConformanceSource, TraitConstantSignature,
    TraitMethodSignature, TraitSignature, TypeVisibility, ValuedUnionArmSignature,
    ValuedUnionSignature,
};
pub use naming::{
    identifier_to_snake, module_path_to_native_boundary_module, source_name_to_terlan_identifier,
};
pub(crate) use naming::{public_type_path, public_type_text};
pub use shapes::expand_syntax_shape_imports;
#[cfg(test)]
pub(crate) use test_support::checked_in_std_interfaces_for_module;

pub use resolution::{
    resolve_syntax_module_output, resolve_syntax_module_output_with_interfaces,
    syntax_module_output_to_interface,
};
pub(crate) use resolution::{
    resolve_type_imports, syntax_module_output_to_interface_with_traits, ResolutionInterfaces,
};
