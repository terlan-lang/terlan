use super::*;

/// Visible aliases and qualified type names used to parse declarations.
#[derive(Debug, Clone, Copy)]
pub(super) struct TypeResolutionEnvironment<'a> {
    pub(super) alias_names: &'a HashSet<String>,
    pub(super) imported_type_names: &'a HashMap<String, QualifiedTypeName>,
    pub(super) imported_type_aliases: &'a HashMap<String, TypeAlias>,
    pub(super) local_aliases: &'a HashMap<String, TypeAlias>,
}

mod struct_schemes;
pub(super) use struct_schemes::{collect_imported_struct_schemes, collect_syntax_struct_schemes};
#[cfg(test)]
mod test;

/// Collects callable signatures declared by syntax output.
///
/// Inputs:
/// - `module`: syntax-output module containing callable declarations.
/// - `alias_names`: visible type names used while parsing annotations.
/// - `imported_type_names`, `imported_type_aliases`, and `local_aliases`:
///   imported/local type context used to expand aliases and qualify selected
///   imports.
///
/// Output:
/// - Function scheme candidate map keyed by source function name and arity.
///
/// Transformation:
/// - Lowers callable declaration signatures into
///   the shared `FunctionScheme` model consumed by declaration checking and
///   expression inference.
pub(super) fn collect_syntax_function_signatures(
    module: &SyntaxModuleOutput,
    alias_names: &HashSet<String>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
    imported_type_aliases: &HashMap<String, TypeAlias>,
    local_aliases: &HashMap<String, TypeAlias>,
) -> HashMap<(String, usize), Vec<FunctionScheme>> {
    let mut map = HashMap::new();

    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Function {
            name,
            generic_params,
            params,
            return_type,
            generic_bounds,
            ..
        } = &declaration.payload
        {
            let Some(scheme) = function_decl_to_scheme(
                &params
                    .iter()
                    .map(|param| param.annotation.text.clone())
                    .collect::<Vec<_>>(),
                &return_type.text,
                generic_params,
                generic_bounds,
                TypeResolutionEnvironment {
                    alias_names,
                    imported_type_names,
                    imported_type_aliases,
                    local_aliases,
                },
            ) else {
                continue;
            };
            call_observations::register_local(
                &module.module_name,
                name,
                declaration.span.into(),
                &scheme,
            );
            map.entry((name.clone(), params.len()))
                .or_insert_with(Vec::new)
                .push(scheme);
        }
    }

    map
}

/// Lowers one callable type signature into a typechecker function scheme.
///
/// Inputs:
/// - `param_annotations`: source type annotations for callable parameters.
/// - `return_annotation`: source return type annotation.
/// - `generic_params`: declared callable generic parameter texts.
/// - `generic_bounds`: source generic constraint strings.
/// - `alias_names`, `imported_type_names`, `imported_type_aliases`, and
///   `local_aliases`: visible type context used for parsing, alias expansion,
///   and imported-name qualification.
///
/// Output:
/// - Parsed function scheme containing parameter types, return type, and
///   instantiated generic bounds.
///
/// Transformation:
/// - Parses annotations, preserves imported nominal references, expands other
///   aliases, qualifies selected imported type names, and lowers constraints
///   into `FunctionBound` values.
pub(super) fn function_decl_to_scheme(
    param_annotations: &[String],
    return_annotation: &str,
    generic_params: &[String],
    generic_bounds: &[String],
    environment: TypeResolutionEnvironment<'_>,
) -> Option<FunctionScheme> {
    function_decl_with_binders(
        param_annotations,
        return_annotation,
        generic_params,
        generic_bounds,
        environment,
    )
    .map(|(scheme, _)| scheme)
}

