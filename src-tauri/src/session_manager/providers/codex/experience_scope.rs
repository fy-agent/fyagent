//! This compares native bindings. A JSON field cannot create one.
use super::{experience_hook::Event, experience_source::Scope};
use crate::session_manager::migrate::identity::validate_identity_field;

pub(super) fn valid_scope_id(value: &str) -> bool {
    value.trim() == value && value != "*" && validate_identity_field("scope", value).is_ok()
}

fn valid_windows_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.ends_with(' ')
        && !seg.ends_with('.')
        && !seg
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
}

fn valid_windows_segments(rest: &str, min_segments: usize) -> bool {
    let mut count = 0usize;
    for seg in rest.split('\\') {
        if !valid_windows_segment(seg) {
            return false;
        }
        count += 1;
    }
    count >= min_segments
}

/// Pure syntactic check that `dir` is already a canonical non-root directory path
/// (POSIX or Windows) without performing filesystem I/O.
fn is_canonical_directory(dir: &str) -> bool {
    if !valid_scope_id(dir) {
        return false;
    }
    if let Some(rest) = dir.strip_prefix('/') {
        if rest.is_empty() || rest.contains('\\') || rest.starts_with('/') || rest.ends_with('/') {
            return false;
        }
        return rest
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..");
    }

    if dir.contains('/') || dir.ends_with('\\') {
        return false;
    }
    let bytes = dir.as_bytes();
    if let Some(rest) = dir.strip_prefix(r"\\?\UNC\") {
        return valid_windows_segments(rest, 2);
    }
    if bytes.len() > 7
        && dir.starts_with(r"\\?\")
        && bytes[4].is_ascii_uppercase()
        && bytes.get(5..7) == Some(br":\")
    {
        return valid_windows_segments(&dir[7..], 1);
    }
    if bytes.len() > 3 && bytes[0].is_ascii_uppercase() && bytes.get(1..3) == Some(br":\") {
        return valid_windows_segments(&dir[3..], 1);
    }
    if let Some(rest) = dir.strip_prefix(r"\\") {
        if !rest.starts_with(r"?\") && !rest.starts_with(r".\") && !rest.starts_with('\\') {
            return valid_windows_segments(rest, 2);
        }
    }
    false
}

pub(super) fn matches(scope: Scope<'_>, current: Scope<'_>, event: &Event) -> bool {
    scope == current
        && current.grant_epoch > 0
        && current.directory == event.cwd
        && is_canonical_directory(current.directory)
        && current.thread == event.session_id
        && current.turn == event.turn_id
        && [
            scope.desktop_user,
            scope.account,
            scope.project,
            scope.directory,
            scope.work_kind,
            scope.task,
            scope.thread,
            scope.turn,
        ]
        .into_iter()
        .all(valid_scope_id)
}
