//! Source spelling of a trait application with a known receiver.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum Header<'a> {
    For(&'a [String]),
    Implements,
}

impl<'a> Header<'a> {
    fn binders(self) -> &'a [String] {
        match self {
            Self::For(binders) => binders,
            Self::Implements => &[],
        }
    }

    fn origin(self, target: &str) -> String {
        match self {
            Self::For(_) => format!("`for {target}`"),
            Self::Implements => format!("the declaration of `{target}`"),
        }
    }
}

/// Internal references include every trait argument. Inserting only when
/// exactly one is absent keeps repeated resolution of an interface idempotent.
pub(super) fn complete(
    reference: &mut String,
    target: &str,
    owners: &OwnerScope<'_>,
    source: Option<(&mut Vec<Diagnostic>, Span, Header<'_>)>,
) {
    let text = reference.trim();
    let (name, mut args) = trait_application(text).unwrap_or((text, Vec::new()));
    let Some(owner) = owners.get(name) else {
        return;
    };
    if let Some((diagnostics, span, site)) = source {
        if args.len() == owner.arity {
            let supplied = args.remove(owner.index);
            // A structural implication is the only declaration of the evidence
            // required by the body. It may constrain the target, never replace it.
            if site.binders().iter().any(|binder| {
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
            let suggested = match site {
                Header::For(_) => format!("{replacement} for {target}"),
                Header::Implements => format!("implements {replacement}"),
            };
            let origin = site.origin(target);
            diagnostics.push(Diagnostic {
                span,
                message: format!("trait `{name}` takes its receiver type from {origin}. Remove the explicit receiver argument `{supplied}` and use `{suggested}`"),
            });
            return;
        }
        if args.len() + 1 != owner.arity {
            diagnostics.push(Diagnostic {
                span,
                message: format!("trait `{name}` expects {} explicit type argument(s), found {}. The receiver comes from {}", owner.arity - 1, args.len(), site.origin(target)),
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

pub(super) fn resolve_header(
    reference: &mut crate::terlan_syntax::SyntaxTypeOutput,
    target: &str,
    site: Header<'_>,
    owners: &OwnerScope<'_>,
    diagnostics: Option<&mut Vec<Diagnostic>>,
) {
    owners.qualify_head(&mut reference.text);
    complete(
        &mut reference.text,
        target,
        owners,
        diagnostics.map(|sink| (sink, reference.span.into(), site)),
    );
}
