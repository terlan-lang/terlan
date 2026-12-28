#[path = "trait_conformance/receiver_methods.rs"]
mod receiver_methods;
use receiver_methods::{
    check_declared_implements_method, receiver_owner_type_name_from_text, DeclaredMethodConformance,
};

use super::*;

mod impls;
mod method_contract;
use method_contract::{mutability_mismatch, original_contract, MethodScope};
mod syntax;

use impls::{check_parsed_trait_impl_signature, TraitImplSignatureContext};
pub(super) use syntax::{
    check_syntax_macro_decl_signatures, check_syntax_public_constructor_return_visibility,
    collect_syntax_kind_diagnostics,
};

/// Validates trait declaration identity and inheritance references.
///
/// Inputs:
/// - `module`: syntax-output module containing trait declarations.
/// - `trait_map`: known local/imported trait signatures keyed by local trait
///   name.
///
/// Output:
/// - Diagnostics for duplicate trait names, duplicate method names, unknown
///   super traits, malformed super trait references, and super-trait arity
///   mismatches.
///
/// Transformation:
/// - Checks declaration-local uniqueness, then resolves each declared
///   super-trait reference against the trait signature map without generating
///   any conformance facts.
pub(super) fn check_syntax_trait_decls(
    module: &SyntaxModuleOutput,
    trait_map: &HashMap<String, ParsedTraitSignature>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut trait_names = HashSet::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Trait { name, methods, .. } = &declaration.payload else {
            continue;
        };

        if !trait_names.insert(name.clone()) {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: format!("duplicate trait declaration `{}`", name),
                severity: DiagSeverity::Error,
            });
        }

        let mut method_names = HashSet::new();
        for method in methods {
            if !method_names.insert(method.name.clone()) {
                diagnostics.push(Diagnostic {
                    span: method.span.into(),
                    message: format!("duplicate method `{}` in trait {}", method.name, name),
                    severity: DiagSeverity::Error,
                });
            }
        }

        let Some(trait_signature) = trait_map.get(name) else {
            continue;
        };

        for super_trait_text in &trait_signature.super_traits {
            let Some(super_trait) = parse_trait_instance_from_text(super_trait_text) else {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "unable to parse super trait `{}` in declaration of `{}`",
                        super_trait_text, name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            };

            let Some(super_signature) = trait_map.get(&super_trait.name) else {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "unknown super trait `{}` in declaration of `{}`",
                        super_trait.name, name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            };

            if super_trait.type_args.len() != super_signature.type_params.len() {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "super trait `{}` expects {} type parameter(s), found {}",
                        super_trait.name,
                        super_signature.type_params.len(),
                        super_trait.type_args.len()
                    ),
                    severity: DiagSeverity::Error,
                });
            }
        }
    }
    diagnostics
}

