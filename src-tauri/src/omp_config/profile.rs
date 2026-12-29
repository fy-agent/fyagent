//! OMP 19.8.0 profile identifiers, including Windows device names on all
//! platforms. Compared with packages/utils/src/dirs.ts and the release CLI.
pub(crate) fn is_valid_profile(name: &str) -> bool {
    let b = name.as_bytes();
    let stem = name.split('.').next().unwrap_or("");
    !b.is_empty()
        && b.len() <= 64
        && b[b.len() - 1] != b'.'
        && matches!(b[0], b'a'..=b'z' | b'0'..=b'9')
        && b.iter()
            .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}
