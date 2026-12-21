//! Elaborates direct trait parameter annotations into static generic contracts.

use super::*;

mod defaults;
mod implementation;
mod inheritance;
pub(crate) use implementation::dependency_receiver_diagnostics;
mod owner;
pub(crate) use inheritance::avoid_capture as avoid_trait_capture;
pub(super) use owner::declared_generic_type_text;
use owner::Owner;
pub(crate) use owner::{receiver_position, receiver_positions};
#[cfg(test)]
mod declaration_owner_test;
#[cfg(test)]
mod implementation_test;

pub(crate) fn first_order_trait(parameters: &[String]) -> bool {
    !parameters.is_empty()
        && parameters.iter().all(|parameter| {
            !parameter.is_empty()
                && parameter
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_')
        })
}

/// Split a parsed type application using lexer tokens so nested type arguments
/// and punctuation inside atom/string literals cannot become separators.
pub(crate) fn trait_application(text: &str) -> Option<(&str, Vec<&str>)> {
    use crate::terlan_syntax::TokenKind;
    let (head, inner) = text.split_once('[')?;
    let inner = inner.strip_suffix(']')?;
    Some((head.trim(), split_arguments(inner, TokenKind::Comma)?))
}

fn split_arguments(inner: &str, separator: crate::terlan_syntax::TokenKind) -> Option<Vec<&str>> {
    use crate::terlan_syntax::{lex, TokenKind};
    let mut start = 0;
    let mut depth = 0usize;
    let mut arguments = Vec::new();
    for token in lex(inner).ok()? {
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.checked_sub(1)?
            }
            ref kind if depth == 0 && kind == &separator => {
                arguments.push(inner[start..token.start].trim());
                start = token.end;
            }
            _ => {}
        }
    }
    arguments.push(inner[start..].trim());
    (depth == 0 && arguments.iter().all(|argument| !argument.is_empty())).then_some(arguments)
}

/// A unary trait can constrain its sole argument even without methods.
/// Multi-argument annotations must name the receiver established by the
/// trait contract. Keep independent arguments in their declared order.
fn witness(params: &[String], receiver: impl FnOnce() -> Option<Owner>) -> Option<Owner> {
    if !first_order_trait(params) {
        return None;
    }
    if params.len() == 1 {
        return Some(Owner { index: 0, arity: 1 });
    }
    receiver()
}

fn interface_witness(signature: &TraitSignature) -> Option<Owner> {
    witness(&signature.type_params, || Owner::from_interface(signature))
}

pub(super) fn witness_index(signature: &TraitSignature) -> Option<usize> {
    interface_witness(signature).map(|owner| owner.index)
}

fn catalog(interfaces: &HashMap<String, ModuleInterface>) -> HashMap<String, Owner> {
    let mut traits = HashMap::new();
    for interface in interfaces.values() {
        for (name, signature) in &interface.traits {
            if let Some(owner) = interface_witness(signature) {
                traits.insert(public_type_path(&interface.module, name), owner);
                traits.insert(format!("{}.{}", interface.module, name), owner);
            }
        }
    }
    traits
}

/// A named witness relates an argument to an existing type parameter.
fn named_trait_parameter(
    annotation: &mut String,
    generics: &[String],
    traits: &HashMap<String, Owner>,
) -> Option<String> {
    // Avoid lexing ordinary generic data types for every loaded interface.
    if generics.is_empty() || !traits.contains_key(annotation.split_once('[')?.0.trim()) {
        return None;
    }
    let (head, arguments) = trait_application(annotation)?;
    let owner = traits.get(head)?;
    let subject = *arguments.get(owner.index)?;
    if owner.arity != arguments.len()
        || generics.iter().any(|name| name == head)
        || !generics.iter().any(|name| name == subject)
    {
        return None;
    }
    let bound = format!("{head}[{}]", arguments.join(", "));
    *annotation = subject.to_owned();
    Some(bound)
}

