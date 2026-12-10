mod constant_preparation;
use constant_preparation::prepare_syntax_constants_with_interfaces;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::terlan_hir::{
    syntax_module_output_to_interface, FunctionSymbol, ImportedItem, ModuleInterface,
    ResolvedModule, TraitConformanceSignature, TypeVisibility,
};
use crate::terlan_syntax::{
    extract_native_function_signatures, span::Span, SyntaxConstructorParamOutput,
    SyntaxDeclarationOutput, SyntaxDeclarationPayload, SyntaxExprKind, SyntaxExprOutput,
    SyntaxFunctionClauseOutput, SyntaxImplMethodOutput, SyntaxImportKind, SyntaxModuleOutput,
    SyntaxParamOutput, SyntaxPatternKind, SyntaxPatternOutput, SyntaxStructFieldOutput,
    SyntaxTypeOutput,
};

#[cfg(test)]
#[path = "binding_identity_test.rs"]
mod binding_identity_test;
#[cfg(test)]
#[path = "const_eval_test.rs"]
mod const_eval_test;
mod phase_timings;
mod types;

pub(crate) use types::StructFieldVisibility;
pub use types::{pretty_type, DiagSeverity, Diagnostic, MapFieldType, Type, TypeVarId};

pub(crate) const COMPLETED_GUARD_RESULT_TAG: &str = "guard_result";

pub(crate) mod type_system;
use type_system::*;

mod raw_macros;
pub use raw_macros::{
    collect_syntax_raw_macro_diagnostics, collect_syntax_unsupported_raw_declaration_diagnostics,
    expand_syntax_macros_with_interfaces, expand_syntax_raw_macros,
};

pub(crate) mod sql_forms;

mod import_maps;
use import_maps::*;

mod import_diagnostics;
use import_diagnostics::*;

mod field_visibility;
use field_visibility::*;

mod binary_layout;
use binary_layout::*;

mod expression;
use expression::*;

mod named_args;
use named_args::*;

mod declarations;
pub(crate) use declarations::check_public_atom_aliases;
use declarations::*;

mod signature_loading;
use signature_loading::*;

mod trait_conformance;
use trait_conformance::*;
mod struct_includes;

mod html_typecheck;
use html_typecheck::*;

pub(crate) mod binding_type_observations;
pub(crate) mod call_observations;
pub(crate) mod checked_receiver_calls;
pub(crate) mod coverage_observations;
mod observation_guard;
pub(crate) mod requirement_observations;

mod patterns;
use patterns::*;

mod trait_model;
use trait_model::*;

mod receiver_methods;
use receiver_methods::*;

mod type_instantiation;
use type_instantiation::*;

mod primitive_surface;
use primitive_surface::*;

mod constructors;
pub(crate) use constructors::alias_constructor_schemes;
use constructors::*;

mod variance;
use variance::*;

mod core_ir;

pub use core_ir::*;
pub(crate) use core_ir::{core_type_from_body_variants, core_type_from_text};

mod binding_identity;
pub use binding_identity::*;

mod core_sql_lowering;

/// One overload candidate retained for call inference and bound checking.
#[derive(Debug, Clone)]
struct FunctionScheme {
    // Foreign NoInfer parameters are checked against the inferred types afterward.
    skip_inference: Vec<bool>,
    params: Vec<Type>,
    ret: Type,
    generic_params: Vec<String>,
    bounds: Vec<FunctionBound>,
}

/// Generic trait bound attached to a function scheme.
///
/// Inputs:
/// - Parsed generic bound syntax from declarations or interfaces.
///
/// Output:
/// - Trait name plus type arguments required by generic dispatch.
///
/// Transformation:
/// - Converts source bound text into typechecker types for later satisfaction
///   checks.
#[derive(Debug, Clone)]
struct FunctionBound {
    trait_name: String,
    trait_args: Vec<Type>,
}

/// Compiler-private bound identity for structural generic implications.
///
/// The spelling cannot be produced by Terlan trait syntax, which keeps
/// structural evidence in the existing bound pipeline without exposing a
/// synthetic trait to users.
const STRUCTURAL_IMPLICATION_BOUND: &str = "$structural_implication";

