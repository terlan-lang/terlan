const MAX_NESTING: usize = 128;

/// Returns the first backslash whose escape is not part of Terlan's
/// source-string contract.
pub fn invalid_escape(chars: &[char], start: usize, end: usize) -> Option<usize> {
    let mut index = start.saturating_add(1);
    while index + 1 < end {
        if chars[index] != '\\' {
            index += 1;
            continue;
        }
        match chars[index + 1] {
            '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' => index += 2,
            '$' if chars.get(index + 2) == Some(&'{') => index += 2,
            'u' if index + 6 <= end.saturating_sub(1)
                && chars[index + 2..index + 6]
                    .iter()
                    .all(|digit| digit.is_ascii_hexdigit()) =>
            {
                index += 6;
            }
            _ => return Some(index),
        }
    }
    None
}

/// Returns the exclusive end of a quoted string, including expression islands.
pub fn string_end(chars: &[char], start: usize, depth: usize) -> Option<usize> {
    if depth >= MAX_NESTING || chars.get(start) != Some(&'"') {
        return None;
    }
    let mut index = start + 1;
    while let Some(ch) = chars.get(index) {
        match ch {
            '"' => return Some(index + 1),
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = expression_end(chars, index + 2, depth + 1)?;
            }
            _ => index += 1,
        }
    }
    None
}

/// Braces in nested strings and comments do not close expression islands.
pub fn expression_end(chars: &[char], mut index: usize, depth: usize) -> Option<usize> {
    let mut braces = 1usize;
    while let Some(&ch) = chars.get(index) {
        match ch {
            '"' => index = string_end(chars, index, depth)?,
            '/' if chars.get(index + 1) == Some(&'*') => {
                index += 2;
                while chars.get(index..index + 2) != Some(&['*', '/']) {
                    chars.get(index)?;
                    index += 1;
                }
                index += 2;
            }
            '%' | '/' if ch == '%' || chars.get(index + 1) == Some(&'/') => {
                while chars.get(index).is_some_and(|ch| *ch != '\n') {
                    index += 1;
                }
            }
            '{' => {
                braces += 1;
                index += 1;
            }
            '}' => {
                braces -= 1;
                index += 1;
                if braces == 0 {
                    return Some(index);
                }
            }
            _ => index += 1,
        }
    }
    None
}