fn parameter(
    annotation: &mut String,
    generic_params: &mut Vec<String>,
    bounds: &mut Vec<String>,
    traits: &HashMap<String, Owner>,
    occupied: &str,
) {
    let annotation_head = annotation.trim().split('[').next().unwrap_or_default();
    if generic_params
        .iter()
        .any(|name| name.split('[').next().map(str::trim) == Some(annotation_head))
    {
        return;
    }

    // An explicitly named witness preserves relationships with other inputs
    // and the result, regardless of the receiver position.
    if let Some(bound) = named_trait_parameter(annotation, generic_params, traits) {
        if !bounds.contains(&bound) {
            bounds.push(bound);
        }
        return;
    }
    let trait_name = annotation.trim();
    if traits.get(trait_name).is_none_or(|owner| owner.arity != 1) {
        return;
    }
    let mut ordinal = 0;
    let name = loop {
        let candidate = format!("InferredTraitArgument{ordinal}");
        if !occupied.contains(&candidate) && !generic_params.contains(&candidate) {
            break candidate;
        }
        ordinal += 1;
    };
    bounds.push(format!("{trait_name}[{name}]"));
    generic_params.push(name.clone());
    *annotation = name;
}

/// An unnamed witness is local to one constructor clause. Its constraint
/// travels with the parameter, without adding a binder to the public type.
fn constructor_parameters<'a>(
    annotations: impl Iterator<Item = &'a mut String>,
    owner: &[String],
    result: &str,
    bounds: &mut Vec<(usize, String)>,
    traits: &HashMap<String, Owner>,
) {
    let mut annotations = annotations.collect::<Vec<_>>();
    if !annotations
        .iter()
        .any(|text| traits.contains_key(text.split('[').next().unwrap_or_default().trim()))
    {
        return;
    }
    let mut binders = owner.to_vec();
    let mut occupied = result.to_owned();
    for text in &annotations {
        occupied.push(' ');
        occupied.push_str(text);
    }
    for (index, text) in annotations.iter_mut().enumerate() {
        let mut constraints = Vec::new();
        parameter(text, &mut binders, &mut constraints, traits, &occupied);
        bounds.extend(constraints.into_iter().map(|bound| (index, bound)));
    }
}

