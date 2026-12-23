use super::*;

/// Lowers resolver interface-map keys into deterministic CoreIR imports.
///
/// Inputs:
/// - `resolved`: resolver artifact containing the visible interface map.
///
/// Output:
/// - Sorted Core import summaries.
///
/// Transformation:
/// - Converts module names into backend-neutral Core import records without
///   preserving backend or filesystem details.
pub(crate) fn lower_core_imports(resolved: &ResolvedModule) -> Vec<CoreImport> {
    let mut imports = resolved
        .interface_map
        .keys()
        .filter(|module| *module != &resolved.name)
        .map(|module| CoreImport {
            module: module.clone(),
            kind: CoreImportKind::Module,
        })
        .collect::<Vec<_>>();
    imports.sort_by(|left, right| left.module.cmp(&right.module));
    imports
}

/// Lowers public interface members into deterministic CoreIR exports.
///
/// Inputs:
/// - `interface`: module interface produced by resolution/typechecking.
///
/// Output:
/// - Sorted Core export summaries.
///
/// Transformation:
/// - Records public functions, public types, and public constructors as
///   backend-independent export summaries.
pub(crate) fn lower_core_exports(interface: &ModuleInterface) -> Vec<CoreExport> {
    let mut exports = Vec::new();
    exports.extend(
        interface
            .functions
            .iter()
            .filter(|&((_name, _arity), signature)| signature.public)
            .map(|((name, arity), _signature)| CoreExport {
                name: name.clone(),
                kind: CoreExportKind::Function { arity: *arity },
            }),
    );
    exports.extend(interface.public_types.iter().map(|name| CoreExport {
        name: name.clone(),
        kind: CoreExportKind::Type,
    }));
    exports.extend(
        interface
            .constructors
            .iter()
            .flat_map(|(name, signatures)| {
                signatures
                    .iter()
                    .filter(|&signature| signature.public)
                    .map(|signature| CoreExport {
                        name: name.clone(),
                        kind: CoreExportKind::Constructor {
                            min_arity: signature.min_arity,
                        },
                    })
            }),
    );
    exports.sort_by(|left, right| {
        let left_key = core_export_sort_key(left);
        let right_key = core_export_sort_key(right);
        left_key.cmp(&right_key)
    });
    exports
}

/// Builds a deterministic sort key for a Core export.
///
/// Inputs:
/// - `export`: Core export summary.
///
/// Output:
/// - Stable string key.
///
/// Transformation:
/// - Combines export kind, name, and arity-like data into a sortable identity.
fn core_export_sort_key(export: &CoreExport) -> String {
    match export.kind {
        CoreExportKind::Function { arity } => format!("function:{}:{}", export.name, arity),
        CoreExportKind::Type => format!("type:{}", export.name),
        CoreExportKind::Constructor { min_arity } => {
            format!("constructor:{}:{}", export.name, min_arity)
        }
    }
}

/// Lowers interface type declarations into deterministic CoreIR type summaries.
///
/// Inputs:
/// - `interface`: module interface produced by resolution/typechecking.
///
/// Output:
/// - Sorted Core type declarations.
///
/// Transformation:
/// - Preserves type visibility, type parameters, textual type body summary,
///   and an optional typed CoreType body when the declaration body is already
///   representable by the current CoreType model.
pub(crate) fn lower_core_types(interface: &ModuleInterface) -> Vec<CoreTypeDecl> {
    let mut names = interface
        .public_types
        .iter()
        .chain(interface.private_types.iter())
        .chain(interface.opaque_types.iter())
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let visibility = if interface.opaque_types.contains(&name) {
                CoreVisibility::Opaque
            } else if interface.public_types.contains(&name) {
                CoreVisibility::Public
            } else {
                CoreVisibility::Private
            };
            let body = interface
                .type_bodies
                .get(&name)
                .cloned()
                .unwrap_or_default();
            let core_body = match interface.valued_unions.get(&name) {
                Some(union) => valued_union_type(&interface.module, &name, &union.representation),
                None => core_type_from_body_variants(&body),
            };
            CoreTypeDecl {
                params: interface
                    .type_params
                    .get(&name)
                    .cloned()
                    .unwrap_or_default(),
                body,
                core_body,
                name,
                visibility,
            }
        })
        .collect()
}

