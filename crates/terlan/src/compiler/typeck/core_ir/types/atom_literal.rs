/// Extracts the canonical `Atom["name"]` singleton primitive payload.
///
/// Inputs:
/// - `text`: normalized type annotation text.
///
/// Output:
/// - `Some(String)` for canonical `Atom["name"]` type literals.
/// - `None` for all other type expressions.
///
/// Transformation:
/// - Parses only the language-neutral symbolic singleton syntax and unescapes
///   the contained string literal without treating bare names as atoms.
pub(crate) fn atom_type_literal_payload(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("Atom[")?.strip_suffix(']')?.trim();
    parse_atom_string_literal(inner)
}

/// Parses a string payload used by `Atom["name"]`.
///
/// Inputs:
/// - `text`: candidate string literal source including quotes.
///
/// Output:
/// - `Some(String)` with the unescaped payload when the literal is non-empty.
/// - `None` for non-string or empty atom payloads.
///
/// Transformation:
/// - Performs the small escape handling needed by type-level atom primitives.
fn parse_atom_string_literal(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    if inner.is_empty() {
        return None;
    }
    let mut output = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                match escaped {
                    '"' => output.push('"'),
                    '\\' => output.push('\\'),
                    'n' => output.push('\n'),
                    'r' => output.push('\r'),
                    't' => output.push('\t'),
                    other => output.push(other),
                }
            }
        } else if ch == '"' {
            return None;
        } else {
            output.push(ch);
        }
    }
    Some(output)
}
