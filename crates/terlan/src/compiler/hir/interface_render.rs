#[path = "interface_render/constant_expressions.rs"]
mod constant_expressions;
pub(super) use constant_expressions::render_constant_expr;

use crate::terlan_hir::{ModuleInterface, ParamSignature};
use crate::terlan_syntax::{SyntaxExprKind, SyntaxExprOutput};

impl ModuleInterface {
    /// Renders this module interface as the compiler's internal interface payload.
    ///
    /// Inputs:
    /// - `self`: resolved module interface metadata.
    ///
    /// Output:
    /// - Source-like interface text containing docs and public interface items.
    ///
    /// Transformation:
    /// - Delegates to the shared renderer with documentation emission enabled.
    pub fn to_terlan_interface_text(&self) -> String {
        self.render_terlan_interface_text(true)
    }

    /// Renders this module interface as compact type-checking payload text.
    ///
    /// Inputs:
    /// - `self`: resolved module interface metadata.
    ///
    /// Output:
    /// - Source-like interface text without documentation payloads.
    ///
    /// Transformation:
    /// - Delegates to the shared renderer with documentation emission disabled.
    pub fn to_terlan_interface_type_text(&self) -> String {
        self.render_terlan_interface_text(false)
    }

    /// Renders public documentation carried by this module interface.
    ///
    /// Inputs:
    /// - `self`: resolved module interface metadata.
    ///
    /// Output:
    /// - Documentation-only text grouped by module, public type, and public
    ///   function.
    ///
    /// Transformation:
    /// - Emits module docs first, then sorted public type docs, then sorted
    ///   public function docs so generated documentation remains stable.
    pub fn to_terlan_interface_doc_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("module {}\n", self.module));
        push_doc_lines(&mut out, "!", &self.docs);

        let mut public_types: Vec<_> = self.public_types.iter().cloned().collect();
        public_types.sort();
        for ty in &public_types {
            push_doc_lines(
                &mut out,
                "/",
                self.type_docs.get(ty).map(Vec::as_slice).unwrap_or(&[]),
            );
            if let Some(union) = self.valued_unions.get(ty) {
                for arm in &union.arms {
                    push_doc_lines(&mut out, "/", &arm.docs);
                }
            } else if let Some(variants) = self.type_variant_docs.get(ty) {
                for docs in variants {
                    push_doc_lines(&mut out, "/", docs);
                }
            }
        }

        let mut public_shapes: Vec<_> = self.shapes.values().collect();
        public_shapes.sort_by(|lhs, rhs| lhs.name.cmp(&rhs.name));
        for shape in public_shapes {
            push_doc_lines(&mut out, "/", &shape.docs);
        }

        let mut public_functions: Vec<_> = self
            .function_overloads
            .iter()
            .flat_map(|(key, signatures)| {
                signatures
                    .iter()
                    .filter(|signature| signature.public)
                    .map(move |signature| (key, signature))
            })
            .collect();
        public_functions.sort_by(|(lhs, _), (rhs, _)| match lhs.0.cmp(&rhs.0) {
            std::cmp::Ordering::Equal => lhs.1.cmp(&rhs.1),
            ord => ord,
        });

        let mut expression_macros = self.expression_macros.values().collect::<Vec<_>>();
        expression_macros.sort_by(|left, right| {
            (left.name.as_str(), left.params.len()).cmp(&(right.name.as_str(), right.params.len()))
        });
        for expression_macro in expression_macros {
            push_doc_lines(&mut out, "/", &expression_macro.docs);
        }

        for (key, function) in public_functions {
            if self.expression_macros.contains_key(key) {
                continue;
            }
            push_doc_lines(&mut out, "/", &function.docs);
        }

        out
    }

    /// Renders the shared source-like interface representation.
    ///
    /// Inputs:
    /// - `self`: resolved module interface metadata.
    /// - `include_docs`: whether module, type, function, trait, and constructor
    ///   documentation should be emitted.
    ///
    /// Output:
    /// - Source-like interface text for either full `.terli` or lean `.typi`
    ///   summaries.
    ///
    /// Transformation:
    /// - Sorts public interface payloads for deterministic output, normalizes
    ///   type text, preserves receiver/mutability information, and serializes
    ///   constructors as grouped declaration blocks.
    fn render_terlan_interface_text(&self, include_docs: bool) -> String {
        let mut out = String::new();
        if include_docs {
            push_doc_lines(&mut out, "!", &self.docs);
        }
        out.push_str(&format!("module {}.\n\n", self.module));

        let mut constants = self.constants.values().collect::<Vec<_>>();
        constants.sort_by(|left, right| left.name.cmp(&right.name));
        for constant in constants {
            if include_docs {
                push_doc_lines(&mut out, "/", &constant.docs);
            }
            out.push_str(&format!(
                "pub const {}: {} = {}.\n\n",
                constant.name,
                normalize_type_text(&constant.annotation),
                render_constant_expr(&constant.value)
            ));
        }

        let mut const_functions = self.const_functions.values().collect::<Vec<_>>();
        const_functions.sort_by(|left, right| {
            (left.name.as_str(), left.params.len()).cmp(&(right.name.as_str(), right.params.len()))
        });
        for function in const_functions {
            if include_docs {
                push_doc_lines(&mut out, "/", &function.docs);
            }
            out.push_str(&format!(
                "pub const {}({}): {} -> {}.\n\n",
                function.name,
                function
                    .params
                    .iter()
                    .map(render_param_signature)
                    .collect::<Vec<_>>()
                    .join(", "),
                normalize_type_text(&function.return_type),
                function.body_text
            ));
        }

        let mut public_types: Vec<_> = self.public_types.iter().cloned().collect();
        public_types.sort();
        for ty in &public_types {
            if include_docs {
                push_doc_lines(
                    &mut out,
                    "/",
                    self.type_docs.get(ty).map(Vec::as_slice).unwrap_or(&[]),
                );
            }
            if let Some(union) = self.valued_unions.get(ty) {
                out.push_str(&format!(
                    "pub type {}{}: {} =\n",
                    ty,
                    render_type_params(self.type_params.get(ty)),
                    normalize_type_text(&union.representation)
                ));
                for (index, arm) in union.arms.iter().enumerate() {
                    if include_docs {
                        push_nested_doc_lines(&mut out, "    ", &arm.docs);
                    }
                    out.push_str(if index == 0 { "    " } else { "  | " });
                    out.push_str(&format!("{} = {}\n", arm.name, arm.value_text));
                }
                replace_last_newline_with_period(&mut out);
                out.push('\n');
            } else if self.opaque_types.contains(ty) {
                out.push_str(&format!(
                    "pub opaque type {}{}.\n\n",
                    ty,
                    render_type_params(self.type_params.get(ty))
                ));
            } else if let Some(fields) = self.struct_fields.get(ty) {
                out.push_str(&format!(
                    "pub struct {}{} {{\n",
                    ty,
                    render_type_params(self.type_params.get(ty))
                ));
                for (index, field) in fields.iter().enumerate() {
                    let suffix = if index + 1 == fields.len() { "" } else { "," };
                    let privacy = if field.is_private { "#" } else { "" };
                    out.push_str(&format!(
                        "    {}{}: {}{}\n",
                        privacy,
                        field.name,
                        normalize_type_text(&field.annotation),
                        suffix
                    ));
                }
                out.push_str("}.\n\n");
            } else {
                let params = render_type_params(self.type_params.get(ty));
                if let Some(body) = self.type_bodies.get(ty) {
                    out.push_str(&format!("pub type {}{} =\n", ty, params));
                    let docs = self.type_variant_docs.get(ty);
                    for (index, variant) in body.iter().enumerate() {
                        if include_docs {
                            push_nested_doc_lines(
                                &mut out,
                                "    ",
                                docs.and_then(|items| items.get(index))
                                    .map(Vec::as_slice)
                                    .unwrap_or(&[]),
                            );
                        }
                        out.push_str(if index == 0 { "    " } else { "  | " });
                        out.push_str(&normalize_type_text(variant));
                        out.push('\n');
                    }
                    replace_last_newline_with_period(&mut out);
                    out.push('\n');
                } else {
                    out.push_str(&format!("pub type {}{}.\n\n", ty, params));
                }
            }
        }

        let mut public_shapes: Vec<_> = self.shapes.values().collect();
        public_shapes.sort_by(|lhs, rhs| lhs.name.cmp(&rhs.name));
        for shape in public_shapes {
            if include_docs {
                push_doc_lines(&mut out, "/", &shape.docs);
            }
            out.push_str(&super::naming::public_type_text(&shape.signature));
            out.push_str("\n\n");
        }

        let mut public_functions: Vec<_> = self
            .function_overloads
            .iter()
            .flat_map(|(key, signatures)| {
                signatures
                    .iter()
                    .filter(|signature| signature.public)
                    .map(move |signature| (key, signature))
            })
            .collect();
        public_functions.sort_by(|(lhs, _), (rhs, _)| match lhs.0.cmp(&rhs.0) {
            std::cmp::Ordering::Equal => lhs.1.cmp(&rhs.1),
            ord => ord,
        });

        let mut expression_macros = self.expression_macros.values().collect::<Vec<_>>();
        expression_macros.sort_by(|left, right| {
            (left.name.as_str(), left.params.len()).cmp(&(right.name.as_str(), right.params.len()))
        });
        for expression_macro in expression_macros {
            if include_docs {
                push_doc_lines(&mut out, "/", &expression_macro.docs);
            }
            out.push_str(&format!(
                "pub macro {}({}): {} ->\n    quote {}.\n\n",
                expression_macro.name,
                expression_macro
                    .params
                    .iter()
                    .map(render_param_signature)
                    .collect::<Vec<_>>()
                    .join(", "),
                normalize_type_text(&expression_macro.return_type),
                render_constant_expr(&expression_macro.template)
            ));
        }

        for (key, function) in public_functions {
            if self.expression_macros.contains_key(key) {
                continue;
            }
            let mut function = function.clone();
            render_direct_trait_parameters(
                self,
                &mut function.params,
                &function.generic_params,
                &mut function.generic_bounds,
                usize::from(function.receiver_method),
            );
            if include_docs {
                push_doc_lines(&mut out, "/", &function.docs);
            }
            if function.pure {
                out.push_str("@pure\n");
            }
            if function.receiver_method && !function.params.is_empty() {
                let receiver = &function.params[0];
                let receiver_mut = if function.receiver_mutable {
                    "mut "
                } else {
                    ""
                };
                let params = function
                    .params
                    .iter()
                    .skip(1)
                    .map(render_param_signature)
                    .collect::<Vec<_>>();
                let head_bounds =
                    render_head_generic_bounds(&function.generic_bounds, &function.generic_params);
                out.push_str(&format!(
                    "pub ({}{}: {}) {}{}{}({}): {}.\n\n",
                    receiver_mut,
                    receiver.name,
                    normalize_type_text(&receiver.annotation),
                    function.name,
                    render_type_params(Some(&function.generic_params)),
                    head_bounds,
                    params.join(", "),
                    normalize_type_text(&function.return_type)
                ));
                continue;
            }
            let params = function
                .params
                .iter()
                .map(render_param_signature)
                .collect::<Vec<_>>();
            let head_bounds =
                render_head_generic_bounds(&function.generic_bounds, &function.generic_params);
            out.push_str(&format!(
                "pub {}{}{}({}): {}.\n\n",
                function.name,
                render_type_params(Some(&function.generic_params)),
                head_bounds,
                params.join(", "),
                normalize_type_text(&function.return_type)
            ));
        }

        let mut public_traits: Vec<_> = self.traits.values().collect();
        public_traits.sort_by(|left, right| left.name.cmp(&right.name));

        for trait_signature in public_traits {
            if include_docs {
                push_doc_lines(&mut out, "/", &trait_signature.docs);
            }

            let mut methods: Vec<_> = trait_signature.methods.iter().collect();
            methods.sort_by_key(|(left, _)| *left);

            let params = render_type_params(Some(&trait_signature.type_params));
            out.push_str(&format!("pub trait {}{}", trait_signature.name, params));
            if !trait_signature.super_traits.is_empty() {
                out.push_str(&format!(
                    " extends {}",
                    trait_signature.super_traits.join(", ")
                ));
            }
            out.push_str(" {\n");

            let mut constants = trait_signature.constants.iter().collect::<Vec<_>>();
            constants.sort_by_key(|(left, _)| *left);
            for (name, constant) in constants {
                if include_docs {
                    push_doc_lines(&mut out, "/", &constant.docs);
                }
                out.push_str(&format!(
                    "    const {}: {}{}.\n",
                    name,
                    normalize_type_text(&constant.annotation),
                    constant
                        .default_text
                        .as_ref()
                        .map(|value| format!(" = {value}"))
                        .unwrap_or_default()
                ));
            }

            for (method_name, method) in methods {
                let mut method = method.clone();
                render_direct_trait_parameters(
                    self,
                    &mut method.params,
                    &method.generic_params,
                    &mut method.generic_bounds,
                    usize::from(method.has_receiver),
                );
                if include_docs {
                    push_doc_lines(&mut out, "/", &method.docs);
                }
                if method.pure {
                    out.push_str("    @pure\n");
                }
                let receiver = method
                    .has_receiver
                    .then(|| method.params.first())
                    .flatten()
                    .map(|receiver| format!("({}) ", render_param_signature(receiver)))
                    .unwrap_or_default();
                let params = method
                    .params
                    .iter()
                    .skip(usize::from(method.has_receiver))
                    .map(render_param_signature)
                    .collect::<Vec<_>>();
                let head_bounds =
                    render_head_generic_bounds(&method.generic_bounds, &method.generic_params);
                out.push_str(&format!(
                    "    {}{}{}{}({}): {}",
                    receiver,
                    method_name,
                    render_type_params(Some(&method.generic_params)),
                    head_bounds,
                    params.join(", "),
                    normalize_type_text(&method.return_type)
                ));
                if method.has_default {
                    out.push_str(" ->\n        terlan_interface_default");
                }
                out.push_str(".\n");
            }

            out.push_str("}.\n\n");
        }

        let mut public_conformances: Vec<_> = self
            .trait_conformances
            .iter()
            .filter(|conformance| conformance.public)
            .collect();
        public_conformances.sort();

        for conformance in public_conformances {
            if conformance.is_negative {
                out.push_str(&format!(
                    "pub impl not {}[{}].\n\n",
                    normalize_type_text(&conformance.trait_ref),
                    normalize_type_text(&conformance.for_type)
                ));
                continue;
            }
            out.push_str(&format!(
                "pub impl {} for {} {{\n",
                crate::terlan_syntax::render_trait_impl_ref(
                    &normalize_type_text(&conformance.trait_ref),
                    &conformance.generic_params,
                ),
                normalize_type_text(&conformance.for_type)
            ));
            let owner = if conformance.trait_ref.contains('[') {
                normalize_type_text(&conformance.trait_ref)
            } else {
                format!(
                    "{}[{}]",
                    normalize_type_text(&conformance.trait_ref),
                    normalize_type_text(&conformance.for_type)
                )
            };
            let mut constants = self
                .associated_constants
                .iter()
                .filter(|(name, _)| name.starts_with(&format!("{owner}.")))
                .collect::<Vec<_>>();
            constants.sort_by_key(|(left, _)| *left);
            for (qualified, constant) in constants {
                let name = qualified.rsplit('.').next().unwrap_or(qualified);
                out.push_str(&format!("    const {name} = {}.\n", constant.value_text));
            }
            out.push_str("}.\n\n");
        }

        let mut public_constructors: Vec<_> = self
            .constructors
            .values()
            .flatten()
            .filter(|signature| signature.public)
            .collect();
        public_constructors.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then(left.params.len().cmp(&right.params.len()))
                .then(left.varargs.cmp(&right.varargs))
        });

        let mut current_constructor = String::new();
        for (idx, constructor) in public_constructors.iter().enumerate() {
            if current_constructor != constructor.name {
                if !current_constructor.is_empty() {
                    out.push_str("}.\n\n");
                }
                current_constructor = constructor.name.clone();
                if include_docs {
                    push_doc_lines(&mut out, "/", &constructor.docs);
                }
                out.push_str(&format!(
                    "pub constructor {}{} {{\n",
                    constructor.name,
                    render_type_params(Some(&constructor.type_params))
                ));
            }

            let mut params = constructor
                .params
                .iter()
                .map(render_param_signature)
                .collect::<Vec<_>>();
            if let Some(vararg) = &constructor.vararg {
                params.push(format!(
                    "...{}: {}",
                    vararg.name,
                    normalize_type_text(&vararg.annotation)
                ));
            }

            out.push_str(&format!(
                "    ({}): {} ->\n        {}",
                params.join(", "),
                normalize_type_text(&constructor.return_type),
                normalize_expr_text(&constructor.body)
            ));

            let next_is_same_constructor = public_constructors
                .get(idx + 1)
                .is_some_and(|next| next.name == constructor.name);
            if next_is_same_constructor {
                out.push_str(";\n\n");
            } else {
                out.push('\n');
            }
        }
        if !current_constructor.is_empty() {
            out.push_str("}.\n\n");
        }

        let mut private_types: Vec<_> = self.private_types.iter().cloned().collect();
        private_types.sort();
        if !private_types.is_empty() {
            out.push_str("export type ");
            out.push_str(&private_types.join(", "));
            out.push_str(".\n\n");
        }

        normalize_final_newline(&mut out);
        out
    }
}