/// Retain names introduced by receiver and argument annotations for use in
/// the body. They do not add explicit type parameters to the public scheme.
pub(super) fn function_decl_with_binders(
    param_annotations: &[String],
    return_annotation: &str,
    generic_params: &[String],
    generic_bounds: &[String],
    environment: TypeResolutionEnvironment<'_>,
) -> Option<(FunctionScheme, HashMap<String, TypeVarId>)> {
    let TypeResolutionEnvironment {
        alias_names,
        imported_type_names,
        imported_type_aliases,
        local_aliases,
    } = environment;
    let mut vars = HashMap::new();
    let mut next_var: TypeVarId = 0;
    for param in generic_params {
        vars.insert(normalize_type_param_name(param), next_var);
        next_var += 1;
    }

    let mut params = param_annotations
        .iter()
        .map(|annotation| {
            let parsed = parse_type_expr(annotation, alias_names, &mut vars, &mut next_var)?;
            let parsed = expand_imported_aliases_except_named(
                &parsed,
                imported_type_aliases,
                imported_type_names,
                local_aliases,
            );
            Some(qualify_type_names(&parsed, imported_type_names))
        })
        .collect::<Option<Vec<_>>>()?;
    let ret = parse_type_expr(return_annotation, alias_names, &mut vars, &mut next_var)?;
    let ret = expand_imported_aliases_except_named(
        &ret,
        imported_type_aliases,
        imported_type_names,
        local_aliases,
    );
    let mut ret = qualify_type_names(&ret, imported_type_names);

    // Only a declaration has enough scope to distinguish the HTML fragment
    // shorthand from a local opaque type, an import or an explicit binder.
    // Parsing symbols in isolation must leave their owner names unresolved.
    if let Some(&id) = vars.get("Html").filter(|&&id| id >= generic_params.len()) {
        vars.remove("Html");
        let fragment = Type::Named {
            module: None,
            name: "Html".into(),
            args: vec![Type::Dynamic],
        };
        let mapping = HashMap::from([(id, fragment)]);
        for param in &mut params {
            *param = type_system::substitute_type_vars(param, &mapping);
        }
        ret = type_system::substitute_type_vars(&ret, &mapping);
    }

    let mut parsed_bounds = parse_generic_bounds(generic_bounds, &vars, alias_names)?;
    parsed_bounds.extend(parse_structural_implication_bounds(
        generic_params,
        &vars,
        alias_names,
    )?);
    let bounds = parsed_bounds
        .into_iter()
        .map(|bound| FunctionBound {
            trait_name: bound.trait_name,
            trait_args: bound
                .trait_args
                .into_iter()
                .map(|arg| {
                    let arg = expand_imported_aliases_except_named(
                        &arg,
                        imported_type_aliases,
                        imported_type_names,
                        local_aliases,
                    );
                    qualify_type_names(&arg, imported_type_names)
                })
                .collect(),
        })
        .collect();

    Some((
        FunctionScheme {
            skip_inference: Vec::new(),
            params,
            ret,
            generic_params: generic_params.to_vec(),
            bounds,
        },
        vars,
    ))
}

