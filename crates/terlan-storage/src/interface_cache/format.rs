use rusqlite::Error;

const MAX_DEPENDENCIES: usize = 65_536;

pub(super) fn encode_hash(value: u64) -> [u8; 8] {
    value.to_le_bytes()
}

pub(super) fn decode_hash(bytes: &[u8]) -> rusqlite::Result<u64> {
    Ok(u64::from_le_bytes(
        bytes.try_into().map_err(|_| Error::InvalidQuery)?,
    ))
}

pub(super) fn encode_dependencies(values: &[(String, u64)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for (module, hash) in values {
        bytes.extend_from_slice(&(module.len() as u32).to_le_bytes());
        bytes.extend_from_slice(module.as_bytes());
        bytes.extend_from_slice(&hash.to_le_bytes());
    }
    bytes
}

pub(super) fn decode_dependencies(bytes: &[u8]) -> rusqlite::Result<Vec<(String, u64)>> {
    let mut cursor = 0;
    let count = read_u32(bytes, &mut cursor)? as usize;
    if count > MAX_DEPENDENCIES {
        return Err(Error::InvalidQuery);
    }
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let length = read_u32(bytes, &mut cursor)? as usize;
        let end = cursor.checked_add(length).ok_or(Error::InvalidQuery)?;
        let module = std::str::from_utf8(bytes.get(cursor..end).ok_or(Error::InvalidQuery)?)
            .map_err(|_| Error::InvalidQuery)?
            .to_string();
        cursor = end;
        let end = cursor.checked_add(8).ok_or(Error::InvalidQuery)?;
        let hash = decode_hash(bytes.get(cursor..end).ok_or(Error::InvalidQuery)?)?;
        cursor = end;
        values.push((module, hash));
    }
    if cursor != bytes.len() {
        return Err(Error::InvalidQuery);
    }
    Ok(values)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> rusqlite::Result<u32> {
    let end = cursor.checked_add(4).ok_or(Error::InvalidQuery)?;
    let value = u32::from_le_bytes(
        bytes
            .get(*cursor..end)
            .ok_or(Error::InvalidQuery)?
            .try_into()
            .map_err(|_| Error::InvalidQuery)?,
    );
    *cursor = end;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_format_round_trips_hash_extremes() {
        let values = vec![
            ("app.Empty".to_string(), 0),
            ("std.core.Int".to_string(), u64::MAX),
        ];
        assert_eq!(
            decode_dependencies(&encode_dependencies(&values)).unwrap(),
            values
        );
        assert_eq!(decode_hash(&encode_hash(u64::MAX)).unwrap(), u64::MAX);
    }

    #[test]
    fn dependency_format_rejects_malformed_bounds_and_text() {
        assert!(decode_hash(&[0; 7]).is_err());
        assert!(decode_dependencies(&[]).is_err());
        assert!(decode_dependencies(&65_537_u32.to_le_bytes()).is_err());

        let mut truncated = 1_u32.to_le_bytes().to_vec();
        truncated.extend_from_slice(&4_u32.to_le_bytes());
        truncated.extend_from_slice(b"app");
        assert!(decode_dependencies(&truncated).is_err());

        let mut invalid_utf8 = 1_u32.to_le_bytes().to_vec();
        invalid_utf8.extend_from_slice(&1_u32.to_le_bytes());
        invalid_utf8.push(0xff);
        invalid_utf8.extend_from_slice(&0_u64.to_le_bytes());
        assert!(decode_dependencies(&invalid_utf8).is_err());

        let mut trailing = encode_dependencies(&[]);
        trailing.push(0);
        assert!(decode_dependencies(&trailing).is_err());
    }
}
