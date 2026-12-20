//! Fill the receiver argument of an implementation from its declared target.

use super::*;

mod header;
use header::{complete, resolve_header, Header};

/// In a named bound the subject plays the same role as the implementation
/// target. A colon inside an argument of a direct trait application is data.
fn normalize_bounds(
    bounds: &mut [String],
    owners: &OwnerScope<'_>,
    mut source: Option<(&mut Vec<Diagnostic>, Span)>,
) {
    for bound in bounds {
        let Some((subject, rhs)) = bound.split_once(':') else {
            continue;
        };
        let subject = subject.trim();
        if subject.contains('[') || !rhs.contains('[') {
            continue;
        }
        let Some(parts) = split_arguments(rhs, crate::terlan_syntax::TokenKind::Plus) else {
            continue;
        };
        let mut rewritten = Vec::new();
        let mut changed = false;
        for part in parts {
            let mut text = part.to_owned();
            if let Some((head, mut args)) = trait_application(part) {
                if let Some(owner) = owners.get(head) {
                    if args.len() + 1 == owner.arity {
                        complete(&mut text, subject, owners, None);
                        changed = true;
                    } else if args.len() == owner.arity {
                        if let Some((sink, span)) = &mut source {
                            let supplied = args.remove(owner.index);
                            let short = if args.is_empty() {
                                head.to_string()
                            } else {
                                format!("{head}[{}]", args.join(", "))
                            };
                            sink.push(Diagnostic{span:*span,message:format!("bound `{head}` takes its receiver from `{subject}`. Remove the explicit receiver argument `{supplied}` and use `{short}`")});
                        }
                    }
                }
            }
            rewritten.push(text);
        }
        if changed {
            *bound = format!("{subject}: {}", rewritten.join(" + "));
        }
    }
}

pub(super) fn declared_owner(
    payload: &SyntaxDeclarationPayload,
    inherited: &inheritance::Inherited,
) -> Option<Owner> {
    let SyntaxDeclarationPayload::Trait {
        name,
        params,
        methods,
        ..
    } = payload
    else {
        return None;
    };
    let receivers = methods
        .iter()
        .chain(inherited.get(name).into_iter().flatten())
        .filter(|method| method.has_receiver)
        .map(|method| {
            (
                method
                    .params
                    .first()
                    .map_or("", |p| p.annotation.text.as_str()),
                method.generic_params.as_slice(),
            )
        });
    Owner::from_receivers(params, receivers)
}

/// Keep imported names local without copying every trait for every module.
struct OwnerScope<'a> {
    declared: &'a HashMap<String, Owner>,
    local: HashMap<String, Owner>,
    module_aliases: HashMap<String, String>,
}

impl<'a> OwnerScope<'a> {
    fn new(declared: &'a HashMap<String, Owner>) -> Self {
        Self {
            declared,
            local: HashMap::new(),
            module_aliases: HashMap::new(),
        }
    }

    /// Resolve the trait head only. Arguments and the owner are still
    /// written in the implementing module's scope.
    fn qualify_head(&self, reference: &mut String) {
        let Some((alias, tail)) = reference.split_once('.') else {
            return;
        };
        if let Some(module) = self.module_aliases.get(alias) {
            *reference = format!("{module}.{tail}");
        }
    }

    fn get(&self, name: &str) -> Option<&Owner> {
        self.local.get(name).or_else(|| self.declared.get(name))
    }
}

fn visible_owners<'a>(
    module: &SyntaxModuleOutput,
    catalog: &'a HashMap<String, Owner>,
    inherited: &inheritance::Inherited,
) -> OwnerScope<'a> {
    let mut owners = OwnerScope::new(catalog);
    if module.declarations.iter().any(|decl| match &decl.payload {
        SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } => trait_ref.text.contains('.'),
        SyntaxDeclarationPayload::Type { implements, .. }
        | SyntaxDeclarationPayload::Struct { implements, .. } => implements
            .iter()
            .any(|reference| reference.text.contains('.')),
        _ => false,
    }) {
        super::super::imported_type_refs::for_each_module_alias(module, |prefix, canonical| {
            owners.module_aliases.insert(prefix.to_owned(), canonical);
        });
    }
    for (local, canonical) in
        super::super::imported_type_refs::collect_syntax_imported_type_refs(module)
    {
        if let Some(owner) = owners.get(&canonical).copied() {
            owners.local.insert(local, owner);
        }
    }
    for decl in &module.declarations {
        if let SyntaxDeclarationPayload::Trait { name, .. } = &decl.payload {
            owners.local.remove(name);
            if let Some(owner) = declared_owner(&decl.payload, inherited) {
                owners.local.insert(name.clone(), owner);
            }
        }
    }
    owners
}