/// Selects a literal-key overload for a positional call to a generated JavaScript export.
fn fixed_host_function(
    expr: &crate::terlan_syntax::SyntaxExprOutput,
    module: &str,
    function: &str,
) -> Option<(&'static str, usize)> {
    use crate::terlan_syntax::SyntaxExprKind;

    let key = expr.children.get(1)?;
    if key.kind != SyntaxExprKind::Binary
        || !expr.type_args.is_empty()
        || expr.arg_names.iter().any(Option::is_some)
    {
        return None;
    }
    let registry = crate::support::js_binding_registry::registry().ok()?;
    let arity = expr.children.len() - 1;
    if let Some(projection) =
        registry.fixed_key_module_function(module, function, key.text.as_deref()?, arity)
    {
        return Some((projection, 1));
    }
    let literals = expr.children[1..]
        .iter()
        .take_while(|argument| argument.kind == SyntaxExprKind::Binary)
        .map_while(|argument| argument.text.as_deref())
        .collect::<Vec<_>>();
    registry.closed_key_module_function(module, function, &literals, arity)
}

fn is_js_callable_bound(name: &str) -> bool {
    matches!(name, "std.js.Callable" | "std.js.Callable.Callable")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsShapeBound {
    StringKeyed,
    PropertyKeyed,
    ObjectLike,
}

impl JsShapeBound {
    fn description(self) -> &'static str {
        match self {
            Self::StringKeyed => "a string-keyed JavaScript record",
            Self::PropertyKeyed => "a JavaScript record with property-key index evidence",
            Self::ObjectLike => "a non-primitive JavaScript object",
        }
    }
}

fn js_shape_bound(name: &str, ctx: &ExprInferContext<'_>) -> Option<JsShapeBound> {
    let name = name.strip_prefix("std.js.Record.").or_else(|| {
        let import = ctx.imported_traits.get(name)?;
        (import.source_module == "std.js.Record").then_some(import.source_name.as_str())
    })?;
    match name {
        "StringKeyed" => Some(JsShapeBound::StringKeyed),
        "PropertyKeyed" => Some(JsShapeBound::PropertyKeyed),
        "ObjectLike" => Some(JsShapeBound::ObjectLike),
        _ => None,
    }
}

fn is_typescript_method_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    use crate::support::js_binding_registry::METHOD_APPLICATION_BOUND;
    name == METHOD_APPLICATION_BOUND
        || ctx.imported_traits.get(name).is_some_and(|import| {
            METHOD_APPLICATION_BOUND
                .strip_prefix(&import.source_module)
                .and_then(|suffix| suffix.strip_prefix('.'))
                == Some(import.source_name.as_str())
        })
}

fn requires_js_specialization(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    is_js_callable_bound(name)
        || js_shape_bound(name, ctx).is_some()
        || js_record_field_bound(name, ctx).is_some()
        || is_js_record_string_key_bound(name, ctx)
        || js_record_payload_bound(name, ctx).is_some()
        || is_typescript_method_bound(name, ctx)
}

fn js_record_field_bound(
    name: &str,
    ctx: &ExprInferContext<'_>,
) -> Option<crate::support::js_binding_registry::RecordFieldBound> {
    use crate::support::js_binding_registry::RecordFieldBound;
    if is_js_record_bound(name, "FieldType", ctx) {
        Some(RecordFieldBound::Required)
    } else if is_js_record_bound(name, "ConditionalFieldType", ctx) {
        Some(RecordFieldBound::Conditional)
    } else if is_js_record_bound(name, "PropertyType", ctx) {
        Some(RecordFieldBound::Property)
    } else if is_js_record_bound(name, "RecordPropertyType", ctx) {
        Some(RecordFieldBound::RecordProperty)
    } else if is_js_record_bound(name, "KeyDependentFieldType", ctx) {
        Some(RecordFieldBound::KeyDependent)
    } else {
        None
    }
}

