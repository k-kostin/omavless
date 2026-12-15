// SPDX-License-Identifier: MIT
pub(super) fn hex(raw: &str, bytes: usize) -> bool {
    raw.len() == bytes * 2
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && raw.bytes().any(|b| b != b'0')
}
pub(super) fn hash(raw: &str) -> Result<[u8; 32], ()> {
    if !hex(raw, 32) {
        return Err(());
    }
    let mut result = [0; 32];
    for (out, pair) in result.iter_mut().zip(raw.as_bytes().as_chunks::<2>().0) {
        let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
        *out = digit(pair[0]) * 16 + digit(pair[1]);
    }
    Ok(result)
}
pub(super) fn tool(raw: &str, prefix: &str) -> bool {
    raw.starts_with(prefix) && raw.len() <= 128 && raw.bytes().all(|b| (32..=126).contains(&b))
}
pub(super) fn go_tool(raw: &str, arch: &str) -> bool {
    let Some(version) = raw
        .strip_prefix("go version go1.")
        .and_then(|s| s.strip_suffix(&format!(" linux/{arch}")))
    else {
        return false;
    };
    let (version, suffix) = version
        .split_once('-')
        .map_or((version, None), |(v, s)| (v, Some(s)));
    let Some((minor, patch)) = version.split_once('.') else {
        return false;
    };
    [minor, patch]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && suffix.is_none_or(|s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':')
        })
        && raw.len() <= 128
}