/// Parses structural implications carried by generic parameter declarations.
///
/// Structural evidence uses the ordinary function-bound pipeline internally,
/// but its reserved bound name cannot collide with a source trait. The first
/// argument is the constrained type variable and the second is its required
/// closed field shape or qualified upper bound.
pub(super) fn parse_structural_implication_bounds(
    generic_params: &[String],
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<Vec<FunctionBound>> {
    generic_params
        .iter()
        .filter(|param| param.contains("=>"))
        .map(|param| {
            let (subject, target) = param.split_once("=>")?;
            let subject = normalize_type_param_name(subject);
            let subject = Type::Var(*vars.get(&subject)?);
            let mut shape_vars = vars.clone();
            let mut next_var = shape_vars.values().copied().max().map_or(0, |id| id + 1);
            let shape =
                parse_type_expr(target.trim(), alias_names, &mut shape_vars, &mut next_var)?;
            matches!(
                shape,
                Type::Map(_)
                    | Type::Named {
                        module: Some(_),
                        ..
                    }
            )
            .then_some(FunctionBound {
                trait_name: STRUCTURAL_IMPLICATION_BOUND.to_string(),
                trait_args: vec![subject, shape],
            })
        })
        .collect()
}

/// Parses source generic constraints into function bounds.
///
/// Inputs:
/// - `generic_bounds`: raw source bound strings from a callable declaration.
/// - `vars`: generic type variables visible in that declaration.
/// - `alias_names`: visible type names used while parsing bound arguments.
///
/// Output:
/// - Function-bound list that can be checked during callable body inference.
///
/// Transformation:
/// - Supports both `T: Trait` and direct trait-reference forms, splits
///   top-level `+` constraints, and fills omitted trait arguments with the
///   constrained type variable.
pub(super) fn parse_generic_bounds(
    generic_bounds: &[String],
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<Vec<FunctionBound>> {
    let mut bounds = Vec::new();
    for bound in generic_bounds {
        if let Some((left, right)) = bound.split_once(':') {
            let type_var = normalize_type_param_name(left.trim());
            let &type_var_id = vars.get(&type_var)?;

            let trait_expressions = split_top_level_plus(right.trim());
            if trait_expressions.is_empty() {
                return None;
            }
            for trait_expr in trait_expressions {
                let mut parsed_bound =
                    parse_function_bound_trait_ref(&trait_expr, vars, alias_names)?;
                if parsed_bound.trait_args.is_empty() {
                    parsed_bound.trait_args.push(Type::Var(type_var_id));
                }
                bounds.push(parsed_bound);
            }
            continue;
        }

        bounds.push(parse_function_bound_trait_ref(bound, vars, alias_names)?);
    }

    Some(bounds)
}

/// Converts one trait-reference constraint into a function bound.
///
/// Inputs:
/// - `trait_ref`: trait reference text such as `Eq[A]` or `Show[String]`.
/// - `vars`: generic type variables visible in the callable signature.
/// - `alias_names`: type aliases visible to type-expression parsing.
///
/// Output:
/// - `Some(FunctionBound)` when the trait reference parses and every type
///   argument can be converted to a typechecker `Type`.
/// - `None` when the reference is malformed or contains unsupported type
///   syntax.
///
/// Transformation:
/// - Parses the trait reference, preserves the trait name, and lowers type
///   arguments into semantic type payloads without attaching the bound to a
///   specific parameter name. This is the canonical `[Eq[A]]` constraint-list
///   path.
fn parse_function_bound_trait_ref(
    trait_ref: &str,
    vars: &HashMap<String, TypeVarId>,
    alias_names: &HashSet<String>,
) -> Option<FunctionBound> {
    let trait_instance = parse_trait_instance_from_text(trait_ref)?;
    let mut bound_arg_vars = vars.clone();
    let mut next_bound_arg_var = bound_arg_vars.len();
    let mut args = Vec::new();

    for raw_arg in &trait_instance.type_args {
        args.push(parse_type_expr(
            raw_arg,
            alias_names,
            &mut bound_arg_vars,
            &mut next_bound_arg_var,
        )?);
    }

    Some(FunctionBound {
        trait_name: trait_instance.name,
        trait_args: args,
    })
}

/// Expands imported aliases while preserving explicitly imported named types.
///
/// Inputs:
/// - `ty`: parsed type expression to normalize.
/// - `imported_aliases`: aliases exported by provider interfaces.
/// - `imported_names`: selected imported type names that should stay nominal.
/// - `local_aliases`: local aliases that can be expanded inside imported
///   nominal type arguments.
///
/// Output:
/// - Normalized type expression suitable for signature comparison.
///
/// Transformation:
/// - Recursively expands aliases in compound types, but leaves selected
///   imported opaque or identity-only types as named references so nominal
///   identity is not erased during type checking. Selected transparent aliases
///   expand to their structural body just like aliases loaded from checked
///   standard-library interfaces.
pub(super) fn expand_imported_aliases_except_named(
    ty: &Type,
    imported_aliases: &HashMap<String, TypeAlias>,
    imported_names: &HashMap<String, QualifiedTypeName>,
    local_aliases: &HashMap<String, TypeAlias>,
) -> Type {
    match ty {
        Type::Named { args, .. }
            if args.iter().any(|arg| {
                super::type_system::record_property_at::has_declared_record_shape(
                    &qualify_type_names(arg, imported_names),
                )
            }) && super::type_system::record_property_at::is_indexed_receiver(
                &expand_type_aliases(&qualify_type_names(ty, imported_names), imported_aliases),
            ) =>
        {
            // The receiver needs its named arguments to recover source record fields.
            ty.clone()
        }
        Type::Named { name, args, .. }
            if imported_names.contains_key(name)
                && imported_aliases
                    .get(name)
                    .is_none_or(|alias| alias.is_opaque) =>
        {
            let args = args
                .iter()
                .map(|arg| {
                    let arg = expand_type_aliases(arg, local_aliases);
                    expand_imported_aliases_except_named(
                        &arg,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    )
                })
                .collect();
            match ty {
                Type::Named { module, name, .. } => Type::Named {
                    module: module.clone(),
                    name: name.clone(),
                    args,
                },
                _ => ty.clone(),
            }
        }
        Type::List(inner) => Type::List(Box::new(expand_imported_aliases_except_named(
            inner,
            imported_aliases,
            imported_names,
            local_aliases,
        ))),
        Type::Tuple(items) => Type::Tuple(
            items
                .iter()
                .map(|item| {
                    expand_imported_aliases_except_named(
                        item,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    )
                })
                .collect(),
        ),
        Type::Union(items) => Type::Union(
            items
                .iter()
                .map(|item| {
                    expand_imported_aliases_except_named(
                        item,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    )
                })
                .collect(),
        ),
        Type::Map(fields) => Type::Map(
            fields
                .iter()
                .map(|field| MapFieldType {
                    key: field.key.clone(),
                    value: expand_imported_aliases_except_named(
                        &field.value,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    ),
                    required: field.required,
                    readonly: field.readonly,
                })
                .collect(),
        ),
        Type::Function { params, ret } => Type::Function {
            params: params
                .iter()
                .map(|param| {
                    expand_imported_aliases_except_named(
                        param,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    )
                })
                .collect(),
            ret: Box::new(expand_imported_aliases_except_named(
                ret,
                imported_aliases,
                imported_names,
                local_aliases,
            )),
        },
        Type::Callable {
            params,
            ret,
            effects,
        } => crate::terlan_typeck::types::callable_type(
            params
                .iter()
                .map(|param| {
                    expand_imported_aliases_except_named(
                        param,
                        imported_aliases,
                        imported_names,
                        local_aliases,
                    )
                })
                .collect(),
            expand_imported_aliases_except_named(
                ret,
                imported_aliases,
                imported_names,
                local_aliases,
            ),
            expand_imported_aliases_except_named(
                effects,
                imported_aliases,
                imported_names,
                local_aliases,
            ),
        ),
        Type::Array { size, elem } => Type::Array {
            size: *size,
            elem: Box::new(expand_imported_aliases_except_named(
                elem,
                imported_aliases,
                imported_names,
                local_aliases,
            )),
        },
        other => expand_type_aliases(other, imported_aliases),
    }
}

/// Collects constructor signatures declared by syntax output.
///
/// Inputs:
/// - `module`: syntax-output module containing constructor declarations.
/// - `alias_names`: visible type names used while parsing annotations.
/// - `imported_type_names`, `imported_type_aliases`, and `aliases`: visible
///   type context used for alias expansion and imported-name qualification.
///
/// Output:
/// - Constructor scheme map keyed by constructor name.
///
/// Transformation:
/// - Parses each constructor clause into fixed parameters, optional vararg
///   parameter, minimum arity, and qualified return type.
pub(super) fn collect_syntax_constructor_signatures(
    module: &SyntaxModuleOutput,
    alias_names: &HashSet<String>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
    imported_type_aliases: &HashMap<String, TypeAlias>,
    aliases: &HashMap<String, TypeAlias>,
) -> HashMap<String, Vec<ConstructorScheme>> {
    let mut out = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Constructor {
            name,
            params,
            clauses,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let schemes = clauses
            .iter()
            .map(|clause| {
                // Each clause owns its implicit trait witnesses. Only the
                // declared type parameters keep their positions across clauses.
                let mut vars = HashMap::new();
                let mut next_var: TypeVarId = 0;
                for param in params {
                    vars.insert(normalize_type_param_name(param), next_var);
                    next_var += 1;
                }
                let mut fixed_params = Vec::new();
                let mut param_names = Vec::new();
                let mut vararg = None;

                for param in &clause.params {
                    let parsed = parse_type_expr(
                        &param.annotation.text,
                        alias_names,
                        &mut vars,
                        &mut next_var,
                    )?;
                    let parsed = expand_type_aliases(&parsed, aliases);
                    let parsed = qualify_type_names(&parsed, imported_type_names);
                    if param.is_varargs {
                        vararg = Some(parsed);
                    } else {
                        param_names.push(param.name.clone());
                        fixed_params.push(parsed);
                    }
                }

                let ret = parse_type_expr(
                    &clause.return_type.text,
                    alias_names,
                    &mut vars,
                    &mut next_var,
                )?;
                let ret = expand_type_aliases(&ret, aliases);
                let ret = expand_type_aliases(&ret, imported_type_aliases);
                let ret = qualify_type_names(&ret, imported_type_names);

                let constraints = clause
                    .parameter_bounds
                    .iter()
                    .map(|(_, bound)| bound.clone())
                    .collect::<Vec<_>>();
                Some(ConstructorScheme {
                    bounds: parse_generic_bounds(&constraints, &vars, alias_names)?,
                    generic_params: params.clone(),
                    param_names,
                    fixed_params,
                    min_arity: clause
                        .params
                        .iter()
                        .filter(|param| !param.is_varargs && param.default.is_none())
                        .count(),
                    vararg,
                    ret,
                    coverage_template: constructor_coverage_template(
                        &clause.body,
                        &clause
                            .params
                            .iter()
                            .filter(|param| !param.is_varargs)
                            .map(|param| param.name.clone())
                            .collect::<Vec<_>>(),
                        aliases,
                    ),
                })
            })
            .collect::<Option<Vec<_>>>();
        let Some(schemes) = schemes else {
            continue;
        };

        out.insert(name.clone(), schemes);
    }

    out
}

/// Returns primitive source type names for type-expression parsing.
///
/// Inputs:
/// - No runtime inputs.
///
/// Output:
/// - Set of built-in source type names that should parse as concrete types
///   instead of generic variables.
///
/// Transformation:
/// - Materializes the primitive type namespace used by trait conformance,
///   function signature, and receiver-method parsing so std summaries such as
///   `Show[Int]` remain concrete when imported by user modules.
pub(super) fn primitive_type_names() -> HashSet<String> {
    ["Bool", "Float", "Int", "String", "Type", "Unit"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Collects local struct field types for expression checking.
///
/// Inputs:
/// - `module`: syntax-output module containing struct declarations.
/// - `alias_names`: visible type names used while parsing field annotations.
///
/// Output:
/// - Map from struct name to field-name/type mappings.
///
/// Transformation:
/// - Parses each declared struct field annotation into the typechecker model
///   and stores only type information needed by record construction and field
///   access checks.
pub(super) fn collect_syntax_struct_fields(
    module: &SyntaxModuleOutput,
    environment: TypeResolutionEnvironment<'_>,
) -> HashMap<String, HashMap<String, Type>> {
    let mut out = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Struct {
            name,
            generic_params,
            fields,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let mut vars = HashMap::new();
        let mut next_var: TypeVarId = 0;
        for param in generic_params {
            vars.insert(normalize_type_param_name(param), next_var);
            next_var += 1;
        }
        let field_types = fields
            .iter()
            .map(|field| {
                let ty = parse_type_expr(
                    &field.annotation.text,
                    environment.alias_names,
                    &mut vars,
                    &mut next_var,
                )?;
                let ty = expand_imported_aliases_except_named(
                    &ty,
                    environment.imported_type_aliases,
                    environment.imported_type_names,
                    environment.local_aliases,
                );
                let ty = qualify_type_names(&ty, environment.imported_type_names);
                Some((field.name.clone(), ty))
            })
            .collect::<Option<HashMap<_, _>>>();
        if let Some(field_types) = field_types {
            out.insert(name.clone(), field_types);
        }
    }

    out
}

/// Collects imported struct fields from resolved module interfaces.
///
/// Inputs:
/// - `resolved`: resolved module metadata with imported type names and loaded
///   provider interfaces.
/// - `alias_names`: visible type names used while parsing field annotations.
/// - `global_aliases`: imported aliases before local declarations are merged.
///
/// Output:
/// - Map from local imported type name to field-name/type mappings.
///
/// Transformation:
/// - Converts public interface struct field signatures back into the
///   typechecker field map so imported values support ordinary public field
///   access without loading provider source files.
pub(super) fn collect_imported_struct_fields(
    resolved: &ResolvedModule,
    alias_names: &HashSet<String>,
    global_aliases: &HashMap<String, TypeAlias>,
) -> HashMap<String, HashMap<String, Type>> {
    let mut out = HashMap::new();

    for (local_name, imported) in &resolved.imported_types {
        let Some(interface) = resolved.interface_map.get(&imported.source_module) else {
            continue;
        };
        let Some(fields) = interface.struct_fields.get(&imported.source_name) else {
            continue;
        };
        let mut provider_type_names = alias_names.clone();
        provider_type_names.extend(interface_type_names(interface));
        let provider_aliases = interface_type_aliases(interface);
        let qualified_names = interface_qualified_type_names(interface);

        let mut vars = HashMap::new();
        let mut next_var: TypeVarId = 0;
        for param in interface
            .type_params
            .get(&imported.source_name)
            .into_iter()
            .flatten()
        {
            vars.insert(normalize_type_param_name(param), next_var);
            next_var += 1;
        }
        let field_types = fields
            .iter()
            .map(|field| {
                let ty = parse_type_expr(
                    &field.annotation,
                    &provider_type_names,
                    &mut vars,
                    &mut next_var,
                )?;
                let ty = expand_type_aliases(&ty, &provider_aliases);
                let ty = qualify_type_names(&ty, &qualified_names);
                let ty = expand_type_aliases(&ty, global_aliases);
                Some((field.name.clone(), ty))
            })
            .collect::<Option<HashMap<_, _>>>();
        let Some(field_types) = field_types else {
            // A partial field map changes the provider's nominal contract.
            // Reject the complete imported struct instead of substituting
            // Dynamic for metadata that failed to parse.
            continue;
        };

        out.insert(local_name.clone(), field_types);
    }

    out
}

/// Collects struct field visibility declared by syntax output.
///
/// Inputs:
/// - `module`: syntax-output module containing top-level struct declarations.
///
/// Output:
/// - Map from struct name to field-name visibility metadata.
///
/// Transformation:
/// - Preserves only source visibility flags so expression checking can enforce
///   private-field access rules without changing inferred field types.
pub(super) fn collect_syntax_struct_field_visibility(
    module: &SyntaxModuleOutput,
) -> HashMap<String, HashMap<String, StructFieldVisibility>> {
    let mut out = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Struct { name, fields, .. } = &declaration.payload else {
            continue;
        };

        let field_visibility = fields
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    StructFieldVisibility {
                        is_private: field.is_private,
                    },
                )
            })
            .collect::<HashMap<_, _>>();

        out.insert(name.clone(), field_visibility);
    }

    out
}