fn is_js_record_string_key_bound(name: &str, ctx: &ExprInferContext<'_>) -> bool {
    is_js_record_bound(name, "StringKey", ctx) || is_js_record_bound(name, "WritableKey", ctx)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsRecordPayloadBound {
    RawValue,
    Omittable,
    NoRequiredFields,
}

fn js_record_payload_bound(name: &str, ctx: &ExprInferContext<'_>) -> Option<JsRecordPayloadBound> {
    if is_js_record_bound(name, "RawValue", ctx) {
        Some(JsRecordPayloadBound::RawValue)
    } else if is_js_record_bound(name, "Omittable", ctx) {
        Some(JsRecordPayloadBound::Omittable)
    } else if is_js_record_bound(name, "NoRequiredFields", ctx) {
        Some(JsRecordPayloadBound::NoRequiredFields)
    } else {
        None
    }
}

fn is_js_record_bound(name: &str, bound: &str, ctx: &ExprInferContext<'_>) -> bool {
    name.strip_prefix("std.js.Record.") == Some(bound)
        || ctx.imported_traits.get(name).is_some_and(|import| {
            import.source_module == "std.js.Record" && import.source_name == bound
        })
}

/// Constructor callable type scheme.
///
/// Inputs:
/// - Constructor declarations and eligible constructor-like alias shapes.
///
/// Output:
/// - Fixed/vararg parameter types, minimum arity, return type, and optional
///   physical coverage template.
///
/// Transformation:
/// - Represents constructor calls and patterns with the same overload matching
///   data needed by ordinary call checking, while retaining structural union
///   identity derived from explicit constructor bodies.
#[derive(Debug, Clone)]
pub(crate) struct ConstructorScheme {
    param_names: Vec<String>,
    fixed_params: Vec<Type>,
    min_arity: usize,
    vararg: Option<Type>,
    ret: Type,
    coverage_template: Option<SyntaxPatternOutput>,
}

/// Template instantiation type scheme.
///
/// Inputs:
/// - Template declarations and imported template metadata.
///
/// Output:
/// - Property name to expected type map.
///
/// Transformation:
/// - Normalizes template props into a field lookup table for type checking
///   template instantiation expressions.
#[derive(Debug, Clone)]
struct TemplateScheme {
    prop_order: Vec<String>,
    props: HashMap<String, TemplatePropScheme>,
}

/// One template property typechecking scheme.
///
/// Inputs:
/// - Parsed template declaration property type and optional default expression.
///
/// Output:
/// - Expected property type plus structured default metadata.
///
/// Transformation:
/// - Keeps template declaration defaults beside their property types so
///   instantiation checking can accept omitted defaulted properties without
///   treating every template field as required.
#[derive(Debug, Clone)]
struct TemplatePropScheme {
    ty: Type,
    default: Option<SyntaxExprOutput>,
}

/// Local or imported type alias model.
///
/// Inputs:
/// - Type/opaque type declarations after parsing their body into `Type`.
///
/// Output:
/// - Type parameters, alias body, source constructor parameter labels, and
///   opacity flag.
///
/// Transformation:
/// - Keeps aliases available for expansion while preserving opacity decisions
///   for constructor and pattern validation. Constructor labels stay separate
///   from the runtime type model because tuple field labels are source-facing
///   call metadata, not structural runtime type identity.
#[derive(Debug, Clone)]
pub(crate) struct TypeAlias {
    params: Vec<TypeVarId>,
    param_variance: Vec<Variance>,
    bounds: Vec<FunctionBound>,
    body: Type,
    constructor_param_names: Vec<String>,
    is_opaque: bool,
}

/// Generic struct field and implication metadata used during construction.
#[derive(Debug, Clone)]
pub(super) struct StructScheme {
    generic_params: Vec<String>,
    params: Vec<TypeVarId>,
    fields: Vec<(String, Type)>,
    bounds: Vec<FunctionBound>,
}

/// Variance declared for one generic type parameter.
///
/// Inputs:
/// - Source type parameter spelling such as `T`, `+T`, or `-T`.
///
/// Output:
/// - Direction used by variance-aware subtype checks.
///
/// Transformation:
/// - Keeps the default invariant and makes covariance/contravariance explicit
///   so generic assignability never depends on inference magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variance {
    Invariant,
    Covariant,
    Contravariant,
}

/// Resolved type identity in local scope or an imported provider.
///
/// Inputs:
/// - Resolver import metadata for visible types.
///
/// Output:
/// - Optional provider module and source type name.
///
/// Transformation:
/// - Preserves local nominal identity while qualifying imported references.
#[derive(Debug, Clone)]
struct QualifiedTypeName {
    module: Option<String>,
    name: String,
}

/// Pre-collected inputs required by module type checking.
///
/// Inputs:
/// - Resolver output plus local/imported aliases, signatures, traits, macros,
///   templates, receiver methods, and collected diagnostics.
///
/// Output:
/// - Single bundle consumed by `type_check_syntax_module_with_inputs`.
///
/// Transformation:
/// - Separates collection from validation so each typechecking phase can be
///   tested and refactored independently.
#[derive(Debug, Clone)]
struct TypeCheckInputs<'a> {
    database_schema: Option<&'a crate::database_schema::DatabaseSchemaSnapshot>,
    import_maps: TypeCheckImportMaps,
    local_aliases: HashMap<String, TypeAlias>,
    alias_extra_names: HashSet<String>,
    kind_diagnostics: Vec<Diagnostic>,
    macro_decl_diagnostics: Vec<Diagnostic>,
    trait_decl_diagnostics: Vec<Diagnostic>,
    trait_impl_coherence_diagnostics: Vec<Diagnostic>,
    trait_impl_signature_diagnostics: Vec<Diagnostic>,
    function_signatures: HashMap<(String, usize), Vec<FunctionScheme>>,
    constructor_signatures: HashMap<String, Vec<ConstructorScheme>>,
    struct_fields: HashMap<String, HashMap<String, Type>>,
    struct_schemes: HashMap<String, StructScheme>,
    struct_field_visibility: HashMap<String, HashMap<String, StructFieldVisibility>>,
    receiver_methods: HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
    template_schemes: HashMap<String, TemplateScheme>,
    syntax_function_module: &'a SyntaxModuleOutput,
    trait_signatures: HashMap<String, ParsedTraitSignature>,
    trait_method_calls: HashMap<(String, String), Vec<ResolvedTraitMethod>>,
}

