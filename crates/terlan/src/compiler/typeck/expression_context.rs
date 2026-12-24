//! Shared declaration environment for isolated expression and clause inference.
use super::*;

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

    let normalized = crate::terlan_hir::normalize_trait_parameters(module, &resolved.interface_map);
    let ty = with_module_context(&normalized, resolved, |expr_ctx| {
        let locals = HashMap::new();
        let mut subst = HashMap::new();
        let mut expression_errors = Vec::new();
        let ty = infer_syntax_expr(
            expression,
            &locals,
            expr_ctx,
            &mut subst,
            &mut expression_errors,
        );

        diagnostics.extend(
            expression_errors
                .into_iter()
                .map(|message| expression_error_to_diagnostic(message, Span::new(0, 0))),
        );

        apply_subst(&expand_type_aliases(&ty, expr_ctx.aliases), &subst)
    });
    (ty, diagnostics)
}

pub(super) fn with_module_context<R>(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    inspect: impl FnOnce(&ExprInferContext<'_>) -> R,
) -> R {
    let ModuleTypeAliases {
        receivers,
        imported_names,
        imported_aliases,
        local_aliases,
        aliases,
    } = ModuleTypeAliases::collect(module, resolved, None);
    let alias_names = visible_type_names(
        collect_syntax_type_names(module),
        resolved,
        &imported_aliases,
    );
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
    let StructEnvironment {
        struct_fields,
        struct_schemes,
        struct_field_visibility,
    } = StructEnvironment::collect(module, resolved, struct_environment);
    let receiver_methods = collect_syntax_receiver_method_dispatch_signatures_with_imports(
        module,
        resolved,
        &alias_names,
        &imported_names,
        &imported_aliases,
        &local_aliases,
        receivers.as_deref(),
    );
    let template_schemes = collect_syntax_template_schemes(module, &alias_names);
    let import_maps = collect_syntax_import_maps(module, &resolved.interface_map);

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
        local_valued_unions: &local_valued_unions(module),
        sql_verifier: None,
        database_schema: None,
        call_arities: &crate::compiler::typeck::expression::CallArities::new(
            &resolved.function_symbols,
            &receiver_methods,
        ),
        local_fns: &resolved.function_symbols,
        signatures: &function_signatures,
        contracts: &crate::compiler::typeck::imported_contracts::Contracts::new(
            &resolved.interface_map,
            &aliases,
        ),
        interface_map: &resolved.interface_map,
        module_aliases: &import_maps.module_aliases,
        file_imports: &import_maps.file_imports,
        markdown_imports: &import_maps.markdown_imports,
        function_imports: &import_maps.function_imports,
        imported_type_names: &imported_names,
        imported_traits: &resolved.imported_traits,
        constructor_aliases: &imported_names,
        opaque_representations: &opaque_representations(module, &aliases),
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
        rigid_type_parameters: &HashMap::new(),
        command_body: None,
        argument_sources: None,
        current_constructor_target: None,
        trait_lookup_cache: &trait_lookup_cache,
        effectful_calls: EffectfulCallFacts::default(),
    };

    inspect(&expr_ctx)
}

/// Check a constant expression without introducing runtime declarations,
/// imports or effects. Overloads keep the same name/arity keys as in a module.
pub(super) fn with_const_context<R>(
    signatures: &HashMap<(String, usize), Vec<FunctionScheme>>,
    inspect: impl FnOnce(&ExprInferContext<'_>) -> R,
) -> R {
    let floor = enclosing_type_var_floor(signatures, &HashMap::new());
    inspect(&ExprInferContext {
        fresh_type_var_floor: floor,
        next_inference_var: &std::cell::Cell::new(floor),
        current_module: "",
        local_valued_unions: &HashMap::new(),
        sql_verifier: None,
        database_schema: None,
        call_arities: &Default::default(),
        local_fns: &HashMap::new(),
        signatures,
        contracts: &crate::compiler::typeck::imported_contracts::Contracts::new(
            &HashMap::new(),
            &HashMap::new(),
        ),
        interface_map: &HashMap::new(),
        module_aliases: &HashMap::new(),
        file_imports: &HashMap::new(),
        markdown_imports: &HashMap::new(),
        function_imports: &FunctionImports::default(),
        imported_type_names: &HashMap::new(),
        imported_traits: &HashMap::new(),
        constructor_aliases: &HashMap::new(),
        opaque_representations: &HashMap::new(),
        constructors: &HashMap::new(),
        templates: &HashMap::new(),
        aliases: &HashMap::new(),
        struct_fields: &HashMap::new(),
        struct_schemes: &HashMap::new(),
        struct_field_visibility: &HashMap::new(),
        receiver_methods: &HashMap::new(),
        trait_method_calls: &HashMap::new(),
        trait_bound_impl_type_args: &HashMap::new(),
        negative_trait_impl_type_args: &HashMap::new(),
        trait_signatures: &HashMap::new(),
        alias_names: &HashSet::new(),
        current_bounds: &[],
        current_type_parameters: &HashMap::new(),
        rigid_type_parameters: &HashMap::new(),
        command_body: None,
        argument_sources: None,
        current_constructor_target: None,
        trait_lookup_cache: &RefCell::new(TraitLookupCache::default()),
        effectful_calls: EffectfulCallFacts::default(),
    })
}

/// Implicit primitives and imported names must have the same meaning while
/// inferring a signature, checking its body and preparing dispatch for Core.
pub(super) fn visible_type_names(
    mut local: HashSet<String>,
    resolved: &ResolvedModule,
    imported: &HashMap<String, TypeAlias>,
) -> HashSet<String> {
    local.extend(imported.keys().cloned());
    local.extend(resolved.imported_types.keys().cloned());
    local.extend(primitive_type_names());
    local
}

pub(super) struct StructEnvironment {
    pub(super) struct_fields: HashMap<String, HashMap<String, Type>>,
    pub(super) struct_schemes: HashMap<String, StructScheme>,
    pub(super) struct_field_visibility: HashMap<String, HashMap<String, StructFieldVisibility>>,
}

impl StructEnvironment {
    pub(super) fn collect(
        module: &SyntaxModuleOutput,
        resolved: &ResolvedModule,
        environment: TypeResolutionEnvironment<'_>,
    ) -> Self {
        let mut struct_fields = collect_imported_struct_fields(
            resolved,
            environment.alias_names,
            environment.imported_type_aliases,
        );
        struct_fields.extend(collect_syntax_struct_fields(module, environment));
        let mut struct_schemes = collect_imported_struct_schemes(
            resolved,
            environment.alias_names,
            environment.imported_type_aliases,
        );
        struct_schemes.extend(collect_syntax_struct_schemes(module, environment));
        let mut struct_field_visibility = collect_imported_struct_field_visibility(resolved);
        struct_field_visibility.extend(collect_syntax_struct_field_visibility(module));
        Self {
            struct_fields,
            struct_schemes,
            struct_field_visibility,
        }
    }
}