/// Normalizes generated interface EOF whitespace.
///
/// Inputs:
/// - `out`: rendered interface text.
///
/// Output:
/// - `out` ends with exactly one newline.
///
/// Transformation:
/// - Removes declaration-separator blank lines at EOF while preserving the
///   conventional final newline expected by text tools and release checks.
fn normalize_final_newline(out: &mut String) {
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Renders one public interface parameter.
///
/// Inputs:
/// - `param`: HIR parameter signature carrying name, type annotation, and
///   source mutability.
///
/// Output:
/// - A source-like parameter fragment such as `value: Int` or
///   `mut collection: C`. Defaulted params render as `name: Type = value`.
///
/// Transformation:
/// - Normalizes the type text and preserves `mut` so generated `.typi`
///   summaries do not erase trait/function parameter mutability or default
///   parameter metadata.
fn render_param_signature(param: &ParamSignature) -> String {
    let mut_prefix = if param.is_mutable { "mut " } else { "" };
    let mut rendered = format!(
        "{}{}: {}",
        mut_prefix,
        param.name,
        normalize_type_text(&param.annotation)
    );
    if let Some(default_text) = &param.default_text {
        rendered.push_str(" = ");
        rendered.push_str(&normalize_expr_text(default_text));
    }
    rendered
}

/// Renders generic type parameters for interface declarations.
///
/// Inputs:
/// - `params`: optional generic parameter list.
///
/// Output:
/// - Empty text for missing or empty params, otherwise `[T, U]` style text.
///
/// Transformation:
/// - Keeps type parameters in their resolved order and wraps them in Terlan's
///   type-parameter delimiter.
fn render_type_params(params: Option<&Vec<String>>) -> String {
    match params {
        Some(params) if !params.is_empty() => {
            format!("[{}]", normalize_type_text(&params.join(", ")))
        }
        _ => String::new(),
    }
}

/// Move known first-order trait obligations onto their value parameters. Keep the
/// named witness so other inputs, results, and explicit type arguments retain
/// the same relationship. Unknown/imported trait kinds remain untouched until
/// their declarations are available to the renderer.
fn render_direct_trait_parameters(
    interface: &ModuleInterface,
    params: &mut [ParamSignature],
    generic_params: &[String],
    bounds: &mut Vec<String>,
    first_value: usize,
) {
    bounds.retain(|bound| {
        let Some((head, arguments)) = super::trait_parameters::trait_application(bound) else {
            return true;
        };
        let argument = arguments[0];
        if !generic_params.iter().any(|name| name == argument) {
            return true;
        }
        let known_trait = interface.traits.values().any(|signature| {
            super::trait_parameters::first_order_trait(&signature.type_params)
                && signature.type_params.len() == arguments.len()
                && (head.trim() == signature.name
                    || normalize_type_text(head.trim())
                        == normalize_type_text(&format!("{}.{}", interface.module, signature.name)))
        });
        if !known_trait {
            return true;
        }
        let Some(param) = params
            .iter_mut()
            .skip(first_value)
            .find(|param| param.annotation.trim() == argument)
        else {
            return true;
        };
        param.annotation = bound.clone();
        false
    });
}

/// Renders declaration-head callable constraints for interface declarations.
///
/// Inputs:
/// - `bounds`: preserved callable constraint texts.
///
/// Output:
/// - Empty text for no head constraints, otherwise `<...>`.
///
/// Transformation:
/// - Retains `T: Trait` constraints in their parser-supported head position.
pub(crate) fn render_head_generic_bounds(bounds: &[String], generic_params: &[String]) -> String {
    let bounds = bounds
        .iter()
        .map(|bound| {
            head_generic_bound(bound, generic_params)
                .expect("checked callable constraint must have a declaration-head representation")
        })
        .collect::<Vec<_>>();
    if bounds.is_empty() {
        String::new()
    } else {
        format!("<{}>", normalize_type_text(&bounds.join(", ")))
    }
}

/// Existing head constraints retain an explicitly applied trait exactly. An
/// available type binder anchors nested, imported, or result-only obligations;
/// it does not replace the trait's arguments. Never discard an obligation that
/// has no legal binder in this declaration.
fn head_generic_bound(bound: &str, generic_params: &[String]) -> Option<String> {
    if is_head_generic_bound(bound) {
        return Some(bound.to_string());
    }
    let (_, arguments) = super::trait_parameters::trait_application(bound)?;
    let names = generic_params
        .iter()
        .filter_map(|parameter| {
            let name = parameter
                .split("=>")
                .next()?
                .split('[')
                .next()?
                .trim()
                .trim_start_matches(['+', '-']);
            (!name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_'))
                .then_some(name)
        })
        .collect::<Vec<_>>();
    let tokens = crate::terlan_syntax::lex(&arguments.join(", ")).ok()?;
    let name = tokens
        .iter()
        .find_map(|token| {
            matches!(token.kind, crate::terlan_syntax::TokenKind::Var)
                .then(|| names.iter().copied().find(|name| *name == token.text))
                .flatten()
        })
        .or_else(|| names.first().copied())?;
    Some(format!("{name}: {bound}"))
}

/// Distinguishes source head constraints from canonical internal trait refs.
fn is_head_generic_bound(bound: &str) -> bool {
    let Some((subject, _)) = bound.split_once(':') else {
        return false;
    };
    let subject = subject.trim();
    !subject.is_empty()
        && subject
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

/// Appends Terlan doc comments to rendered interface text.
///
/// Inputs:
/// - `out`: rendered interface buffer being built.
/// - `marker`: doc-comment marker suffix, either `!` for module docs or `/`
///   for item docs.
/// - `docs`: normalized documentation blocks collected from source syntax.
///
/// Output:
/// - `out` contains comment-prefixed documentation lines followed by a blank
///   separator when at least one doc block is present.
///
/// Transformation:
/// - Splits multiline documentation blocks into physical lines and prefixes
///   every line with `//!` or `///` so generated `.typi` files remain valid
///   Terlan interface source.
fn push_doc_lines(out: &mut String, marker: &str, docs: &[String]) {
    for block in docs {
        for line in block.lines() {
            let line = line.trim_end();
            if line.is_empty() {
                out.push_str(&format!("//{}\n", marker));
            } else {
                out.push_str(&format!("//{} {}\n", marker, line));
            }
        }
    }
    if !docs.is_empty() {
        out.push('\n');
    }
}

/// Appends documentation immediately before a union alternative.
fn push_nested_doc_lines(out: &mut String, padding: &str, docs: &[String]) {
    for block in docs {
        for line in block.lines() {
            out.push_str(padding);
            out.push_str("///");
            if !line.trim().is_empty() {
                out.push(' ');
                out.push_str(line.trim_end());
            }
            out.push('\n');
        }
    }
}

/// Terminates the final rendered union alternative and preserves one blank line.
fn replace_last_newline_with_period(out: &mut String) {
    if out.ends_with('\n') {
        out.pop();
    }
    out.push_str(".\n");
}

/// Normalizes rendered type text for stable interface summaries.
///
/// Inputs:
/// - `input`: source-derived type or expression text.
///
/// Output:
/// - Stable, compact text with normalized bracket, comma, and whitespace
///   spacing.
///
/// Transformation:
/// - Uses public primary type paths and conservative whitespace cleanup.
pub(crate) fn normalize_type_text(input: &str) -> String {
    super::naming::public_type_text(input)
        .replace(" [", "[")
        .replace("[ ", "[")
        .replace(" ]", "]")
        .replace(" }", "}")
        .replace(" ,", ",")
        .replace(",", ", ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(", ]", "]")
}

/// Normalizes rendered expression text for interface constructor bodies.
///
/// Inputs:
/// - `input`: source-derived expression text.
///
/// Output:
/// - Stable, compact expression text.
///
/// Transformation:
/// - Trims only outer whitespace. Expression literals retain their internal
///   spacing and quoting; type-text normalization would corrupt strings that
///   contain commas or other type punctuation.
fn normalize_expr_text(input: &str) -> String {
    input.trim().to_string()
}