fn valued_union_type(module: &str, name: &str, representation: &str) -> Option<CoreType> {
    Some(CoreType::ValuedUnion {
        owner: format!("{module}.{name}"),
        representation: Box::new(core_type_from_text(representation)?),
    })
}

pub(crate) struct LocalTypeRepresentation {
    pub params: Vec<String>,
    pub body: Option<CoreType>,
    pub opaque: bool,
}

/// The exported interface intentionally omits private type representations.
/// Restore them from the owner's syntax without making them importable.
pub(crate) fn core_syntax_type_representations(
    module: &SyntaxModuleOutput,
) -> HashMap<String, LocalTypeRepresentation> {
    module
        .declarations
        .iter()
        .filter_map(|declaration| {
            let (name, params, body, opaque) = match &declaration.payload {
                SyntaxDeclarationPayload::Type {
                    name,
                    params,
                    is_opaque,
                    representation,
                    variants,
                    ..
                } => {
                    let body = match representation {
                        Some(representation) => {
                            valued_union_type(&module.module_name, name, &representation.text)
                        }
                        None => {
                            let variants = variants
                                .iter()
                                .map(|variant| variant.text.clone())
                                .collect::<Vec<_>>();
                            core_type_from_body_variants(&variants)
                        }
                    };
                    (name, params, body, *is_opaque)
                }
                SyntaxDeclarationPayload::Struct {
                    name,
                    generic_params,
                    fields,
                    ..
                } => {
                    let body =
                        core_type_from_syntax_struct_fields(name, fields).map(|(_, body)| body);
                    (name, generic_params, body, false)
                }
                _ => return None,
            };
            Some((
                name.clone(),
                LocalTypeRepresentation {
                    params: params.clone(),
                    body,
                    opaque,
                },
            ))
        })
        .collect()
}

/// Converts one syntax-output struct declaration into a typed Core struct body.
///
/// Inputs:
/// - `name`: local struct type name.
/// - `fields`: syntax-output struct fields with source type annotations.
///
/// Output:
/// - `Some((name, CoreType::Struct))` when every field annotation is
///   representable by the current CoreType model.
/// - `None` when any field still requires unsupported type lowering.
///
/// Transformation:
/// - Preserves field order, lowers annotation text into backend-neutral
///   CoreType payloads, and avoids encoding runtime struct construction.
fn core_type_from_syntax_struct_fields(
    name: &str,
    fields: &[SyntaxStructFieldOutput],
) -> Option<(String, CoreType)> {
    fields
        .iter()
        .map(|field| {
            core_type_from_text(&field.annotation.text).map(|ty| CoreStructTypeField {
                name: field.name.clone(),
                ty,
                is_private: field.is_private,
            })
        })
        .collect::<Option<Vec<_>>>()
        .map(|fields| {
            (
                name.to_string(),
                CoreType::Struct {
                    name: name.to_string(),
                    fields: fields.into(),
                },
            )
        })
}

/// Reuse the provider's type names for every overload. The written
/// declaration remains available for exact links to source syntax.
pub(super) fn interface_parameters(
    interface: &ModuleInterface,
) -> impl Fn(&crate::terlan_hir::FunctionSignature) -> Vec<String> + '_ {
    let names = std::cell::OnceCell::new();
    move |signature| {
        if signature.receiver_method {
            super::interface_contract::signature_parameters(
                signature,
                names.get_or_init(|| interface_type_names(interface)),
            )
        } else {
            signature.generic_params.clone()
        }
    }
}

