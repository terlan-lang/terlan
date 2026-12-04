use super::{require_docs, MissingDocError};
use crate::terlan_syntax::{SyntaxTypeOutput, SyntaxValuedUnionArmOutput};

/// Requires documentation on every public closed-union alternative.
pub(super) fn validate_union_alternative_docs(
    name: &str,
    is_public: bool,
    variants: &[SyntaxTypeOutput],
    valued_arms: &[SyntaxValuedUnionArmOutput],
) -> Result<(), MissingDocError> {
    if is_public && variants.len() > 1 {
        for variant in variants {
            require_docs(
                true,
                &variant.docs,
                format!(
                    "missing docs for public union alternative `{}.{}`",
                    name, variant.text
                ),
                variant.span.start,
                variant.span.end,
            )?;
        }
    }
    for arm in valued_arms {
        require_docs(
            is_public,
            &arm.docs,
            format!(
                "missing docs for public valued-union alternative `{}.{}`",
                name, arm.name
            ),
            arm.span.start,
            arm.span.end,
        )?;
    }
    Ok(())
}