/// Validate receiver syntax before interface normalization erases whether
/// the owner was supplied explicitly. Inspect public signatures only.
pub(crate) fn dependency_receiver_diagnostics<'a>(
    sources: impl Iterator<Item = &'a SyntaxModuleOutput> + Clone,
) -> Vec<(usize, Diagnostic)> {
    let mut catalog = HashMap::new();
    for module in sources.clone() {
        let inherited = &inheritance::collect(module, None);
        for decl in &module.declarations {
            if let SyntaxDeclarationPayload::Trait {
                name,
                is_public: true,
                ..
            } = &decl.payload
            {
                if let Some(owner) = declared_owner(&decl.payload, inherited) {
                    catalog.insert(public_type_path(&module.module_name, name), owner);
                    catalog.insert(format!("{}.{name}", module.module_name), owner);
                }
            }
        }
    }
    let mut errors = Vec::new();
    for (index, module) in sources.enumerate() {
        let owners = visible_owners(module, &catalog, &inheritance::collect(module, None));
        let mut diagnostics = Vec::new();
        for decl in &module.declarations {
            match &decl.payload {
                SyntaxDeclarationPayload::TraitImpl {
                    trait_ref,
                    for_type,
                    generic_params,
                    is_public: true,
                    is_negative: false,
                    ..
                } => {
                    resolve_header(
                        &mut trait_ref.clone(),
                        &for_type.text,
                        Header::For(generic_params),
                        &owners,
                        Some(&mut diagnostics),
                    );
                }
                SyntaxDeclarationPayload::Type {
                    name,
                    params,
                    implements,
                    is_public: true,
                    ..
                }
                | SyntaxDeclarationPayload::Struct {
                    name,
                    generic_params: params,
                    implements,
                    is_public: true,
                    ..
                } if !implements.is_empty() => {
                    let target = declared_generic_type_text(name, params);
                    for reference in implements {
                        resolve_header(
                            &mut reference.clone(),
                            &target,
                            Header::Implements,
                            &owners,
                            Some(&mut diagnostics),
                        );
                    }
                }
                SyntaxDeclarationPayload::Function {
                    generic_bounds,
                    is_public: true,
                    ..
                }
                | SyntaxDeclarationPayload::Method {
                    generic_bounds,
                    is_public: true,
                    ..
                } if !generic_bounds.is_empty() => {
                    normalize_bounds(
                        &mut generic_bounds.clone(),
                        &owners,
                        Some((&mut diagnostics, decl.span.into())),
                    );
                }
                _ => {}
            }
        }
        errors.extend(diagnostics.into_iter().map(|d| (index, d)));
    }
    errors
}

pub(super) fn normalize_declarations(
    module: &mut SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
    inherited: &inheritance::Inherited,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
) {
    if !module.declarations.iter().any(|decl| match &decl.payload {
        SyntaxDeclarationPayload::TraitImpl { .. } => true,
        SyntaxDeclarationPayload::Type { implements, .. }
        | SyntaxDeclarationPayload::Struct { implements, .. } => !implements.is_empty(),
        SyntaxDeclarationPayload::Function { generic_bounds, .. }
        | SyntaxDeclarationPayload::Method { generic_bounds, .. } => !generic_bounds.is_empty(),
        SyntaxDeclarationPayload::Trait { methods, .. } => methods
            .iter()
            .any(|method| !method.generic_bounds.is_empty()),
        _ => false,
    }) {
        return;
    }
    let declarations = super::owner::catalog(interfaces.values());
    let owners = visible_owners(module, &declarations, inherited);
    for decl in &mut module.declarations {
        let mut resolve_bounds = |bounds: &mut [String], span: Span| {
            normalize_bounds(
                bounds,
                &owners,
                diagnostics.as_deref_mut().map(|sink| (sink, span)),
            )
        };
        match &mut decl.payload {
            SyntaxDeclarationPayload::Function { generic_bounds, .. }
            | SyntaxDeclarationPayload::Method { generic_bounds, .. } => {
                resolve_bounds(generic_bounds, decl.span.into())
            }
            SyntaxDeclarationPayload::Trait { methods, .. } => {
                for method in methods {
                    resolve_bounds(&mut method.generic_bounds, method.span.into());
                }
            }
            SyntaxDeclarationPayload::Type {
                name,
                params,
                implements,
                ..
            }
            | SyntaxDeclarationPayload::Struct {
                name,
                generic_params: params,
                implements,
                ..
            } if !implements.is_empty() => {
                let target = declared_generic_type_text(name, params);
                for reference in implements {
                    resolve_header(
                        reference,
                        &target,
                        Header::Implements,
                        &owners,
                        diagnostics.as_deref_mut(),
                    );
                }
            }
            SyntaxDeclarationPayload::TraitImpl { methods, .. } => {
                for method in methods {
                    resolve_bounds(&mut method.generic_bounds, method.span.into());
                }
            }
            _ => {}
        }
        if let SyntaxDeclarationPayload::TraitImpl {
            trait_ref,
            for_type,
            is_negative,
            generic_params,
            ..
        } = &mut decl.payload
        {
            if *is_negative {
                owners.qualify_head(&mut trait_ref.text);
            } else {
                resolve_header(
                    trait_ref,
                    &for_type.text,
                    Header::For(generic_params),
                    &owners,
                    diagnostics.as_deref_mut(),
                );
            }
        }
    }
}

/// An implementation can be read from a provider before its trait is loaded.
/// Reconstruct the full application once both interfaces are available.
pub(super) fn normalize_interfaces(interfaces: &mut HashMap<String, ModuleInterface>) {
    let owners = super::owner::catalog(interfaces.values());
    for interface in interfaces.values_mut() {
        let mut visible = OwnerScope::new(&owners);
        for (name, signature) in &interface.traits {
            if let Some(owner) = Owner::from_interface(signature) {
                visible.local.insert(name.clone(), owner);
            }
        }
        for function in interface
            .functions
            .values_mut()
            .chain(interface.function_overloads.values_mut().flatten())
        {
            normalize_bounds(&mut function.generic_bounds, &visible, None);
        }
        for method in interface
            .traits
            .values_mut()
            .flat_map(|signature| signature.methods.values_mut())
        {
            normalize_bounds(&mut method.generic_bounds, &visible, None);
        }
        for conformance in &mut interface.trait_conformances {
            if conformance.is_negative {
                continue;
            }
            complete(
                &mut conformance.trait_ref,
                &conformance.for_type,
                &visible,
                None,
            );
        }
    }
}
