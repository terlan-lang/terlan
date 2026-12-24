//! Project local parent methods into the child's parameter scope before
//! receiver discovery, interface export and default provider generation.

use super::*;
use crate::terlan_syntax::SyntaxTraitMethodOutput;

struct Contract<'a> {
    params: &'a [String],
    parents: &'a [String],
    methods: &'a [SyntaxTraitMethodOutput],
}

pub(super) type Inherited = HashMap<String, Vec<SyntaxTraitMethodOutput>>;

/// Inherited methods supply receiver evidence and local default bodies. Never
/// publish them as fresh declarations competing with the original receiver.
pub(super) fn collect(
    module: &SyntaxModuleOutput,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
) -> Inherited {
    if !module.declarations.iter().any(|decl| matches!(
        &decl.payload, SyntaxDeclarationPayload::Trait { super_traits, .. } if !super_traits.is_empty()
    )) {
        return Inherited::new();
    }
    let mut contracts = HashMap::new();
    for declaration in &module.declarations {
        if let SyntaxDeclarationPayload::Trait {
            name,
            params,
            super_traits,
            methods,
            ..
        } = &declaration.payload
        {
            contracts.insert(
                name.as_str(),
                Contract {
                    params,
                    parents: super_traits,
                    methods,
                },
            );
        }
    }

    // Process a parent before its children, regardless of declaration order.
    // Unresolved external references remain the type checker's responsibility.
    let mut waiting = HashMap::new();
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut ready = Vec::new();
    for (&name, child) in &contracts {
        let mut count = 0;
        for reference in child.parents {
            let parent = head(reference);
            if contracts.contains_key(parent) {
                children.entry(parent).or_default().push(name);
                count += 1;
            }
        }
        if count == 0 {
            ready.push(name);
        } else {
            waiting.insert(name, count);
        }
    }
    let mut completed = HashMap::new();
    while let Some(name) = ready.pop() {
        let methods = project(&contracts[name], &contracts, &completed);
        completed.insert(name.to_owned(), methods);
        for &child in children.get(name).into_iter().flatten() {
            if let Some(count) = waiting.get_mut(child) {
                *count -= 1;
                if *count == 0 {
                    ready.push(child);
                }
            }
        }
    }
    if let Some(errors) = diagnostics.as_mut() {
        for declaration in &module.declarations {
            if let SyntaxDeclarationPayload::Trait { name, .. } = &declaration.payload {
                if !completed.contains_key(name) {
                    errors.push(Diagnostic {
                        span: declaration.span.into(),
                        message: format!("trait `{name}` depends on a cyclic inheritance chain"),
                    });
                }
            }
        }
    }
    completed
}

fn head(text: &str) -> &str {
    text.split_once('[').map_or(text, |(name, _)| name).trim()
}

fn project(
    child: &Contract<'_>,
    contracts: &HashMap<&str, Contract<'_>>,
    completed: &HashMap<String, Vec<SyntaxTraitMethodOutput>>,
) -> Vec<SyntaxTraitMethodOutput> {
    let mut inherited = std::collections::BTreeMap::new();
    for reference in child.parents {
        let (parent, args) =
            trait_application(reference).unwrap_or((reference.as_str(), Vec::new()));
        let Some(contract) = contracts.get(parent) else {
            continue;
        };
        if contract.params.len() != args.len() {
            continue;
        }
        let bindings = contract
            .params
            .iter()
            .zip(args)
            .map(|(param, arg)| (head(param).to_owned(), arg.to_owned()))
            .collect::<HashMap<_, _>>();
        for method in contract.methods.iter().chain(&completed[parent]) {
            if child.methods.iter().any(|own| own.name == method.name) {
                continue;
            }
            let mut method = method.clone();
            let mut bindings = bindings.clone();
            avoid_capture(child.params, &mut method.generic_params, &mut bindings);
            defaults::specialize(&mut method, &bindings);
            inherited.insert(method.name.clone(), method);
        }
    }
    inherited.into_values().collect()
}

pub(crate) fn avoid_capture(
    child: &[String],
    generics: &mut [String],
    bindings: &mut HashMap<String, String>,
) {
    if generics.is_empty() {
        return;
    }
    // An applied implementation target can introduce free names even
    // without an explicit binder list, e.g. Parcel[T] inheriting keep[T].
    // Reserve all names in substitutions before choosing fresh binders.
    let mut outer = child
        .iter()
        .map(|p| head(p).to_owned())
        .collect::<HashSet<_>>();
    for text in bindings.values() {
        outer.extend(
            text.split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|part| !part.is_empty())
                .map(str::to_owned),
        );
    }
    let mut occupied = outer.clone();
    occupied.extend(generics.iter().map(|p| head(p).to_owned()));
    occupied.extend(bindings.keys().cloned());
    for param in generics {
        let name = head(param);
        if outer.contains(name) {
            let mut fresh = format!("Method{name}");
            while !occupied.insert(fresh.clone()) {
                fresh.push('_');
            }
            bindings.insert(name.to_owned(), fresh.clone());
            *param = param.replacen(name, &fresh, 1);
        }
    }
}