/// Runs type checking using pre-collected module inputs.
///
/// Inputs:
/// - `resolved`: resolver output containing imported interfaces, local symbols,
///   and resolver diagnostics.
/// - `inputs`: collected type aliases, signatures, conformance diagnostics,
///   import maps, and syntax module reference.
///
/// Output:
/// - Diagnostics from resolver adaptation, declaration validation, expression
///   body checking, trait checks, and macro/kind checks.
///
/// Transformation:
/// - Builds the shared expression inference context from pre-collected inputs,
///   merges imported/local aliases, adapts resolver diagnostics to typechecker
///   diagnostics, and delegates callable body checking to the declaration
///   module.
fn type_check_syntax_module_with_inputs<'a>(
    resolved: &ResolvedModule,
    inputs: TypeCheckInputs<'a>,
) -> Vec<Diagnostic> {
    let mut timings = phase_timings::TypeCheckTimings::new();
    let mut diagnostics = resolved
        .diagnostics
        .iter()
        .map(|diag| Diagnostic {
            span: diag.span,
            message: diag.message.clone(),
            severity: DiagSeverity::Error,
        })
        .collect::<Vec<_>>();

    let local_aliases = inputs.local_aliases;
    diagnostics.extend(inputs.kind_diagnostics);
    diagnostics.extend(inputs.macro_decl_diagnostics);
    let trait_signatures = inputs.trait_signatures;
    diagnostics.extend(inputs.trait_impl_coherence_diagnostics);
    diagnostics.extend(inputs.trait_decl_diagnostics);
    diagnostics.extend(inputs.trait_impl_signature_diagnostics);
    if std::env::var("TYPL_TCDUMP").is_ok() {
        eprintln!("aliases: {:?}", local_aliases.keys().collect::<Vec<_>>());
    }
    let imported_type_aliases = imported_type_aliases(resolved);
    let mut aliases = imported_type_aliases.clone();
    aliases.extend(local_aliases.clone());

    let mut alias_names: HashSet<String> = aliases.keys().cloned().collect();
    alias_names.extend(resolved.imported_types.keys().cloned());
    let imported_type_names =
        imported_type_names_for_module(inputs.syntax_function_module, resolved);
    alias_names.extend(inputs.alias_extra_names);
    alias_names.extend(primitive_type_names());
    let function_signatures = inputs.function_signatures;
    let constructor_signatures = inputs.constructor_signatures;
    let struct_fields = inputs.struct_fields;
    let struct_schemes = inputs.struct_schemes;
    let struct_field_visibility = inputs.struct_field_visibility;
    let receiver_methods = inputs.receiver_methods;
    let template_schemes = inputs.template_schemes;
    let import_maps = inputs.import_maps;
    let module_aliases = import_maps.module_aliases;
    let file_imports = import_maps.file_imports;
    let markdown_imports = import_maps.markdown_imports;
    let function_imports = import_maps.function_imports;
    let constructor_aliases = imported_type_names.clone();
    let trait_method_calls = inputs.trait_method_calls;
    let trait_bound_impl_type_args = collect_trait_bound_impl_type_args(&trait_method_calls);
    let negative_trait_impl_type_args = collect_visible_negative_trait_impl_type_args(
        inputs.syntax_function_module,
        resolved,
        &alias_names,
    );
    let trait_lookup_cache = RefCell::new(TraitLookupCache::default());
    let fresh_type_var_floor = enclosing_type_var_floor(&function_signatures, &struct_fields);
    let next_inference_var = std::cell::Cell::new(fresh_type_var_floor);
    let expr_ctx = ExprInferContext {
        fresh_type_var_floor,
        next_inference_var: &next_inference_var,
        current_module: &resolved.name,
        database_schema: inputs.database_schema,
        local_fns: &resolved.function_symbols,
        signatures: &function_signatures,
        interface_map: &resolved.interface_map,
        module_aliases: &module_aliases,
        file_imports: &file_imports,
        markdown_imports: &markdown_imports,
        function_imports: &function_imports,
        imported_type_names: &imported_type_names,
        imported_traits: &resolved.imported_traits,
        constructor_aliases: &constructor_aliases,
        constructors: &constructor_signatures,
        templates: &template_schemes,
        aliases: &aliases,
        struct_fields: &struct_fields,
        struct_schemes: &struct_schemes,
        struct_field_visibility: &struct_field_visibility,
        receiver_methods: &receiver_methods,
        trait_method_calls: &trait_method_calls,
        trait_bound_impl_type_args: &trait_bound_impl_type_args,
        negative_trait_impl_type_args: &negative_trait_impl_type_args,
        trait_signatures: &trait_signatures,
        alias_names: &alias_names,
        current_bounds: &[],
        current_type_parameters: &HashMap::new(),
        current_constructor_target: None,
        trait_lookup_cache: &trait_lookup_cache,
        effectful_calls: EffectfulCallFacts::default(),
    };
    timings.mark("context");

    diagnostics.extend(check_syntax_constructor_param_defaults(
        inputs.syntax_function_module,
        &constructor_signatures,
        &aliases,
        &expr_ctx,
    ));
    timings.mark("constructor-defaults");
    diagnostics.extend(check_syntax_module_functions(
        inputs.syntax_function_module,
        declarations::SyntaxDeclarationCheckEnvironment {
            function_signatures: &function_signatures,
            constructor_signatures: &constructor_signatures,
            alias_names: &alias_names,
            aliases: &aliases,
            imported_type_names: &imported_type_names,
            imported_type_aliases: &imported_type_aliases,
            local_aliases: &local_aliases,
            expr_ctx: &expr_ctx,
        },
    ));
    timings.mark("function-bodies");

    diagnostics
}