/// Collects local struct fields by struct name.
///
/// Inputs:
/// - `module`: syntax-output module containing source declarations.
///
/// Output:
/// - Map from local struct name to its declared field list.
///
/// Transformation:
/// - Scans only local `struct` declarations and clones their fields so derive
///   expansion can borrow the module mutably without aliasing source fields.
pub(super) fn collect_local_syntax_struct_fields(
    module: &SyntaxModuleOutput,
) -> HashMap<String, Vec<SyntaxStructFieldOutput>> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Struct { name, fields, .. } => {
                Some((name.clone(), fields.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Validate parent visibility before expanding any fields. Only an imported
/// type with published struct fields can supply a parent.
pub(super) fn check_syntax_struct_includes(
    module: &SyntaxModuleOutput,
    imports: &HashMap<String, ImportedItem>,
    interfaces: &HashMap<String, ModuleInterface>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    if !has_struct_includes(module) {
        return diagnostics;
    }
    let local_structs = module
        .declarations
        .iter()
        .filter_map(|declaration| match &declaration.payload {
            SyntaxDeclarationPayload::Struct { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect::<HashSet<_>>();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Struct { name, includes, .. } = &declaration.payload else {
            continue;
        };

        let mut seen = HashSet::new();
        for parent_name in includes {
            if parent_name.contains('[') {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "included struct `{}` in declaration of struct `{}` must be a struct name, not a trait or generic instance",
                        parent_name, name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            }

            if parent_name == name {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!("struct `{}` cannot include itself", name),
                    severity: DiagSeverity::Error,
                });
                continue;
            }

            if !seen.insert(parent_name.clone()) {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "duplicate included struct `{}` in declaration of struct `{}`",
                        parent_name, name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            }

            let visible = local_structs.contains(parent_name.as_str())
                || imports.get(parent_name).is_some_and(|item| {
                    interfaces.get(&item.source_module).is_some_and(|provider| {
                        provider.struct_fields.contains_key(&item.source_name)
                    })
                });
            if !visible {
                diagnostics.push(Diagnostic {
                    span: declaration.span.into(),
                    message: format!(
                        "unknown included struct `{}` in declaration of struct `{}`",
                        parent_name, name
                    ),
                    severity: DiagSeverity::Error,
                });
            }
        }
    }

    diagnostics
}

/// Validates declaration-site `implements` conformance obligations.
///
/// Inputs:
/// - `module`: compiler-facing syntax output containing type, struct, trait,
///   and receiver-method declarations.
/// - `trait_map`: known local/imported trait signatures keyed by local trait
///   name.
///
/// Output:
/// - Diagnostics for malformed, unknown, duplicate, arity-mismatched, or
///   unsatisfied `implements` entries.
///
/// Transformation:
/// - Treats each `implements TraitRef` entry as a conformance obligation for
///   the declaring type, substitutes trait type parameters with the provided
///   type arguments, and checks required trait methods against receiver methods
///   declared on that type. Trait methods with default bodies are considered
///   satisfied when no receiver method is present.
pub(super) fn check_syntax_declared_implements(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    trait_map: &HashMap<String, ParsedTraitSignature>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let imported_type_refs = conformance_type_text_refs(module, imported_type_names);
    let mut receiver_methods = collect_syntax_receiver_method_signatures(module);
    for signature in receiver_methods.values_mut() {
        signature.params.iter_mut().for_each(|parameter| {
            *parameter = crate::terlan_hir::qualify_syntax_type_text_with_binders(
                parameter,
                &imported_type_refs,
                &signature.generic_params,
            );
        });
        signature.return_type = crate::terlan_hir::qualify_syntax_type_text_with_binders(
            &signature.return_type,
            &imported_type_refs,
            &signature.generic_params,
        );
    }
    let mut inheritance_cache: HashMap<String, Option<HashMap<String, TraitMethodSignature>>> =
        HashMap::new();

    for declaration in &module.declarations {
        let Some((type_name, type_params, implements)) = syntax_declared_implements(declaration)
        else {
            continue;
        };
        let implemented_type = declared_type_text(type_name, type_params);

        let mut seen = HashSet::new();
        for trait_ref in implements {
            if rejected_trait_reference(resolved, trait_ref) {
                continue;
            }
            let Some(mut implemented_trait) = parse_trait_instance_from_text(&trait_ref.text)
            else {
                diagnostics.push(Diagnostic {
                    span: trait_ref.span.into(),
                    message: format!(
                        "unable to parse implemented trait `{}` in declaration of `{}`",
                        trait_ref.text, type_name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            };
            implemented_trait.type_args = implemented_trait
                .type_args
                .iter()
                .map(|argument| {
                    crate::terlan_hir::qualify_syntax_type_text_with_binders(
                        argument,
                        &imported_type_refs,
                        type_params,
                    )
                })
                .collect();

            let implement_key =
                trait_instance_key(&implemented_trait).unwrap_or_else(|| trait_ref.text.clone());
            if !seen.insert(implement_key.clone()) {
                diagnostics.push(Diagnostic {
                    span: trait_ref.span.into(),
                    message: format!(
                        "duplicate implemented trait `{}` in declaration of `{}`",
                        implement_key, type_name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            }

            let Some(signature) = trait_map.get(&implemented_trait.name) else {
                diagnostics.push(Diagnostic {
                    span: trait_ref.span.into(),
                    message: format!(
                        "unknown implemented trait `{}` in declaration of `{}`",
                        implemented_trait.name, type_name
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            };

            if implemented_trait.type_args.len() != signature.type_params.len() {
                diagnostics.push(Diagnostic {
                    span: trait_ref.span.into(),
                    message: format!(
                        "implemented trait `{}` expects {} type parameter(s), found {}",
                        implemented_trait.name,
                        signature.type_params.len(),
                        implemented_trait.type_args.len()
                    ),
                    severity: DiagSeverity::Error,
                });
                continue;
            }

            let methods = collect_trait_methods_with_inheritance(
                trait_map,
                &implemented_trait.name,
                &mut inheritance_cache,
                &mut HashSet::new(),
            )
            .unwrap_or_default();

            for (method_name, expected_method) in methods {
                check_declared_implements_method(
                    DeclaredMethodConformance {
                        resolved,
                        type_name: &implemented_type,
                        type_params,
                        implemented_trait: &implemented_trait,
                        trait_signature: signature,
                        method_name: &method_name,
                        expected_method: &expected_method,
                        receiver_method: receiver_methods
                            .get(&(implemented_type.clone(), method_name.clone())),
                        imported_type_refs: &imported_type_refs,
                        fallback_span: trait_ref.span.into(),
                    },
                    &mut diagnostics,
                );
            }
        }
    }

    diagnostics
}

/// Validates coherence for structured source-level trait conformance.
///
/// Inputs:
/// - `module`: syntax-output module containing declaration-site `implements`
///   and explicit `impl Trait for Type` declarations.
///
/// Output:
/// - Diagnostics for duplicate conformance keys across declaration-site and
///   explicit adapter forms.
///
/// Transformation:
/// - Converts both conformance syntaxes into stable `TraitRef for Type` keys
///   and reports repeated keys. This enforces the greenfield rule that a type
///   must not declare `implements Trait[...]` and also provide an explicit
///   adapter impl for the same pair.
pub(super) fn check_syntax_trait_impl_coherence(
    module: &SyntaxModuleOutput,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut seen: HashMap<String, Span> = HashMap::new();
    let imported_type_refs = conformance_type_text_refs(module, imported_type_names);

    for (key, span) in collect_syntax_positive_trait_impl_keys(module, &imported_type_refs) {
        if let Some(previous) = seen.get(&key) {
            diagnostics.push(Diagnostic {
                span,
                message: format!(
                    "coherent impl conflict for `{}`: duplicate visible conformance (first seen at {:?})",
                    key, previous
                ),
                severity: DiagSeverity::Error,
            });
        } else {
            seen.insert(key, span);
        }
    }

    diagnostics
}

/// Collects canonical keys for every positive source-level conformance.
fn collect_syntax_positive_trait_impl_keys(
    module: &SyntaxModuleOutput,
    imported_type_refs: &HashMap<String, String>,
) -> Vec<(String, Span)> {
    let mut keys = Vec::new();
    for declaration in &module.declarations {
        if let Some((type_name, type_params, implements)) = syntax_declared_implements(declaration)
        {
            let implemented_type = declared_type_text(type_name, type_params);
            for trait_ref in implements {
                let trait_ref_text = crate::terlan_hir::qualify_syntax_type_text_with_binders(
                    &trait_ref.text,
                    imported_type_refs,
                    type_params,
                );
                let for_type_text = crate::terlan_hir::qualify_syntax_type_text_with_binders(
                    &implemented_type,
                    imported_type_refs,
                    type_params,
                );
                let Some(target) = parse_trait_instance_from_text(&trait_ref_text) else {
                    continue;
                };
                let Some(key) = syntax_trait_impl_key(&target, &for_type_text) else {
                    continue;
                };
                keys.push((key, trait_ref.span.into()));
            }
            continue;
        }

        let SyntaxDeclarationPayload::TraitImpl {
            trait_ref,
            generic_params,
            for_type,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let trait_ref = crate::terlan_hir::qualify_syntax_type_text_with_binders(
            &trait_ref.text,
            imported_type_refs,
            generic_params,
        );
        let for_type = crate::terlan_hir::qualify_syntax_type_text_with_binders(
            &for_type.text,
            imported_type_refs,
            generic_params,
        );
        let Some(target) = parse_trait_instance_from_text(&trait_ref) else {
            continue;
        };
        let Some(key) = syntax_trait_impl_key(&target, &for_type) else {
            continue;
        };
        keys.push((key, declaration.span.into()));
    }
    keys
}

fn rejected_trait_reference(resolved: &ResolvedModule, reference: &SyntaxTypeOutput) -> bool {
    let span: Span = reference.span.into();
    resolved.invalid_trait_headers.contains(&span)
}

/// Validates structured explicit `impl Trait for Type` method signatures.
///
/// Inputs:
/// - `module`: syntax-output module to scan for explicit trait impl blocks.
/// - `trait_map`: known local/imported trait signatures keyed by local trait
///   name.
///
/// Output:
/// - Diagnostics for unknown traits, trait arity mismatches, duplicate impl
///   methods, undeclared impl methods, missing required methods, and parameter
///   or return-type mismatches.
///
/// Transformation:
/// - Converts each structured impl payload into a parsed conformance summary,
///   specializes trait type parameters with the impl's type arguments, and
///   compares the adapter methods against inherited trait requirements.
pub(super) fn check_syntax_trait_impl_signatures(
    module: &SyntaxModuleOutput,
    resolved: &ResolvedModule,
    trait_map: &HashMap<String, ParsedTraitSignature>,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
    alias_names: &HashSet<String>,
    aliases: &HashMap<String, TypeAlias>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut inheritance_cache: HashMap<String, Option<HashMap<String, TraitMethodSignature>>> =
        HashMap::new();
    let imported_type_refs = conformance_type_text_refs(module, imported_type_names);
    // An interface can expand the primary type to its full nominal identity,
    // while an alias body still uses the local name. The public spelling
    // omits the repeated module leaf, so it cannot identify the owner by itself.
    let mut local_types = HashMap::new();
    for name in collect_syntax_type_names(module) {
        let identity = QualifiedTypeName {
            module: Some(module.module_name.clone()),
            name: name.clone(),
        };
        if module.module_name.rsplit('.').next() == Some(name.as_str()) {
            local_types.insert(module.module_name.clone(), identity.clone());
        }
        local_types.insert(name, identity);
    }

    let mut names = None;
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::TraitImpl {
            for_type,
            trait_ref,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        // An invalid source header cannot be checked as a completed
        // internal trait application. Its implicit owner is still absent.
        if rejected_trait_reference(resolved, trait_ref) {
            continue;
        }
        let Some(mut impl_decl) = syntax_trait_impl_to_parsed(declaration, &imported_type_refs)
        else {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: "unable to parse trait impl declaration".to_string(),
                severity: DiagSeverity::Error,
            });
            continue;
        };

        let names =
            names.get_or_insert_with(|| interface_contract::signature_type_names(module, resolved));
        // Both the target and independent trait arguments may bind variables.
        for head in [for_type, trait_ref] {
            impl_decl
                .generic_params
                .extend(interface_contract::receiver_parameters(
                    &head.text,
                    names,
                    &impl_decl.generic_params,
                ));
        }
        check_parsed_trait_impl_signature(
            &impl_decl,
            declaration.span.into(),
            TraitImplSignatureContext {
                resolved,
                names,
                trait_map,
                alias_names,
                aliases,
                type_refs: &imported_type_refs,
                local_types: &local_types,
                require_implementation: module.source_kind
                    != crate::terlan_syntax::SyntaxSourceKind::Interface,
            },
            &mut inheritance_cache,
            &mut diagnostics,
        );
    }

    diagnostics
}

/// Builds a stable conformance key for syntax-output trait impl checks.
///
/// Inputs:
/// - `target`: parsed trait instance such as `Show[User]`.
/// - `for_type`: source type that owns the explicit or declaration-site
///   conformance.
///
/// Output:
/// - `Some("Trait[Args] for Type")` when the trait name is non-empty.
/// - `None` for malformed trait instances.
///
/// Transformation:
/// - Reuses the existing trait-instance key and appends normalized owner type
///   text for coherence checks.
fn syntax_trait_impl_key(target: &ParsedTraitInstance, for_type: &str) -> Option<String> {
    trait_instance_key(target)
        .map(|trait_key| format!("{} for {}", trait_key, normalize_trait_type_text(for_type)))
}

/// Converts resolver-owned imported type identities into text qualification targets.
pub(super) fn imported_type_text_refs(
    imported_type_names: &HashMap<String, QualifiedTypeName>,
) -> HashMap<String, String> {
    let primitive_names = primitive_type_names();
    imported_type_names
        .iter()
        .filter(|(local_name, _)| !primitive_names.contains(*local_name))
        .map(|(local_name, qualified)| {
            (
                local_name.clone(),
                qualified.module.as_deref().map_or_else(
                    || qualified.name.clone(),
                    |module| crate::terlan_hir::public_type_path(module, &qualified.name),
                ),
            )
        })
        .collect()
}

/// Builds the canonical type-name surface used by source conformance checks.
///
/// Imported and locally declared types must use the same provider-qualified
/// identity. Otherwise a trait method that spells its result as
/// `module.Type[T]` rejects an implementation returning the equivalent local
/// `Type[T]`.
fn conformance_type_text_refs(
    module: &SyntaxModuleOutput,
    imported_type_names: &HashMap<String, QualifiedTypeName>,
) -> HashMap<String, String> {
    let mut refs = imported_type_text_refs(imported_type_names);
    for name in collect_syntax_type_names(module) {
        refs.insert(
            name.clone(),
            crate::terlan_hir::public_type_path(&module.module_name, &name),
        );
    }
    refs
}

/// Returns a declaration's type name and `implements` list when present.
///
/// Inputs:
/// - `declaration`: syntax-output declaration to inspect.
///
/// Output:
/// - `Some((type_name, implements))` for type/struct declarations with one or
///   more `implements` entries.
/// - `None` for declarations without declaration-site conformance obligations.
///
/// Transformation:
/// - Abstracts over type aliases and structs so conformance validation can use
///   one path for both declaration forms.
pub(super) fn syntax_declared_implements(
    declaration: &SyntaxDeclarationOutput,
) -> Option<(&str, &[String], &[SyntaxTypeOutput])> {
    match &declaration.payload {
        SyntaxDeclarationPayload::Type {
            name,
            params,
            implements,
            ..
        } if !implements.is_empty() => {
            Some((name.as_str(), params.as_slice(), implements.as_slice()))
        }
        SyntaxDeclarationPayload::Struct {
            name,
            generic_params,
            implements,
            ..
        } if !implements.is_empty() => Some((
            name.as_str(),
            generic_params.as_slice(),
            implements.as_slice(),
        )),
        _ => None,
    }
}

/// Renders a declaration owner with its generic parameter identities.
pub(super) fn declared_type_text(type_name: &str, type_params: &[String]) -> String {
    if type_params.is_empty() {
        return type_name.to_string();
    }
    let params = type_params
        .iter()
        .map(|param| normalize_type_param_name(param))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{type_name}[{params}]")
}

/// Validates local receiver-method declaration identity and ownership.
///
/// Inputs:
/// - `module`: syntax-output module to inspect.
/// - `local_type_names`: type and struct names declared in the same module.
///
/// Output:
/// - Diagnostics for unsupported mutable receiver return declarations,
///   duplicate receiver-method identities, and receiver methods declared
///   outside the receiver type's owner module.
///
/// Transformation:
/// - Checks the source-level receiver annotation head without expanding aliases.
///   Mutable receiver methods may expose `Unit` for command-style rebinding or
///   the receiver type for fluent rebinding; other result types need the later
///   paired-result ABI. A method identity is `(receiver type text, method name,
///   non-receiver arity)`. Local declarations own local type/struct receiver
///   heads; the `std.core.String` module is the primitive declaration site for
///   the compiler-known `String` receiver surface.
pub(super) fn check_syntax_receiver_methods(
    module: &SyntaxModuleOutput,
    local_type_names: &HashSet<String>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut seen: HashMap<(String, String, usize), Span> = HashMap::new();

    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Method {
            receiver,
            name,
            params,
            return_type,
            ..
        } = &declaration.payload
        else {
            continue;
        };

        let receiver_text = normalize_trait_type_text(&receiver.annotation.text);
        let return_text = normalize_trait_type_text(&return_type.text);
        if receiver.is_mutable
            && !is_unit_type_text(&return_type.text)
            && return_text != receiver_text
        {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: format!(
                    "mutable receiver method `{}` for `{}` may return Unit or `{}`; result type `{}` needs the paired mutable receiver result ABI",
                    name,
                    receiver.annotation.text,
                    receiver_text,
                    return_type.text
                ),
                severity: DiagSeverity::Error,
            });
        }

        let key = (receiver_text.clone(), name.clone(), params.len());
        if let Some(previous) = seen.get(&key) {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: format!(
                    "duplicate receiver method `{}` for `{}` / {} (first seen at {:?})",
                    name,
                    receiver_text,
                    params.len(),
                    previous
                ),
                severity: DiagSeverity::Error,
            });
        } else {
            seen.insert(key, declaration.span.into());
        }

        let Some(receiver_head) = receiver_owner_type_name_from_text(&receiver_text) else {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: format!(
                    "receiver method `{}` must use an owned named receiver type, found `{}`",
                    name, receiver_text
                ),
                severity: DiagSeverity::Error,
            });
            continue;
        };

        let primitive_owner = matches!(
            (module.module_name.as_str(), receiver_head.as_str()),
            ("std.core.Bool", "Bool")
                | ("std.core.Atom", "Atom")
                | ("std.core.Int", "Int")
                | ("std.core.Float", "Float")
                | ("std.core.String", "String")
                | ("std.core.Unit", "Unit")
        );
        if !(local_type_names.contains(&receiver_head) || primitive_owner) {
            diagnostics.push(Diagnostic {
                span: declaration.span.into(),
                message: format!(
                    "receiver method `{}` for `{}` must be declared in the defining module of `{}`",
                    name, receiver_text, receiver_head
                ),
                severity: DiagSeverity::Error,
            });
        }
    }

    diagnostics
}

/// Convert implementation declarations into checker summaries.
pub(crate) fn syntax_trait_impl_to_parsed(
    declaration: &SyntaxDeclarationOutput,
    imported_type_refs: &HashMap<String, String>,
) -> Option<ParsedTraitImpl> {
    let SyntaxDeclarationPayload::TraitImpl {
        trait_ref,
        generic_params,
        for_type,
        methods,
        ..
    } = &declaration.payload
    else {
        return None;
    };

    let trait_ref = crate::terlan_hir::qualify_syntax_type_text_with_binders(
        &trait_ref.text,
        imported_type_refs,
        generic_params,
    );
    let for_type = crate::terlan_hir::qualify_syntax_type_text_with_binders(
        &for_type.text,
        imported_type_refs,
        generic_params,
    );
    let target = parse_trait_instance_from_text(&trait_ref)?;
    Some(ParsedTraitImpl {
        target,
        generic_params: generic_params.clone(),
        for_type: Some(normalize_trait_type_text(&for_type)),
        methods: methods
            .iter()
            .map(|method| syntax_impl_method_signature(method, imported_type_refs, generic_params))
            .collect(),
    })
}

/// Drops impl method bodies into the signature shape used by conformance checks.
fn syntax_impl_method_signature(
    method: &SyntaxImplMethodOutput,
    imported_type_refs: &HashMap<String, String>,
    generic_params: &[String],
) -> ParsedMethodSignature {
    let binders = generic_params
        .iter()
        .chain(&method.generic_params)
        .cloned()
        .collect::<Vec<_>>();
    let generic_params = &binders;
    ParsedMethodSignature {
        generic_params: method.generic_params.clone(),
        generic_bounds: method.generic_bounds.clone(),
        name: method.name.clone(),
        has_receiver: method.has_receiver,
        params: method
            .params
            .iter()
            .map(|param| {
                normalize_trait_type_text(
                    &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                        &param.annotation.text,
                        imported_type_refs,
                        generic_params,
                    ),
                )
            })
            .collect(),
        mutable_params: method.params.iter().map(|param| param.is_mutable).collect(),
        return_type: normalize_trait_type_text(
            &crate::terlan_hir::qualify_syntax_type_text_with_binders(
                &method.return_type.text,
                imported_type_refs,
                generic_params,
            ),
        ),
        span: method.span.into(),
    }
}