/// Collects imported struct field visibility from resolved interfaces.
///
/// Inputs:
/// - `resolved`: resolved module metadata with imported type names and loaded
///   provider interfaces.
///
/// Output:
/// - Map from local imported type name to field-name visibility metadata.
///
/// Transformation:
/// - Preserves provider field privacy in the consumer module so cross-module
///   private access can be rejected during expression inference.
pub(super) fn collect_imported_struct_field_visibility(
    resolved: &ResolvedModule,
) -> HashMap<String, HashMap<String, StructFieldVisibility>> {
    let mut out = HashMap::new();

    for (local_name, imported) in &resolved.imported_types {
        let Some(interface) = resolved.interface_map.get(&imported.source_module) else {
            continue;
        };
        let Some(fields) = interface.struct_fields.get(&imported.source_name) else {
            continue;
        };

        let field_visibility = fields
            .iter()
            .map(|field| {
                (
                    field.name.clone(),
                    StructFieldVisibility {
                        is_private: field.is_private,
                    },
                )
            })
            .collect::<HashMap<_, _>>();

        out.insert(local_name.clone(), field_visibility);
    }

    out
}

/// Collects local source type names declared by a module.
///
/// Inputs:
/// - `module`: syntax-output module containing top-level declarations.
///
/// Output:
/// - Set of local type and struct names.
///
/// Transformation:
/// - Scans type and struct declarations only, producing the name surface used
///   by type parsing, receiver ownership checks, and imported alias merging.
pub(super) fn collect_syntax_type_names(module: &SyntaxModuleOutput) -> HashSet<String> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Type { name, .. }
            | SyntaxDeclarationPayload::Struct { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Collects template property schemes declared by syntax output.
///
/// Inputs:
/// - `module`: syntax-output module containing template declarations.
/// - `alias_names`: visible type names used while parsing prop annotations.
///
/// Output:
/// - Map from template name to parsed property type scheme.
///
/// Transformation:
/// - Parses each template prop annotation into the typechecker model while
///   preserving declaration order for generated positional template calls.
pub(super) fn collect_syntax_template_schemes(
    module: &SyntaxModuleOutput,
    alias_names: &HashSet<String>,
) -> HashMap<String, TemplateScheme> {
    let mut out = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Template { name, props, .. } = &declaration.payload else {
            continue;
        };

        let mut vars = HashMap::new();
        let mut next_var: TypeVarId = 0;
        let prop_order = props
            .iter()
            .map(|prop| prop.name.clone())
            .collect::<Vec<_>>();
        let prop_types = props
            .iter()
            .map(|prop| {
                let ty =
                    parse_type_expr(&prop.annotation.text, alias_names, &mut vars, &mut next_var)?;
                Some((
                    prop.name.clone(),
                    TemplatePropScheme {
                        ty,
                        default: prop.default.clone(),
                    },
                ))
            })
            .collect::<Option<HashMap<_, _>>>();
        let Some(prop_types) = prop_types else {
            continue;
        };

        out.insert(
            name.clone(),
            TemplateScheme {
                prop_order,
                props: prop_types,
            },
        );
    }

    out
}