fn syntax_parameters(
    params: &mut [SyntaxParamOutput],
    generic_params: &mut Vec<String>,
    bounds: &mut Vec<String>,
    return_type: &str,
    traits: &HashMap<String, Owner>,
) {
    let occupied = format!(
        "{} {return_type}",
        params
            .iter()
            .map(|param| param.annotation.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    );
    for param in params {
        parameter(
            &mut param.annotation.text,
            generic_params,
            bounds,
            traits,
            &occupied,
        );
    }
}

/// Resolves only declared traits; ordinary types and unknown names are unchanged.
/// Each bare unary trait annotation introduces its own static type witness.
pub(crate) fn normalize_trait_parameters(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
) -> SyntaxModuleOutput {
    let (mut normalized, inherited) =
        normalize_trait_parameters_for_resolution(module, interfaces, None);
    defaults::materialize(&mut normalized, &inherited);
    normalized
}

/// Validate the written header during resolution only. Subsequent compiler
/// passes may see a fully expanded reference with an internal owner slot.
pub(super) fn normalize_trait_parameters_for_resolution(
    module: &SyntaxModuleOutput,
    interfaces: &HashMap<String, ModuleInterface>,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
) -> (SyntaxModuleOutput, inheritance::Inherited) {
    let mut normalized = module.clone();
    crate::terlan_typeck::clause_signatures::infer(&mut normalized, interfaces);
    crate::terlan_typeck::interface_contract::infer_trait_receiver_parameters(
        &mut normalized,
        || super::imported_type_refs::collect_syntax_imported_type_refs(module),
    );
    let inherited = inheritance::collect(&normalized, diagnostics.as_deref_mut());
    let mut traits = catalog(interfaces);
    for (local, canonical) in collect_syntax_callable_type_refs(module) {
        if let Some(trait_name) = traits.get(&canonical).cloned() {
            traits.insert(local, trait_name);
        }
    }
    for declaration in &normalized.declarations {
        if let SyntaxDeclarationPayload::Trait { name, params, .. } = &declaration.payload {
            traits.remove(name);
            if let Some(owner) = witness(params, || {
                implementation::declared_owner(&declaration.payload, &inherited)
            }) {
                traits.insert(name.clone(), owner);
            }
        }
    }
    implementation::normalize_declarations(&mut normalized, interfaces, &inherited, diagnostics);
    for declaration in &mut normalized.declarations {
        match &mut declaration.payload {
            SyntaxDeclarationPayload::Constructor {
                params, clauses, ..
            } => {
                for clause in clauses {
                    constructor_parameters(
                        clause
                            .params
                            .iter_mut()
                            .map(|param| &mut param.annotation.text),
                        params,
                        &clause.return_type.text,
                        &mut clause.parameter_bounds,
                        &traits,
                    );
                }
            }
            SyntaxDeclarationPayload::Function {
                params,
                generic_params,
                generic_bounds,
                return_type,
                ..
            }
            | SyntaxDeclarationPayload::Method {
                params,
                generic_params,
                generic_bounds,
                return_type,
                ..
            } => {
                syntax_parameters(
                    params,
                    generic_params,
                    generic_bounds,
                    &return_type.text,
                    &traits,
                );
            }
            SyntaxDeclarationPayload::Trait {
                params, methods, ..
            } => {
                let mut scoped_traits = traits.clone();
                for param in params {
                    scoped_traits.remove(param.split('[').next().unwrap_or(param));
                }
                for method in methods {
                    syntax_parameters(
                        &mut method.params,
                        &mut method.generic_params,
                        &mut method.generic_bounds,
                        &method.return_type.text,
                        &scoped_traits,
                    );
                }
            }
            SyntaxDeclarationPayload::TraitImpl { methods, .. } => {
                for method in methods {
                    syntax_parameters(
                        &mut method.params,
                        &mut method.generic_params,
                        &mut method.generic_bounds,
                        &method.return_type.text,
                        &traits,
                    );
                }
            }
            _ => {}
        }
    }
    (normalized, inherited)
}

/// Elaborates imported signatures using the complete interface trait catalog.
pub(super) fn normalize_trait_parameter_interfaces(
    interfaces: &mut HashMap<String, ModuleInterface>,
) {
    implementation::normalize_interfaces(interfaces);
    let traits = catalog(interfaces);
    for interface in interfaces.values_mut() {
        let mut visible = std::borrow::Cow::Borrowed(&traits);
        for (name, signature) in &interface.traits {
            if let Some(owner) = interface_witness(signature) {
                visible.to_mut().insert(name.clone(), owner);
            }
        }
        for signature in interface.constructors.values_mut().flatten() {
            constructor_parameters(
                signature
                    .params
                    .iter_mut()
                    .chain(&mut signature.vararg)
                    .map(|param| &mut param.annotation),
                &signature.type_params,
                &signature.return_type,
                &mut signature.parameter_bounds,
                &visible,
            );
        }
        for function in interface
            .functions
            .values_mut()
            .chain(interface.function_overloads.values_mut().flatten())
        {
            if !function.params.iter().any(|p| {
                let text = p.annotation.trim();
                visible.contains_key(text)
                    || text
                        .split_once('[')
                        .is_some_and(|(head, _)| visible.contains_key(head.trim()))
            }) {
                continue;
            }
            let occupied = format!(
                "{} {}",
                function
                    .params
                    .iter()
                    .map(|param| param.annotation.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                function.return_type
            );
            for param in &mut function.params {
                parameter(
                    &mut param.annotation,
                    &mut function.generic_params,
                    &mut function.generic_bounds,
                    &visible,
                    &occupied,
                );
            }
        }
        for signature in interface.traits.values_mut() {
            let mut scoped_traits = visible.as_ref().clone();
            for name in &signature.type_params {
                scoped_traits.remove(name.split('[').next().unwrap_or(name));
            }
            for method in signature.methods.values_mut() {
                let occupied = format!(
                    "{} {}",
                    method
                        .params
                        .iter()
                        .map(|param| param.annotation.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                    method.return_type
                );
                for param in &mut method.params {
                    parameter(
                        &mut param.annotation,
                        &mut method.generic_params,
                        &mut method.generic_bounds,
                        &scoped_traits,
                        &occupied,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trait_parameter_arguments_preserve_nested_types_and_quoted_punctuation() {
        assert_eq!(
            trait_application(r#"Read[Source, Map[String, Atom["],("]]]"#),
            Some(("Read", vec!["Source", r#"Map[String, Atom["],("]]"#]))
        );
        assert_eq!(
            trait_application("Read[Source, (Int, String) -> Bool]"),
            Some(("Read", vec!["Source", "(Int, String) -> Bool"]))
        );
        assert_eq!(trait_application("Read[Source,]"), None);
    }

    #[test]
    fn multi_argument_trait_parameter_checks_all_obligations() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module multiple_bound_negative.
pub trait Decode[Decoder, Value] { (decoder: Decoder) read(): Value. }.
pub read[D, V](decoder: Decode[D, V], fallback: V): V -> decoder.read().
pub invalid(): Int -> read(1, 2).
"#,
        )
        .unwrap();
        let normalized = normalize_trait_parameters(&source, &HashMap::new());
        let SyntaxDeclarationPayload::Function {
            params,
            generic_bounds,
            ..
        } = &normalized.declarations[1].payload
        else {
            panic!("read declaration")
        };
        assert_eq!(params[0].annotation.text, "D");
        assert_eq!(generic_bounds, &["Decode[D, V]"]);
        assert_eq!(
            normalized,
            normalize_trait_parameters(&normalized, &HashMap::new())
        );
        let resolved = resolve_syntax_module_output(&source).module;
        let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("trait bound")
                    && diagnostic.message.contains("Decode")),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn named_trait_parameter_preserves_relationships_and_checks_conformance() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module named_bound_negative.
pub trait Policy[Value] { (value: Value) accepts(): Bool. }.
pub keep[T](value: Policy[T], other: T): T -> other.
pub invalid(): Int -> keep(1, 2).
"#,
        )
        .unwrap();
        let normalized = normalize_trait_parameters(&source, &HashMap::new());
        let SyntaxDeclarationPayload::Function {
            params,
            generic_params,
            generic_bounds,
            return_type,
            ..
        } = &normalized.declarations[1].payload
        else {
            panic!("keep declaration")
        };
        assert_eq!(generic_params, &["T"]);
        assert_eq!(generic_bounds, &["Policy[T]"]);
        assert_eq!(params[0].annotation.text, "T");
        assert_eq!(params[1].annotation.text, "T");
        assert_eq!(return_type.text, "T");
        assert_eq!(
            normalized,
            normalize_trait_parameters(&normalized, &HashMap::new())
        );
        let resolved = resolve_syntax_module_output(&source).module;
        let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("trait bound")
                    && diagnostic.message.contains("Policy")),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn named_trait_parameters_do_not_rewrite_data_type_applications() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module named_bound_data.
pub struct Box[T] { value: T }.
pub keep[T](value: Box[T]): Box[T] -> value.
"#,
        )
        .unwrap();
        assert_eq!(source, normalize_trait_parameters(&source, &HashMap::new()));
    }

    #[test]
    fn trait_parameter_application_respects_callable_constructor_shadowing() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module named_bound_constructor_shadow.
pub trait Read[Source, Value] { (source: Source) read(): Value. }.
pub keep[Read[_, _], S, V](value: Read[S, V]): Read[S, V] -> value.
"#,
        )
        .unwrap();
        assert_eq!(source, normalize_trait_parameters(&source, &HashMap::new()));
    }

    #[test]
    fn constructor_trait_witnesses_are_clause_local_and_checked() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module witness.Example.
pub trait Policy[T] { (value: T) accepts(): Bool. }.
pub struct Selection { flag: Bool }.
pub constructor Selection {
    (first: Policy, second: Policy): Selection ->
        Selection { flag: first.accepts() and second.accepts() }
}.
pub invalid(): Selection -> Selection(1, 2).
"#,
        )
        .unwrap();
        let normalized = normalize_trait_parameters(&source, &HashMap::new());
        let SyntaxDeclarationPayload::Constructor {
            params, clauses, ..
        } = &normalized.declarations[2].payload
        else {
            panic!("constructor")
        };
        assert!(params.is_empty());
        assert_eq!(clauses[0].parameter_bounds.len(), 2);
        assert_ne!(
            clauses[0].params[0].annotation.text,
            clauses[0].params[1].annotation.text
        );
        assert_eq!(
            normalized,
            normalize_trait_parameters(&normalized, &HashMap::new())
        );
        let public = syntax_module_output_to_interface(&normalized).to_terlan_interface_type_text();
        assert!(
            public.contains("first: Policy") && public.contains("second: Policy"),
            "{public}"
        );
        assert!(!public.contains("InferredTraitArgument"), "{public}");
        let resolved = resolve_syntax_module_output(&source).module;
        let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("trait bound") && d.message.contains("Policy")),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn direct_trait_parameter_rejects_a_nonimplementing_value() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module direct_bound_negative.
pub trait Policy[Value] { (value: Value) accepts(): Bool. }.
pub accept(value: Policy): Bool -> value.accepts().
pub invalid(): Bool -> accept(1).
"#,
        )
        .unwrap();
        let resolved = resolve_syntax_module_output(&source).module;
        let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("trait bound")
                    && diagnostic.message.contains("Policy")),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn separate_direct_trait_parameters_accept_independent_implementors() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(
            r#"
module independent_direct_bounds.
pub trait Policy[Value] { (value: Value) accepts(): Bool. }.
pub impl Policy for Int { (value: Int) accepts(): Bool -> true. }.
pub impl Policy for String { (value: String) accepts(): Bool -> true. }.
pub both(first: Policy, second: Policy): Bool -> second.accepts().
pub valid(): Bool -> both(1, "two").
"#,
        )
        .unwrap();
        let normalized = normalize_trait_parameters(&source, &HashMap::new());
        let SyntaxDeclarationPayload::Function {
            params,
            generic_bounds,
            ..
        } = &normalized.declarations[3].payload
        else {
            panic!("both declaration")
        };
        assert_ne!(params[0].annotation.text, params[1].annotation.text);
        assert_eq!(generic_bounds.len(), 2);
        let resolved = resolve_syntax_module_output(&source).module;
        let diagnostics = crate::terlan_typeck::type_check_syntax_module_output(&source, &resolved);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    }

    #[test]
    fn inferred_witnesses_do_not_capture_authored_type_parameters() {
        let source = crate::terlan_syntax::parse_module_as_syntax_output(r#"
module direct_bound_scope.
pub trait Policy[Value] { (value: Value) accepts(): Bool. }.
pub keep[InferredTraitArgument0](value: Policy, other: InferredTraitArgument0): InferredTraitArgument0 -> other.
pub identity[Policy](value: Policy): Policy -> value.
"#).unwrap();
        let normalized = normalize_trait_parameters(&source, &HashMap::new());
        let SyntaxDeclarationPayload::Function {
            generic_params,
            params,
            ..
        } = &normalized.declarations[1].payload
        else {
            panic!("keep declaration")
        };
        assert_eq!(
            generic_params,
            &["InferredTraitArgument0", "InferredTraitArgument1"]
        );
        assert_eq!(params[0].annotation.text, "InferredTraitArgument1");
        assert_eq!(params[1].annotation.text, "InferredTraitArgument0");
        let SyntaxDeclarationPayload::Function {
            generic_params,
            generic_bounds,
            ..
        } = &normalized.declarations[2].payload
        else {
            panic!("identity declaration")
        };
        assert_eq!(generic_params, &["Policy"]);
        assert!(generic_bounds.is_empty());
        assert_eq!(
            normalized,
            normalize_trait_parameters(&normalized, &HashMap::new())
        );
    }
}