/// Formal type checker entry point for compiler-facing syntax output.
///
/// This path must not adapt through the parser AST adapter.
pub fn type_check_syntax_module_output(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<Diagnostic> {
    type_check_syntax_module_output_with_database_schema(module, resolved, None)
}

/// Typechecks syntax output with optional verified database schema evidence.
pub(crate) fn type_check_syntax_module_output_with_database_schema(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    database_schema: Option<&crate::database_schema::DatabaseSchemaSnapshot>,
) -> Vec<Diagnostic> {
    let mut timings = phase_timings::TypeCheckTimings::new();
    let (binding_module, _) =
        expand_syntax_macros_with_interfaces(module.clone(), &resolved.interface_map);
    timings.mark("macro-copy");
    let (prepared, mut diagnostics) =
        prepare_syntax_constants_with_interfaces(module, &resolved.interface_map);
    timings.mark("constant-preparation");
    let mut binding_diagnostics = analyze_syntax_bindings(&binding_module).diagnostics();
    timings.mark("binding-analysis");
    binding_diagnostics.append(&mut diagnostics);
    diagnostics = binding_diagnostics;
    let _binding_types = binding_type_observations::module(&prepared);
    let _call_observations = call_observations::module(&prepared);
    diagnostics.extend(type_check_prepared_syntax_module_output(
        &prepared,
        resolved,
        database_schema,
    ));
    diagnostics.extend(interface_contract::check_interface_annotations(
        &prepared, resolved,
    ));
    timings.mark("prepared-module");
    diagnostics
}

/// Prepares syntax constants.
pub fn prepare_syntax_constants(
    module: &SyntaxModuleOutput,
) -> (SyntaxModuleOutput, Vec<Diagnostic>) {
    prepare_syntax_constants_with_interfaces(module, &HashMap::new())
}

fn type_check_prepared_syntax_module_output(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    database_schema: Option<&crate::database_schema::DatabaseSchemaSnapshot>,
) -> Vec<Diagnostic> {
    let mut timings = phase_timings::TypeCheckTimings::new();
    let imported_aliases = imported_type_aliases(resolved);
    let imported_names = imported_type_names_for_module(module, resolved);
    let local_aliases = collect_qualified_syntax_type_aliases(module, &imported_names);
    let mut aliases = imported_aliases.clone();
    aliases.extend(local_aliases.clone());
    let local_type_names = collect_syntax_type_names(module);
    let mut alias_names = local_type_names.clone();
    alias_names.extend(imported_aliases.keys().cloned());
    alias_names.extend(resolved.imported_types.keys().cloned());
    alias_names.extend(collect_syntax_alias_extra_names(module));
    alias_names.extend(primitive_type_names());
    let trait_signatures = collect_syntax_trait_signatures(module, resolved);
    let trait_method_calls =
        collect_syntax_trait_method_calls(module, &alias_names, &trait_signatures, resolved);
    let mut trait_decl_diagnostics = check_syntax_trait_decls(module, &trait_signatures);
    trait_decl_diagnostics.extend(check_syntax_struct_includes(module, resolved));
    trait_decl_diagnostics.extend(check_syntax_declared_implements(
        module,
        &trait_signatures,
        &imported_names,
    ));
    let trait_impl_coherence_diagnostics =
        check_syntax_trait_impl_coherence(module, &imported_names);
    let trait_impl_signature_diagnostics = check_syntax_trait_impl_signatures(
        module,
        &trait_signatures,
        &imported_names,
        &alias_names,
        &aliases,
    );
    let receiver_method_diagnostics = check_syntax_receiver_methods(module, &local_type_names);
    timings.mark("aliases-and-traits");

    let mut diagnostics = collect_syntax_unsupported_raw_declaration_diagnostics(module);
    diagnostics.extend(check_syntax_negative_trait_impls(
        module,
        &trait_signatures,
        &alias_names,
        resolved,
    ));
    diagnostics.extend(check_syntax_public_constructor_return_visibility(
        module,
        resolved,
        &alias_names,
    ));
    timings.mark("declaration-contracts");

    let struct_environment = TypeResolutionEnvironment {
        alias_names: &alias_names,
        imported_type_names: &imported_names,
        imported_type_aliases: &imported_aliases,
        local_aliases: &local_aliases,
    };
    let mut struct_fields = collect_imported_struct_fields(resolved, &alias_names);
    struct_fields.extend(collect_syntax_struct_fields(module, struct_environment));
    let mut struct_schemes = collect_imported_struct_schemes(resolved, &alias_names);
    struct_schemes.extend(collect_syntax_struct_schemes(module, struct_environment));
    let mut struct_field_visibility = collect_imported_struct_field_visibility(resolved);
    struct_field_visibility.extend(collect_syntax_struct_field_visibility(module));
    timings.mark("struct-environment");

    let inputs = TypeCheckInputs {
        database_schema,
        import_maps: collect_syntax_import_maps(module, &resolved.interface_map),
        local_aliases: local_aliases.clone(),
        alias_extra_names: collect_syntax_alias_extra_names(module),
        kind_diagnostics: collect_syntax_kind_diagnostics(module, &trait_signatures, &aliases),
        macro_decl_diagnostics: check_syntax_macro_decl_signatures(module),
        trait_decl_diagnostics,
        trait_impl_coherence_diagnostics,
        trait_impl_signature_diagnostics,
        receiver_methods: collect_syntax_receiver_method_dispatch_signatures_with_imports(
            module,
            resolved,
            &alias_names,
            &imported_names,
            &imported_aliases,
            &local_aliases,
        ),
        function_signatures: collect_syntax_function_signatures(
            module,
            &alias_names,
            &imported_names,
            &imported_aliases,
            &local_aliases,
        ),
        constructor_signatures: collect_syntax_constructor_signatures(
            module,
            &alias_names,
            &imported_names,
            &imported_aliases,
            &aliases,
        ),
        struct_fields,
        struct_schemes,
        struct_field_visibility,
        template_schemes: collect_syntax_template_schemes(module, &alias_names),
        syntax_function_module: module,
        trait_signatures,
        trait_method_calls,
    };
    timings.mark("callable-environment");
    diagnostics.extend(receiver_method_diagnostics);
    diagnostics.extend(type_check_syntax_module_with_inputs(resolved, inputs));
    timings.mark("callable-checks");

    diagnostics
}

mod core_const_termination;
mod interface_contract;
pub(crate) use interface_contract::check_module_interface_contract;
pub(crate) mod core_expr_lowering;
mod core_expr_proof;
pub(crate) mod core_interface;
pub(crate) mod core_intrinsic_lowering;
mod core_lowering;
mod core_pattern_lowering;
mod core_proof;

pub(crate) use core_const_termination::core_const_function_termination_evidence;
pub(crate) use core_intrinsic_lowering::core_intrinsic_is_pure;
pub use core_intrinsic_lowering::core_primitive_intrinsic_return_type;
pub use core_lowering::{lower_resolved_module_to_core, lower_syntax_module_output_to_core};
pub use core_sql_lowering::sql_query_core_expr_from_syntax;

#[cfg(test)]
pub(crate) use core_expr_proof::{
    constructor_chain_proof_coverage_policy, core_expr_is_lean_modeled, core_expr_proof_coverage,
    remote_call_is_promoted_to_lean_covered, remote_call_proof_coverage_policy,
};
#[cfg(test)]
pub(crate) use core_intrinsic_lowering::{
    core_io_effect_set, core_pure_effect_set, core_receiver_mutation_effect_set,
};
#[cfg(test)]
pub(crate) use core_pattern_lowering::{core_pattern_from_syntax, core_pattern_proof_coverage};
#[cfg(test)]
pub(crate) use core_proof::metadata::{
    core_module_proof_readiness, core_proof_readiness, CoreProofCoverageCounts,
    CoreTypePayloadCounts,
};

/// Expands struct inclusion into explicit child fields.
///
/// Inputs:
/// - `module`: mutable syntax-output module whose struct declarations may
///   contain `includes` parent names.
/// - `resolved`: resolved module context used to read imported parent struct
///   fields from module interfaces.
///
/// Output:
/// - Diagnostics for invalid parent references or inherited-field conflicts.
///
/// Transformation:
/// - Validates the `includes` clauses with the same rules as formal
///   typechecking, then prepends fields from local or imported parent structs
///   to each child struct.
fn expand_syntax_struct_includes(
    module: &mut SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> Vec<Diagnostic> {
    struct_includes::expand_syntax_struct_includes(module, resolved)
}

/// Runs the syntax-output include-expansion validation phase.
///
/// Inputs:
/// - `module`: compiler-facing syntax output to validate.
/// - `resolved`: resolved module context containing imported type names.
///
/// Output:
/// - A tuple containing the expanded syntax-output module and one diagnostic per
///   include validation or expansion failure.
///
/// Transformation:
/// - Validates struct includes clauses against visible struct names and copies
///   fields from local or imported parent structs into child structs.
pub fn expand_syntax_includes(
    mut module: SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> (SyntaxModuleOutput, Vec<Diagnostic>) {
    let diagnostics = expand_syntax_struct_includes(&mut module, resolved);
    (module, diagnostics)
}

/// Infers one expression type in the context of a syntax-output module.
///
/// Inputs:
/// - `expression`: expression node to infer.
/// - `module`: syntax-output module supplying local declarations and imports.
/// - `resolved`: resolver output supplying imported interfaces and symbols.
///
/// Output:
/// - Pair of inferred type and diagnostics collected while checking the module
///   and the expression itself.
///
/// Transformation:
/// - Reuses the same signature/import/conformance collection path as full
///   module typechecking, then builds an expression context and infers the
///   requested node with an empty local environment.
pub fn infer_syntax_expression_type(
    expression: &SyntaxExprOutput,
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
) -> (Type, Vec<Diagnostic>) {
    let mut diagnostics = type_check_syntax_module_output(module, resolved);

    let imported_aliases = imported_type_aliases(resolved);
    let imported_names = imported_type_names_for_module(module, resolved);
    let local_aliases = collect_qualified_syntax_type_aliases(module, &imported_names);
    let mut aliases = imported_aliases.clone();
    aliases.extend(local_aliases.clone());
    let mut alias_names = collect_syntax_type_names(module);
    alias_names.extend(imported_aliases.keys().cloned());
    alias_names.extend(resolved.imported_types.keys().cloned());
    alias_names.extend(collect_syntax_alias_extra_names(module));
    let trait_signatures = collect_syntax_trait_signatures(module, resolved);
    let trait_method_calls =
        collect_syntax_trait_method_calls(module, &alias_names, &trait_signatures, resolved);
    let function_signatures = collect_syntax_function_signatures(
        module,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &local_aliases,
    );
    let constructor_signatures = collect_syntax_constructor_signatures(
        module,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &aliases,
    );
    let struct_environment = TypeResolutionEnvironment {
        alias_names: &alias_names,
        imported_type_names: &imported_names,
        imported_type_aliases: &imported_aliases,
        local_aliases: &local_aliases,
    };
    let mut struct_fields = collect_imported_struct_fields(resolved, &alias_names);
    struct_fields.extend(collect_syntax_struct_fields(module, struct_environment));
    let struct_schemes = collect_syntax_struct_schemes(module, struct_environment);
    let mut struct_field_visibility = collect_imported_struct_field_visibility(resolved);
    struct_field_visibility.extend(collect_syntax_struct_field_visibility(module));
    let receiver_methods = collect_syntax_receiver_method_dispatch_signatures_with_imports(
        module,
        resolved,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &local_aliases,
    );
    let template_schemes = collect_syntax_template_schemes(module, &alias_names);
    let import_maps = collect_syntax_import_maps(module, &resolved.interface_map);
    let imported_type_names = imported_type_names_for_module(module, resolved);
    let constructor_aliases = imported_type_names.clone();
    let trait_bound_impl_type_args = collect_trait_bound_impl_type_args(&trait_method_calls);
    let negative_trait_impl_type_args =
        collect_visible_negative_trait_impl_type_args(module, resolved, &alias_names);
    let trait_lookup_cache = RefCell::new(TraitLookupCache::default());
    let fresh_type_var_floor = enclosing_type_var_floor(&function_signatures, &struct_fields);
    let next_inference_var = std::cell::Cell::new(fresh_type_var_floor);
    let expr_ctx = ExprInferContext {
        fresh_type_var_floor,
        next_inference_var: &next_inference_var,
        current_module: &resolved.name,
        database_schema: None,
        local_fns: &resolved.function_symbols,
        signatures: &function_signatures,
        interface_map: &resolved.interface_map,
        module_aliases: &import_maps.module_aliases,
        file_imports: &import_maps.file_imports,
        markdown_imports: &import_maps.markdown_imports,
        function_imports: &import_maps.function_imports,
        imported_type_names: &imported_type_names,
        imported_traits: &resolved.imported_traits,
        constructor_aliases: &constructor_aliases,
        constructors: &constructor_signatures,
        templates: &template_schemes,
        aliases: &aliases,
        struct_fields: &struct_fields,
        struct_schemes: &struct_schemes,
        struct_field_visibility: &struct_field_visibility,
        receiver_methods: &receiver_methods,
        trait_method_calls: &trait_method_calls,
        trait_bound_impl_type_args: &trait_bound_impl_type_args,
        negative_trait_impl_type_args: &negative_trait_impl_type_args,
        trait_signatures: &trait_signatures,
        alias_names: &alias_names,
        current_bounds: &[],
        current_type_parameters: &HashMap::new(),
        current_constructor_target: None,
        trait_lookup_cache: &trait_lookup_cache,
        effectful_calls: EffectfulCallFacts::default(),
    };

    let locals = HashMap::new();
    let mut subst = HashMap::new();
    let mut expression_errors = Vec::new();
    let ty = infer_syntax_expr(
        expression,
        &locals,
        &expr_ctx,
        &mut subst,
        &mut expression_errors,
    );

    diagnostics.extend(
        expression_errors
            .into_iter()
            .map(|message| expression_error_to_diagnostic(message, Span::new(0, 0))),
    );

    (
        apply_subst(&expand_type_aliases(&ty, &aliases), &subst),
        diagnostics,
    )
}

#[cfg(test)]
mod expression_test;

#[cfg(test)]
mod binary_layout_test;

#[cfg(test)]
mod comprehension_generator_test;

#[cfg(test)]
mod comprehension_guard_result_test;

#[cfg(test)]
mod import_test;

#[cfg(test)]
mod qualified_field_access_test;

#[cfg(test)]
mod core_lowering_test;

#[cfg(test)]
mod core_expr_test;

#[cfg(test)]
mod core_control_flow_test;

#[cfg(test)]
mod core_intrinsic_test;

#[cfg(test)]
mod core_intrinsic_memory_test;
#[cfg(test)]
mod core_intrinsic_process_test;

#[cfg(test)]
mod constructor_test;

#[cfg(test)]
mod adversarial_test;
#[cfg(test)]
mod diagnostic_test;
#[cfg(test)]
mod implication_test;
#[cfg(test)]
mod let_else_test;
#[cfg(test)]
mod macro_test;

#[cfg(test)]
mod pattern_test;

#[cfg(test)]
mod record_nominality_test;

#[cfg(test)]
mod primitive_test;

#[cfg(test)]
mod purity_function_value_test;
#[cfg(test)]
mod purity_imported_receiver_test;
#[cfg(test)]
mod purity_resolved_effect_test;
#[cfg(test)]
mod purity_test;
#[cfg(test)]
mod purity_trait_call_test;
#[cfg(test)]
mod receiver_method_test;
#[cfg(test)]
mod shape_purity_test;
#[cfg(test)]
mod sql_database_schema_test;
#[cfg(test)]
mod sql_forms_test;
#[cfg(test)]
mod sql_parameter_type_test;
#[cfg(test)]
mod sql_row_descriptor_test;
#[cfg(test)]
mod std_contract_test;
#[cfg(test)]
mod string_interpolation_test;
#[cfg(test)]
mod struct_test;
#[cfg(test)]
mod test_support;

#[cfg(test)]
mod trait_test;

#[cfg(test)]
mod trait_negative_test;

#[cfg(test)]
mod type_model_test;
