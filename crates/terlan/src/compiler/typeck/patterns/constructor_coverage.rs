//! Coverage uses resolved constructor identities, never import alias spellings.

use super::constructors::explicit_constructor_coverage_pattern;
use super::{ExprInferContext, SyntaxPatternKind, SyntaxPatternOutput, Type};

/// Resolves imported constructor heads in a private copy used by coverage.
pub(in crate::compiler::typeck) fn resolve_coverage_pattern(
    pattern: &mut SyntaxPatternOutput,
    ctx: &ExprInferContext<'_>,
) {
    for child in &mut pattern.children {
        resolve_coverage_pattern(child, ctx);
    }
    for field in &mut pattern.fields {
        resolve_coverage_pattern(&mut field.value, ctx);
    }
    if pattern.kind == SyntaxPatternKind::Record {
        if let Some(name) = pattern.text.as_ref() {
            let (module, resolved_name) = match ctx.imported_type_names.get(name) {
                Some(imported) => (imported.module.clone(), imported.name.clone()),
                None => super::split_module_name(name),
            };
            // Local entries in imported_type_names deliberately have no module.
            // Resolve them through their own project interface before consulting
            // global short names, which may collide with sibling exports.
            let module = module.or_else(|| {
                ctx.interface_map
                    .get(ctx.current_module)
                    .filter(|interface| interface.struct_fields.contains_key(&resolved_name))
                    .map(|_| ctx.current_module.to_owned())
            });
            let args = ctx
                .struct_schemes
                .get(name)
                .map(|scheme| scheme.params.iter().copied().map(Type::Var).collect())
                .unwrap_or_default();
            // Use the same alias environment as the covered variants. A local
            // struct stays local in a single-module check and becomes qualified
            // when its project interface supplies that canonical identity.
            let nominal = Type::Named {
                module,
                name: resolved_name,
                args,
            };
            if let Type::Named { module, name, .. } =
                super::super::expand_interface_global_aliases(&nominal, ctx.aliases)
            {
                pattern.text =
                    Some(module.map_or(name.clone(), |module| format!("{module}.{name}")));
            }
        }
    }
    if pattern.kind == SyntaxPatternKind::Constructor {
        if let Some(name) = pattern.text.as_ref() {
            if let Some(structural) =
                explicit_constructor_coverage_pattern(name, &pattern.children, ctx)
            {
                *pattern = structural;
                return;
            }
            if !ctx.constructors.contains_key(name) {
                if let Some(imported) = ctx.constructor_aliases.get(name) {
                    if let Some(module) = imported.module.as_ref() {
                        pattern.text = Some(format!("{module}.{}", imported.name));
                    }
                }
            }
        }
    }
}
