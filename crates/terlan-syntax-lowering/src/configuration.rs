//! Metadata semantics from generated concrete syntax; no token cursor or grammar.
use super::*;

/// Converts a recognized metadata block into configuration entries.
/// Integer values use the caller-provided normalization function.
pub fn lower_metadata(
    source: &str,
    node: &SyntaxNode,
    normalize_integer: impl Fn(&str) -> String,
) -> Result<Vec<SyntaxConfigEntryOutput>> {
    if rule(node) != Some("MetadataBlock") {
        return Err(error(node, "expected metadata block"));
    }
    rules(node)
        .filter(|part| rule(part) == Some("ConfigEntry"))
        .map(|part| entry(source, part, &normalize_integer))
        .collect()
}

fn entry(
    source: &str,
    node: &SyntaxNode,
    normalize: &impl Fn(&str) -> String,
) -> Result<SyntaxConfigEntryOutput> {
    let key = rules(node)
        .find(|part| rule(part) == Some("ConfigKey"))
        .ok_or_else(|| error(node, "missing metadata key"))?;
    let key = rules(key)
        .filter(|part| rule(part) == Some("ConfigKeyName"))
        .map(|part| spelling(source, part).map(str::to_owned))
        .collect::<Result<Vec<_>>>()?
        .join(".");
    let value = rules(node)
        .find(|part| rule(part) == Some("ConfigValue"))
        .ok_or_else(|| error(node, "missing metadata value"))?;
    Ok(SyntaxConfigEntryOutput {
        key,
        value: value_output(source, value, normalize)?,
    })
}

fn value_output(
    source: &str,
    node: &SyntaxNode,
    normalize: &impl Fn(&str) -> String,
) -> Result<SyntaxConfigValueOutput> {
    use SyntaxConfigValueOutput as Value;
    let value = rules(node)
        .next()
        .ok_or_else(|| error(node, "missing metadata value variant"))?;
    Ok(match rule(value) {
        Some("ConfigBool") => Value::Bool {
            value: spelling(source, value)? == "true",
        },
        Some("ConfigSymbol") => Value::Symbol {
            value: spelling(source, value)?.into(),
        },
        Some("Int") => Value::Int {
            value: normalize(spelling(source, value)?),
        },
        Some("Float") => Value::Float {
            value: spelling(source, value)?.into(),
        },
        Some("StringLiteral") => Value::String {
            value: spelling(source, value)?.into(),
        },
        Some("ConfigList") => Value::List {
            values: rules(value)
                .filter(|part| rule(part) == Some("ConfigValue"))
                .map(|part| value_output(source, part, normalize))
                .collect::<Result<_>>()?,
        },
        Some("ConfigMap") => Value::Map {
            entries: rules(value)
                .filter(|part| rule(part) == Some("ConfigMapEntry"))
                .map(|part| entry(source, part, normalize))
                .collect::<Result<_>>()?,
        },
        _ => return Err(error(value, "unknown metadata value variant")),
    })
}