/// Lowers interface function signatures into deterministic CoreIR functions.
///
/// Inputs:
/// - `interface`: module interface produced by resolution/typechecking.
///
/// Output:
/// - Sorted Core function summaries.
///
/// Transformation:
/// - Converts function signature metadata into typed Core parameter and return
///   summaries without lowering to any backend call form.
pub(crate) fn lower_core_functions(interface: &ModuleInterface) -> Vec<CoreFunction> {
    let parameters = interface_parameters(interface);
    let lower = |(name, arity): &(String, usize),
                 signature: &crate::terlan_hir::FunctionSignature| {
        let generic_params = parameters(signature);
        let generic_bounds =
            core_generic_bounds_from_texts(&signature.generic_bounds, &generic_params)?;
        Some(CoreFunction {
            receiver_method: signature.receiver_method,
            receiver_mutable: signature.receiver_mutable,
            receiver_command: signature.receiver_mutable
                && super::declarations::is_unit_type_text(&signature.return_type),
            trait_method: None,
            source: None,
            name: name.clone(),
            arity: *arity,
            public: signature.public,
            generic_params,
            generic_bounds,
            native_operation: None,
            params: signature
                .params
                .iter()
                .map(|param| CoreParam {
                    name: param.name.clone(),
                    ty: param.annotation.clone(),
                    core_ty: core_type_from_text(&param.annotation),
                })
                .collect(),
            return_type: signature.return_type.clone(),
            core_return_type: core_type_from_text(&signature.return_type),
            clauses: Vec::new(),
        })
    };
    let mut functions = interface
        .function_overloads
        .iter()
        .flat_map(|(key, signatures)| {
            signatures
                .iter()
                .filter_map(move |signature| lower(key, signature))
        })
        .collect::<Vec<_>>();
    if functions.is_empty() {
        functions = interface
            .functions
            .iter()
            .filter_map(|(key, signature)| lower(key, signature))
            .collect();
    }
    functions.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.arity.cmp(&right.arity))
            .then_with(|| {
                left.params
                    .iter()
                    .map(|param| param.ty.as_str())
                    .cmp(right.params.iter().map(|param| param.ty.as_str()))
            })
    });
    functions.dedup_by(|left, right| {
        left.name == right.name
            && left.arity == right.arity
            && left
                .params
                .iter()
                .map(|param| &param.ty)
                .eq(right.params.iter().map(|param| &param.ty))
    });
    functions
}

/// Lowers interface constructor signatures into deterministic CoreIR
/// constructors.
///
/// Inputs:
/// - `interface`: module interface produced by resolution/typechecking.
///
/// Output:
/// - Sorted Core constructor summaries.
///
/// Transformation:
/// - Converts constructor signatures into semantic constructor declarations
///   without committing to tuple, atom, record, or backend layout encoding.
pub(crate) fn lower_core_constructors(interface: &ModuleInterface) -> Vec<CoreConstructorDecl> {
    let physical_atoms = interface
        .type_bodies
        .iter()
        .filter_map(|(name, bodies)| {
            let [body] = bodies.as_slice() else {
                return None;
            };
            match core_type_from_text(body)? {
                CoreType::AtomLiteral(atom) => Some((name.clone(), atom)),
                _ => None,
            }
        })
        .collect::<HashMap<_, _>>();
    let mut constructors = interface
        .constructors
        .iter()
        .flat_map(|(name, signatures)| {
            let physical_atoms = &physical_atoms;
            signatures
                .iter()
                .enumerate()
                .map(move |(index, signature)| {
                    let params = signature
                        .params
                        .iter()
                        .map(|param| CoreParam {
                            name: param.name.clone(),
                            ty: param.annotation.clone(),
                            core_ty: core_type_from_text(&param.annotation),
                        })
                        .collect::<Vec<_>>();
                    let mut physical_body =
                        crate::terlan_syntax::parse_expr_as_syntax_output(&signature.body)
                            .ok()
                            .and_then(|body| {
                                super::core_expr_lowering::core_expr_from_syntax(&body)
                            });
                    if let Some(body) = &mut physical_body {
                        super::core_lowering::canonicalize_physical_atom(
                            body,
                            &params,
                            physical_atoms,
                        );
                    }
                    CoreConstructorDecl {
                        implementation: Some(CoreConstructorImplementation {
                            function: format!("$constructor_{name}_{index}"),
                            generic_params: signature.type_params.clone(),
                            defaults: signature
                                .params
                                .iter()
                                .enumerate()
                                .map(|(parameter, param)| {
                                    param.default.as_ref().map(|_| {
                                        format!("$constructor_{name}_{index}_default_{parameter}")
                                    })
                                })
                                .collect(),
                        }),
                        physical_body,
                        name: name.clone(),
                        public: signature.public,
                        min_arity: signature.min_arity,
                        params,
                        vararg: signature.vararg.as_ref().map(|param| CoreParam {
                            name: param.name.clone(),
                            ty: param.annotation.clone(),
                            core_ty: core_type_from_text(&param.annotation),
                        }),
                        return_type: signature.return_type.clone(),
                        core_return_type: core_type_from_text(&signature.return_type),
                    }
                })
        })
        .collect::<Vec<_>>();
    constructors.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.min_arity.cmp(&right.min_arity))
    });
    constructors
}
