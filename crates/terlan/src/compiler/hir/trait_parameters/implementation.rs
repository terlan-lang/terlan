//! Fill the receiver argument of an implementation from its declared target.

use super::*;

/// A trait parameter is the owner only when all declared receivers identify
/// the same parameter. An associated function contributes no evidence.
#[derive(Clone, Copy)]
pub(super) struct Owner {
    pub(super) index: usize,
    pub(super) arity: usize,
}

impl Owner {
    fn from_receivers<'a>(
        params: &[String],
        receivers: impl Iterator<Item = (&'a str, &'a [String])>,
    ) -> Option<Self> {
        let mut index = None;
        for (name, generics) in receivers {
            let (head, arguments) =
                trait_application(name.trim()).unwrap_or((name.trim(), Vec::new()));
            if generics
                .iter()
                .any(|param| param.split('[').next().is_some_and(|id| id.trim() == head))
            {
                return None;
            }
            // C[T] identifies C[_], while List[T] cannot identify a parameter T.
            let position = params.iter().position(|param| {
                if arguments.is_empty() {
                    return param == head;
                }
                trait_application(param)
                    .is_some_and(|(id, slots)| id == head && slots.len() == arguments.len())
            })?;
            if index.is_some_and(|other| other != position) {
                return None;
            }
            index = Some(position);
        }
        Some(Self {
            index: index?,
            arity: params.len(),
        })
    }

    pub(super) fn from_interface(signature: &TraitSignature) -> Option<Self> {
        Self::from_receivers(
            &signature.type_params,
            signature
                .methods
                .values()
                .filter(|method| method.has_receiver)
                .map(|method| {
                    (
                        method.params.first().map_or("", |p| p.annotation.as_str()),
                        method.generic_params.as_slice(),
                    )
                }),
        )
    }
}

fn catalog(interfaces: &HashMap<String, ModuleInterface>) -> HashMap<String, Owner> {
    let mut owners = HashMap::new();
    for interface in interfaces.values() {
        for (name, signature) in &interface.traits {
            if let Some(owner) = Owner::from_interface(signature) {
                owners.insert(public_type_path(&interface.module, name), owner);
                owners.insert(format!("{}.{}", interface.module, name), owner);
            }
        }
    }
    // A child can consist entirely of inherited receivers. Project parent
    // positions through the written arguments, never through binder spelling.
    loop {
        let before = owners.len();
        for interface in interfaces.values() {
            for (name, signature) in &interface.traits {
                if signature.super_traits.is_empty()
                    || signature.methods.values().any(|m| m.has_receiver)
                {
                    continue;
                }
                let key = public_type_path(&interface.module, name);
                if owners.contains_key(&key) {
                    continue;
                }
                let Some(receivers) = signature
                    .super_traits
                    .iter()
                    .map(|reference| {
                        let (head, args) = trait_application(reference)?;
                        let parent = owners
                            .get(head)
                            .or_else(|| owners.get(&format!("{}.{head}", interface.module)))?;
                        args.get(parent.index).copied()
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                if let Some(owner) = Owner::from_receivers(
                    &signature.type_params,
                    receivers.into_iter().map(|ty| (ty, &[][..])),
                ) {
                    owners.insert(key, owner);
                    owners.insert(format!("{}.{name}", interface.module), owner);
                }
            }
        }
        if before == owners.len() {
            break;
        }
    }
    owners
}

/// Internal references include every trait argument. Inserting only when
/// exactly one is absent keeps repeated resolution of an interface idempotent.
fn complete(
    reference: &mut String,
    target: &str,
    owners: &OwnerScope<'_>,
    source: Option<(&mut Vec<Diagnostic>, Span, &[String])>,
) {
    let text = reference.trim();
    let (name, mut args) = trait_application(text).unwrap_or((text, Vec::new()));
    let Some(owner) = owners.get(name) else {
        return;
    };
    if let Some((diagnostics, span, binders)) = source {
        if args.len() == owner.arity {
            let supplied = args.remove(owner.index);
            // A structural implication is the only declaration of the evidence
            // required by the body. It may constrain the target, never replace it.
            if binders.iter().any(|binder| {
                binder
                    .split_once("=>")
                    .is_some_and(|(subject, _)| subject.trim() == supplied)
            }) {
                if supplied != target {
                    diagnostics.push(Diagnostic {
                        span,
                        message: format!("trait `{name}` constrains receiver `{supplied}`, but its implementation target is `{target}`"),
                    });
                }
                return;
            }
            let replacement = if args.is_empty() {
                name.to_owned()
            } else {
                format!("{name}[{}]", args.join(", "))
            };
            diagnostics.push(Diagnostic {
                span,
                message: format!("trait `{name}` takes its receiver type from `for {target}`. Remove the explicit receiver argument `{supplied}` and use `{replacement} for {target}`"),
            });
            return;
        }
        if args.len() + 1 != owner.arity {
            diagnostics.push(Diagnostic {
                span,
                message: format!("trait `{name}` expects {} explicit type argument(s), found {}. The receiver comes from `for {target}`", owner.arity - 1, args.len()),
            });
            return;
        }
    }
    if args.len() + 1 != owner.arity {
        return;
    }
    args.insert(owner.index, target);
    *reference = format!("{name}[{}]", args.join(", "));
}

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
    if module.declarations.iter().any(|decl| matches!(
        &decl.payload, SyntaxDeclarationPayload::TraitImpl { trait_ref, .. } if trait_ref.text.contains('.')
    )) {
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
                    let mut reference = trait_ref.text.clone();
                    owners.qualify_head(&mut reference);
                    complete(
                        &mut reference,
                        &for_type.text,
                        &owners,
                        Some((&mut diagnostics, trait_ref.span.into(), generic_params)),
                    );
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
        SyntaxDeclarationPayload::Function { generic_bounds, .. }
        | SyntaxDeclarationPayload::Method { generic_bounds, .. } => !generic_bounds.is_empty(),
        SyntaxDeclarationPayload::Trait { methods, .. } => methods
            .iter()
            .any(|method| !method.generic_bounds.is_empty()),
        _ => false,
    }) {
        return;
    }
    let declarations = catalog(interfaces);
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
            owners.qualify_head(&mut trait_ref.text);
            if *is_negative {
                continue;
            }
            let source = diagnostics
                .as_deref_mut()
                .map(|sink| (sink, trait_ref.span.into(), generic_params.as_slice()));
            complete(&mut trait_ref.text, &for_type.text, &owners, source);
        }
    }
}

/// An implementation can be read from a provider before its trait is loaded.
/// Reconstruct the full application once both interfaces are available.
pub(super) fn normalize_interfaces(interfaces: &mut HashMap<String, ModuleInterface>) {
    let owners = catalog(interfaces);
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
