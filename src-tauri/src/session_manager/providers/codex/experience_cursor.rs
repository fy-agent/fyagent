//! Pure incremental tailing cursor for newly appended Codex rollout lines.
//!
//! This module performs zero filesystem I/O and never scans history. Callers
//! supply a previously persisted [`Cursor`], a [`Snapshot`] verified to come
//! from one consistent read of the bound file, and a single-line verification
//! closure. The cursor advances strictly along complete `\n`-terminated lines
//! only after the caller's closure accepts each line and ordinal monotonicity
//! holds.

/// Default single-line byte cap (including trailing `\n`), matching
/// `experience_source::line`.
pub(super) const DEFAULT_MAX_LINE_BYTES: usize = 64 * 1024;

/// Default maximum byte length accepted in a single [`consume`] call (4 MiB).
pub(super) const DEFAULT_MAX_CHUNK_BYTES: usize = 4 * 1024 * 1024;

/// Persistent binding and progress state for tailing one Codex rollout file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Non-empty caller-supplied OS file identity token (e.g. device/inode or
    /// volume/file-id stamp). Changes indicate file rotation or replacement.
    pub file_identity: String,
    /// Monotonic non-zero binding generation; `0` is rejected as uninitialized.
    pub generation: u64,
    /// Byte offset of the next unread byte in the bound file.
    pub offset: u64,
    /// Highest `ordinal` accepted so far under this binding, if any.
    pub accepted_ordinal: Option<u64>,
}

impl Cursor {
    /// Validates and constructs a cursor bound to `file_identity` and `generation`.
    pub fn bind(
        file_identity: impl Into<String>,
        generation: u64,
        offset: u64,
        accepted_ordinal: Option<u64>,
    ) -> Result<Self, CursorStatus> {
        let cursor = Self {
            file_identity: file_identity.into(),
            generation,
            offset,
            accepted_ordinal,
        };
        if validate_cursor(&cursor) {
            Ok(cursor)
        } else {
            Err(CursorStatus::InvalidCursor)
        }
    }
}

/// Caller-confirmed byte slice from one consistent snapshot of the bound file.
#[derive(Clone, Copy)]
pub struct Snapshot<'a> {
    /// File identity observed on the snapshot handle/metadata.
    pub file_identity: &'a str,
    /// Caller-side binding generation expected to match [`Cursor::generation`].
    pub generation: u64,
    /// Must be `true` only when pre-read and post-read identity/metadata checks
    /// confirm `bytes` came from a single consistent file snapshot.
    pub snapshot_confirmed: bool,
    /// Total file byte length observed in that confirmed snapshot.
    pub file_len: u64,
    /// File byte offset where `bytes` starts (must equal `cursor.offset`).
    pub chunk_offset: u64,
    /// Newly observed bytes starting at `chunk_offset`.
    pub bytes: &'a [u8],
}

/// Safety bounds enforced by [`consume`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Limits {
    /// Maximum byte length of a single line, including its trailing `\n`.
    pub(super) max_line_bytes: usize,
    /// Maximum byte length of `snapshot.bytes` processed in one call.
    pub(super) max_chunk_bytes: usize,
    /// Optional cap on accepted complete lines per [`consume`] call.
    pub(super) max_lines: Option<usize>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            max_chunk_bytes: DEFAULT_MAX_CHUNK_BYTES,
            max_lines: None,
        }
    }
}

/// Single complete UTF-8 line presented to the caller's verification closure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Line<'a> {
    /// Byte offset in the bound file where this line starts.
    pub(super) start_offset: u64,
    /// Byte offset in the bound file immediately after the trailing `\n`.
    pub(super) end_offset: u64,
    /// Highest `ordinal` already accepted prior to this line, if any.
    pub(super) previous_ordinal: Option<u64>,
    /// Raw line bytes with the trailing `\n` (and optional `\r`) intact.
    pub(super) raw_with_newline: &'a [u8],
    /// Validated UTF-8 line content with the trailing `\n` (and optional `\r`) stripped.
    pub(super) text: &'a str,
}

/// Closed-set verification decision returned by the caller's per-line closure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineVerdict {
    /// Line verified and accepted; cursor may advance past it and record `ordinal`.
    Accept { ordinal: u64 },
    /// Line content failed parsing or integrity checks (e.g., invalid JSON or duplicate keys).
    Corrupt,
    /// Line violated ordering invariants (e.g., ordinal regression or duplicate).
    OutOfOrder,
    /// Line exceeded caller-specific limits or unsupported bounds.
    LimitExceeded,
    /// Line could not be confirmed yet (e.g., missing parent session or deferred persistence);
    /// halt before this line without skipping or advancing.
    Deferred,
}

/// Closed-set status returned by [`consume`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStatus {
    /// Reached `snapshot.file_len` with all new bytes verified as complete lines.
    CaughtUp,
    /// Stopped at the last complete `\n` before an incomplete trailing line.
    IncompleteTail,
    /// Consumed the entire bounded chunk (`end_offset < snapshot.file_len`).
    MoreAvailable,
    /// Stopped after accepting `limits.max_lines` while more bytes remain in `snapshot.bytes`.
    BatchLimitReached,
    /// Halted before a complete or partial line exceeding `limits.max_line_bytes`
    /// or rejected by the closure with [`LineVerdict::LimitExceeded`].
    LineTooLong,
    /// Rejected `snapshot.bytes` because its length exceeded `limits.max_chunk_bytes`.
    ChunkTooLarge,
    /// Halted before a malformed line (invalid UTF-8, NUL/bare-CR, empty line, or
    /// [`LineVerdict::Corrupt`]); never skips to subsequent lines.
    CorruptLine,
    /// Halted before a line whose ordinal is not strictly greater than the previously
    /// accepted ordinal, or where the closure returned [`LineVerdict::OutOfOrder`].
    OutOfOrder,
    /// Halted before a line where the closure returned [`LineVerdict::Deferred`].
    Deferred,
    /// Snapshot `file_identity` differed from `cursor.file_identity`.
    FileReplaced,
    /// Snapshot `generation` differed from `cursor.generation`.
    GenerationMismatch,
    /// Snapshot `file_len` was smaller than `cursor.offset`.
    Truncated,
    /// Caller did not confirm a single consistent snapshot (`!snapshot_confirmed`).
    SnapshotUnconfirmed,
    /// Snapshot offsets/lengths were inconsistent with `cursor.offset` or `file_len`.
    SnapshotMismatch,
    /// Stored cursor binding invariants failed validation.
    InvalidCursor,
    /// Provided [`Limits`] had zero bounds.
    InvalidLimits,
}

impl CursorStatus {
    /// Stable snake_case identifier for diagnostics and telemetry.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CaughtUp => "caught_up",
            Self::IncompleteTail => "incomplete_tail",
            Self::MoreAvailable => "more_available",
            Self::BatchLimitReached => "batch_limit_reached",
            Self::LineTooLong => "line_too_long",
            Self::ChunkTooLarge => "chunk_too_large",
            Self::CorruptLine => "corrupt_line",
            Self::OutOfOrder => "out_of_order",
            Self::Deferred => "deferred",
            Self::FileReplaced => "file_replaced",
            Self::GenerationMismatch => "generation_mismatch",
            Self::Truncated => "truncated",
            Self::SnapshotUnconfirmed => "snapshot_unconfirmed",
            Self::SnapshotMismatch => "snapshot_mismatch",
            Self::InvalidCursor => "invalid_cursor",
            Self::InvalidLimits => "invalid_limits",
        }
    }
}

/// Result of a single [`consume`] step: updated cursor, closed-set status, and
/// count of complete lines accepted in this step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ConsumeOutcome {
    pub(super) cursor: Cursor,
    pub(super) status: CursorStatus,
    pub(super) accepted_lines: usize,
}

fn valid_identity(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn validate_cursor(cursor: &Cursor) -> bool {
    valid_identity(&cursor.file_identity)
        && cursor.generation > 0
        && !(cursor.offset == 0 && cursor.accepted_ordinal.is_some())
}

fn validate_limits(limits: Limits) -> bool {
    limits.max_line_bytes > 0 && limits.max_chunk_bytes > 0 && limits.max_lines != Some(0)
}

fn halt(cursor: Cursor, status: CursorStatus, accepted_lines: usize) -> ConsumeOutcome {
    ConsumeOutcome {
        cursor,
        status,
        accepted_lines,
    }
}

fn precheck_snapshot(
    cursor: &Cursor,
    snapshot: Snapshot<'_>,
    limits: Limits,
) -> Option<CursorStatus> {
    if !validate_cursor(cursor) {
        return Some(CursorStatus::InvalidCursor);
    }
    if !validate_limits(limits) {
        return Some(CursorStatus::InvalidLimits);
    }
    if !snapshot.snapshot_confirmed {
        return Some(CursorStatus::SnapshotUnconfirmed);
    }
    if !valid_identity(snapshot.file_identity) {
        return Some(CursorStatus::SnapshotMismatch);
    }
    if snapshot.file_identity != cursor.file_identity {
        return Some(CursorStatus::FileReplaced);
    }
    if snapshot.generation != cursor.generation {
        return Some(CursorStatus::GenerationMismatch);
    }
    if snapshot.file_len < cursor.offset {
        return Some(CursorStatus::Truncated);
    }
    if snapshot.chunk_offset != cursor.offset {
        return Some(CursorStatus::SnapshotMismatch);
    }
    let Ok(chunk_len) = u64::try_from(snapshot.bytes.len()) else {
        return Some(CursorStatus::SnapshotMismatch);
    };
    let Some(chunk_end) = snapshot.chunk_offset.checked_add(chunk_len) else {
        return Some(CursorStatus::SnapshotMismatch);
    };
    if chunk_end > snapshot.file_len
        || (snapshot.file_len > cursor.offset && snapshot.bytes.is_empty())
    {
        return Some(CursorStatus::SnapshotMismatch);
    }
    if snapshot.bytes.len() > limits.max_chunk_bytes {
        return Some(CursorStatus::ChunkTooLarge);
    }
    None
}

/// Consumes newly appended complete lines from a caller-confirmed snapshot chunk.
///
/// Advances the returned [`Cursor`] line by line only when `verify_line` returns
/// [`LineVerdict::Accept`] and the line's `ordinal` strictly increases. Halts
/// immediately before any incomplete tail, oversized line, corrupt line,
/// out-of-order ordinal, or deferred decision without skipping ahead or
/// scanning history.
#[must_use]
pub(super) fn consume<F>(
    cursor: &Cursor,
    snapshot: Snapshot<'_>,
    limits: Limits,
    mut verify_line: F,
) -> ConsumeOutcome
where
    F: FnMut(Line<'_>) -> LineVerdict,
{
    if let Some(status) = precheck_snapshot(cursor, snapshot, limits) {
        return halt(cursor.clone(), status, 0);
    }

    let mut next = cursor.clone();
    let mut accepted_lines = 0usize;
    let mut pos = 0usize;
    let bytes = snapshot.bytes;

    while pos < bytes.len() {
        if limits
            .max_lines
            .is_some_and(|limit| accepted_lines >= limit)
        {
            return halt(next, CursorStatus::BatchLimitReached, accepted_lines);
        }

        let remaining = &bytes[pos..];
        let Some(rel_nl) = remaining.iter().position(|&b| b == b'\n') else {
            // A newline-less tail of length >= max_line_bytes can never complete
            // within max_line_bytes once '\n' is appended.
            let status = if remaining.len() >= limits.max_line_bytes {
                CursorStatus::LineTooLong
            } else {
                CursorStatus::IncompleteTail
            };
            return halt(next, status, accepted_lines);
        };

        let line_len = rel_nl + 1;
        if line_len > limits.max_line_bytes {
            return halt(next, CursorStatus::LineTooLong, accepted_lines);
        }

        let raw_with_newline = &remaining[..line_len];
        let without_nl = &raw_with_newline[..rel_nl];
        let without_crlf = without_nl.strip_suffix(b"\r").unwrap_or(without_nl);

        // Validate UTF-8 only on complete '\n'-terminated lines so a multi-byte
        // UTF-8 sequence split mid-write at EOF waits cleanly as IncompleteTail.
        let Ok(text) = std::str::from_utf8(without_crlf) else {
            return halt(next, CursorStatus::CorruptLine, accepted_lines);
        };
        if text.trim().is_empty() || text.bytes().any(|b| b == b'\r' || b == 0) {
            return halt(next, CursorStatus::CorruptLine, accepted_lines);
        }

        let Some(end_offset) = next.offset.checked_add(line_len as u64) else {
            return halt(next, CursorStatus::SnapshotMismatch, accepted_lines);
        };

        let line = Line {
            start_offset: next.offset,
            end_offset,
            previous_ordinal: next.accepted_ordinal,
            raw_with_newline,
            text,
        };

        match verify_line(line) {
            LineVerdict::Accept { ordinal } => {
                if next.accepted_ordinal.is_some_and(|prev| ordinal <= prev) {
                    return halt(next, CursorStatus::OutOfOrder, accepted_lines);
                }
                next.offset = end_offset;
                next.accepted_ordinal = Some(ordinal);
                accepted_lines += 1;
                pos += line_len;
            }
            LineVerdict::Corrupt => {
                return halt(next, CursorStatus::CorruptLine, accepted_lines);
            }
            LineVerdict::OutOfOrder => {
                return halt(next, CursorStatus::OutOfOrder, accepted_lines);
            }
            LineVerdict::LimitExceeded => {
                return halt(next, CursorStatus::LineTooLong, accepted_lines);
            }
            LineVerdict::Deferred => {
                return halt(next, CursorStatus::Deferred, accepted_lines);
            }
        }
    }

    let status = if next.offset == snapshot.file_len {
        CursorStatus::CaughtUp
    } else {
        CursorStatus::MoreAvailable
    };
    halt(next, status, accepted_lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor_at(offset: u64, accepted_ordinal: Option<u64>) -> Cursor {
        Cursor::bind("u:100:200", 1, offset, accepted_ordinal).unwrap()
    }

    fn snap(chunk_offset: u64, file_len: u64, bytes: &[u8]) -> Snapshot<'_> {
        Snapshot {
            file_identity: "u:100:200",
            generation: 1,
            snapshot_confirmed: true,
            file_len,
            chunk_offset,
            bytes,
        }
    }

    fn parse_synthetic_ordinal(line: Line<'_>) -> LineVerdict {
        // Synthetic test validator: "<ord>:corrupt" or "<ord>:defer" or "<ord>:<msg>"
        if let Some((ord_str, tag)) = line.text.split_once(':') {
            let Ok(ordinal) = ord_str.parse::<u64>() else {
                return LineVerdict::Corrupt;
            };
            match tag {
                "corrupt" => LineVerdict::Corrupt,
                "defer" => LineVerdict::Deferred,
                "ooo" => LineVerdict::OutOfOrder,
                "over" => LineVerdict::LimitExceeded,
                _ => LineVerdict::Accept { ordinal },
            }
        } else {
            LineVerdict::Corrupt
        }
    }

    #[test]
    fn incremental_complete_lines_and_half_line_resume() {
        let part1 = b"0:meta\n1:start\r\n2:context\n3:half";
        let c0 = cursor_at(0, None);
        let mut seen = Vec::new();
        let out1 = consume(
            &c0,
            snap(0, part1.len() as u64, part1),
            Limits::default(),
            |line| {
                seen.push((line.start_offset, line.end_offset, line.text.to_string()));
                parse_synthetic_ordinal(line)
            },
        );
        // "0:meta\n" (7) + "1:start\r\n" (9) + "2:context\n" (10) = 26
        assert_eq!(out1.status, CursorStatus::IncompleteTail);
        assert_eq!(out1.accepted_lines, 3);
        assert_eq!(out1.cursor.offset, 26);
        assert_eq!(out1.cursor.accepted_ordinal, Some(2));
        assert_eq!(
            seen,
            vec![
                (0, 7, "0:meta".to_string()),
                (7, 16, "1:start".to_string()),
                (16, 26, "2:context".to_string()),
            ]
        );

        let full = b"0:meta\n1:start\r\n2:context\n3:half_done\n4:end\n";
        let resume_slice = &full[out1.cursor.offset as usize..];
        let mut seen2 = Vec::new();
        let out2 = consume(
            &out1.cursor,
            snap(out1.cursor.offset, full.len() as u64, resume_slice),
            Limits::default(),
            |line| {
                seen2.push((
                    line.previous_ordinal,
                    line.raw_with_newline.ends_with(b"\n"),
                    line.text.to_string(),
                ));
                parse_synthetic_ordinal(line)
            },
        );
        assert_eq!(out2.status, CursorStatus::CaughtUp);
        assert_eq!(out2.accepted_lines, 2);
        assert_eq!(out2.cursor.offset, full.len() as u64);
        assert_eq!(out2.cursor.accepted_ordinal, Some(4));
        assert_eq!(
            seen2,
            vec![
                (Some(2), true, "3:half_done".to_string()),
                (Some(3), true, "4:end".to_string()),
            ]
        );
    }

    #[test]
    fn split_multibyte_utf8_tail_waits_cleanly_until_newline() {
        let complete = "0:ok\n1:以后记住".as_bytes();
        // Truncate right in the middle of the 3-byte UTF-8 char '住'.
        let part1 = &complete[..complete.len() - 1];
        let c0 = cursor_at(0, None);
        let out1 = consume(
            &c0,
            snap(0, part1.len() as u64, part1),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out1.status, CursorStatus::IncompleteTail);
        assert_eq!(out1.accepted_lines, 1);
        assert_eq!(out1.cursor.offset, 5);
        assert_eq!(out1.cursor.accepted_ordinal, Some(0));

        let full = "0:ok\n1:以后记住\n".as_bytes();
        let out2 = consume(
            &out1.cursor,
            snap(out1.cursor.offset, full.len() as u64, &full[5..]),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out2.status, CursorStatus::CaughtUp);
        assert_eq!(out2.accepted_lines, 1);
        assert_eq!(out2.cursor.offset, full.len() as u64);
        assert_eq!(out2.cursor.accepted_ordinal, Some(1));
    }

    #[test]
    fn corrupt_interior_line_halts_without_skipping_trailing_valid_records() {
        let log = b"0:a\n1:b\n2:corrupt\n3:after_corrupt\n";
        let mut visited = Vec::new();
        let out = consume(
            &cursor_at(0, None),
            snap(0, log.len() as u64, log),
            Limits::default(),
            |line| {
                visited.push(line.text.to_string());
                parse_synthetic_ordinal(line)
            },
        );
        assert_eq!(out.status, CursorStatus::CorruptLine);
        assert_eq!(out.accepted_lines, 2);
        assert_eq!(out.cursor.offset, 8);
        assert_eq!(out.cursor.accepted_ordinal, Some(1));
        assert_eq!(visited, vec!["0:a", "1:b", "2:corrupt"]);

        // Re-running from the halted offset still stops at the corrupt line.
        let retry = consume(
            &out.cursor,
            snap(out.cursor.offset, log.len() as u64, &log[8..]),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(retry.status, CursorStatus::CorruptLine);
        assert_eq!(retry.accepted_lines, 0);
        assert_eq!(retry.cursor, out.cursor);
    }

    #[test]
    fn rejects_invalid_utf8_bare_cr_nul_and_blank_complete_lines() {
        for bad in [
            b"0:ok\n\xff\xfe\n1:tail\n".as_slice(),
            b"0:ok\nfoo\rbar\n1:tail\n".as_slice(),
            b"0:ok\nfoo\0bar\n1:tail\n".as_slice(),
            b"0:ok\n\n1:tail\n".as_slice(),
            b"0:ok\n   \r\n1:tail\n".as_slice(),
        ] {
            let mut visited = 0usize;
            let out = consume(
                &cursor_at(0, None),
                snap(0, bad.len() as u64, bad),
                Limits::default(),
                |line| {
                    visited += 1;
                    parse_synthetic_ordinal(line)
                },
            );
            assert_eq!(out.status, CursorStatus::CorruptLine);
            assert_eq!(out.accepted_lines, 1);
            assert_eq!(out.cursor.offset, 5);
            assert_eq!(out.cursor.accepted_ordinal, Some(0));
            assert_eq!(visited, 1);
        }
    }

    #[test]
    fn out_of_order_and_duplicate_ordinals_halt_without_advancing() {
        let dup = b"0:a\n2:b\n2:dup\n5:after\n";
        let out_dup = consume(
            &cursor_at(0, None),
            snap(0, dup.len() as u64, dup),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_dup.status, CursorStatus::OutOfOrder);
        assert_eq!(out_dup.accepted_lines, 2);
        assert_eq!(out_dup.cursor.offset, 8);
        assert_eq!(out_dup.cursor.accepted_ordinal, Some(2));

        // Non-contiguous strictly increasing ordinals (e.g. 0 -> 2 -> 5) are valid,
        // whereas regression (5 -> 4) halts before the regression.
        let reg = b"5:c\n4:back\n6:after\n";
        let out_reg = consume(
            &out_dup.cursor,
            snap(8, 8 + reg.len() as u64, reg),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_reg.status, CursorStatus::OutOfOrder);
        assert_eq!(out_reg.accepted_lines, 1);
        assert_eq!(out_reg.cursor.offset, 12);
        assert_eq!(out_reg.cursor.accepted_ordinal, Some(5));

        // Caller-reported OutOfOrder also halts without advancing.
        let caller_ooo = b"6:ooo\n7:after\n";
        let out_caller_ooo = consume(
            &out_reg.cursor,
            snap(12, 12 + caller_ooo.len() as u64, caller_ooo),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_caller_ooo.status, CursorStatus::OutOfOrder);
        assert_eq!(out_caller_ooo.accepted_lines, 0);
        // Regression from u64::MAX cannot overflow or wrap.
        let max_cursor = cursor_at(20, Some(u64::MAX));
        let at_max = format!("{}:dup\n", u64::MAX);
        let out_max = consume(
            &max_cursor,
            snap(20, 20 + at_max.len() as u64, at_max.as_bytes()),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_max.status, CursorStatus::OutOfOrder);
        assert_eq!(out_max.cursor, max_cursor);
    }

    #[test]
    fn callback_deferral_prevents_advancing_and_blocks_later_lines() {
        let log = b"0:a\n1:defer\n2:after\n";
        let mut seen = Vec::new();
        let out = consume(
            &cursor_at(0, None),
            snap(0, log.len() as u64, log),
            Limits::default(),
            |line| {
                seen.push(line.text.to_string());
                parse_synthetic_ordinal(line)
            },
        );
        assert_eq!(out.status, CursorStatus::Deferred);
        assert_eq!(out.accepted_lines, 1);
        assert_eq!(out.cursor.offset, 4);
        assert_eq!(out.cursor.accepted_ordinal, Some(0));
        assert_eq!(seen, vec!["0:a", "1:defer"]);
    }

    #[test]
    fn oversized_complete_or_incomplete_line_and_chunk_do_not_skip() {
        let limits = Limits {
            max_line_bytes: 8,
            max_chunk_bytes: 64,
            max_lines: None,
        };
        // "0:ok\n" (5) fits; "1:123456\n" (9) exceeds max_line_bytes=8.
        let over_complete = b"0:ok\n1:123456\n2:after\n";
        let mut seen = 0usize;
        let out1 = consume(
            &cursor_at(0, None),
            snap(0, over_complete.len() as u64, over_complete),
            limits,
            |line| {
                seen += 1;
                parse_synthetic_ordinal(line)
            },
        );
        assert_eq!(out1.status, CursorStatus::LineTooLong);
        assert_eq!(out1.accepted_lines, 1);
        assert_eq!(out1.cursor.offset, 5);
        assert_eq!(seen, 1);

        // Partial line already at 8 bytes without '\n' cannot fit with '\n' in <= 8.
        let over_tail = b"0:ok\n1:123456";
        let out2 = consume(
            &cursor_at(0, None),
            snap(0, over_tail.len() as u64, over_tail),
            limits,
            parse_synthetic_ordinal,
        );
        assert_eq!(out2.status, CursorStatus::LineTooLong);
        assert_eq!(out2.accepted_lines, 1);
        assert_eq!(out2.cursor.offset, 5);

        // Oversized chunk is rejected before reading any line.
        let huge = vec![b'a'; 65];
        let out3 = consume(
            &cursor_at(0, None),
            snap(0, huge.len() as u64, &huge),
            limits,
            |_| unreachable!(),
        );
        assert_eq!(out3.status, CursorStatus::ChunkTooLarge);
        assert_eq!(out3.accepted_lines, 0);
        assert_eq!(out3.cursor.offset, 0);

        // Caller-reported LimitExceeded also halts without skipping subsequent lines.
        let caller_over = b"0:ok\n1:over\n2:after\n";
        let out4 = consume(
            &cursor_at(0, None),
            snap(0, caller_over.len() as u64, caller_over),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out4.status, CursorStatus::LineTooLong);
        assert_eq!(out4.accepted_lines, 1);
        assert_eq!(out4.cursor.offset, 5);
    }

    #[test]
    fn batch_limit_and_partial_chunk_stop_cleanly_without_skipping() {
        let log = b"0:a\n1:b\n2:c\n";
        let out_batch = consume(
            &cursor_at(0, None),
            snap(0, log.len() as u64, log),
            Limits {
                max_lines: Some(2),
                ..Limits::default()
            },
            parse_synthetic_ordinal,
        );
        assert_eq!(out_batch.status, CursorStatus::BatchLimitReached);
        assert_eq!(out_batch.accepted_lines, 2);
        assert_eq!(out_batch.cursor.offset, 8);
        assert_eq!(out_batch.cursor.accepted_ordinal, Some(1));

        // Exact-fit batch (1 remaining line with max_lines=1) reaches CaughtUp.
        let out_last = consume(
            &out_batch.cursor,
            snap(8, log.len() as u64, &log[8..]),
            Limits {
                max_lines: Some(1),
                ..Limits::default()
            },
            parse_synthetic_ordinal,
        );
        assert_eq!(out_last.status, CursorStatus::CaughtUp);
        assert_eq!(out_last.accepted_lines, 1);
        assert_eq!(out_last.cursor.offset, 12);

        // Bounded prefix chunk shorter than file_len reports MoreAvailable.
        let out_prefix = consume(
            &cursor_at(0, None),
            snap(0, 20, b"0:a\n1:b\n"),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_prefix.status, CursorStatus::MoreAvailable);
        assert_eq!(out_prefix.accepted_lines, 2);
        assert_eq!(out_prefix.cursor.offset, 8);
    }

    #[test]
    fn file_replacement_generation_mismatch_truncation_and_snapshot_guards() {
        let base = cursor_at(10, Some(1));
        let payload = b"2:new\n";

        let replaced = consume(
            &base,
            Snapshot {
                file_identity: "u:100:999",
                ..snap(10, 16, payload)
            },
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(replaced.status, CursorStatus::FileReplaced);
        assert_eq!(replaced.cursor, base);

        let gen_mismatch = consume(
            &base,
            Snapshot {
                generation: 2,
                ..snap(10, 16, payload)
            },
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(gen_mismatch.status, CursorStatus::GenerationMismatch);
        assert_eq!(gen_mismatch.cursor, base);

        let truncated = consume(
            &base,
            snap(10, 4, b""),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(truncated.status, CursorStatus::Truncated);
        assert_eq!(truncated.cursor, base);

        let unconfirmed = consume(
            &base,
            Snapshot {
                snapshot_confirmed: false,
                ..snap(10, 16, payload)
            },
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(unconfirmed.status, CursorStatus::SnapshotUnconfirmed);
        assert_eq!(unconfirmed.cursor, base);

        // Attempting to re-scan from offset 0 or skip ahead is rejected.
        let rescan_history = consume(
            &base,
            snap(0, 16, b"0:old\n1:old\n2:new\n"),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(rescan_history.status, CursorStatus::SnapshotMismatch);

        let skip_ahead = consume(
            &base,
            snap(12, 16, b"new\n"),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(skip_ahead.status, CursorStatus::SnapshotMismatch);

        // File grew beyond cursor offset yet caller passed empty slice.
        let empty_for_grown = consume(
            &base,
            snap(10, 16, b""),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(empty_for_grown.status, CursorStatus::SnapshotMismatch);

        // Up-to-date snapshot at EOF succeeds cleanly with 0 accepted lines.
        let caught_up = consume(
            &base,
            snap(10, 10, b""),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(caught_up.status, CursorStatus::CaughtUp);
        assert_eq!(caught_up.accepted_lines, 0);
        assert_eq!(caught_up.cursor, base);

        // Chunk extending past snapshot file_len or blank snapshot identity is rejected.
        let over_eof = consume(
            &base,
            snap(10, 12, b"2:new\n"),
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(over_eof.status, CursorStatus::SnapshotMismatch);

        let blank_id = consume(
            &base,
            Snapshot {
                file_identity: "",
                ..snap(10, 16, payload)
            },
            Limits::default(),
            |_| unreachable!(),
        );
        assert_eq!(blank_id.status, CursorStatus::SnapshotMismatch);

        // Binding directly at an existing tail offset without scanning history works.
        let tail_cursor = cursor_at(500, None);
        let tail_line = b"42:tail_only\n";
        let out_tail = consume(
            &tail_cursor,
            snap(500, 500 + tail_line.len() as u64, tail_line),
            Limits::default(),
            parse_synthetic_ordinal,
        );
        assert_eq!(out_tail.status, CursorStatus::CaughtUp);
        assert_eq!(out_tail.accepted_lines, 1);
        assert_eq!(out_tail.cursor.offset, 500 + tail_line.len() as u64);
        assert_eq!(out_tail.cursor.accepted_ordinal, Some(42));
    }

    #[test]
    fn invalid_cursor_bindings_and_limits_fail_closed() {
        assert_eq!(
            Cursor::bind("", 1, 0, None),
            Err(CursorStatus::InvalidCursor)
        );
        assert_eq!(
            Cursor::bind(" u:1:2", 1, 0, None),
            Err(CursorStatus::InvalidCursor)
        );
        assert_eq!(
            Cursor::bind("u:1:2\n", 1, 0, None),
            Err(CursorStatus::InvalidCursor)
        );
        assert_eq!(
            Cursor::bind("u:1:2", 0, 0, None),
            Err(CursorStatus::InvalidCursor)
        );
        assert_eq!(
            Cursor::bind("u:1:2", 1, 0, Some(0)),
            Err(CursorStatus::InvalidCursor)
        );

        let invalid_raw = Cursor {
            file_identity: "u:1:2".to_string(),
            generation: 0,
            offset: 0,
            accepted_ordinal: None,
        };
        assert_eq!(
            consume(&invalid_raw, snap(0, 0, b""), Limits::default(), |_| {
                unreachable!()
            })
            .status,
            CursorStatus::InvalidCursor
        );

        let bad_limits = Limits {
            max_line_bytes: 0,
            ..Limits::default()
        };
        assert_eq!(
            consume(&cursor_at(0, None), snap(0, 0, b""), bad_limits, |_| {
                unreachable!()
            })
            .status,
            CursorStatus::InvalidLimits
        );

        let all_statuses = [
            (CursorStatus::CaughtUp, "caught_up"),
            (CursorStatus::IncompleteTail, "incomplete_tail"),
            (CursorStatus::MoreAvailable, "more_available"),
            (CursorStatus::BatchLimitReached, "batch_limit_reached"),
            (CursorStatus::LineTooLong, "line_too_long"),
            (CursorStatus::ChunkTooLarge, "chunk_too_large"),
            (CursorStatus::CorruptLine, "corrupt_line"),
            (CursorStatus::OutOfOrder, "out_of_order"),
            (CursorStatus::Deferred, "deferred"),
            (CursorStatus::FileReplaced, "file_replaced"),
            (CursorStatus::GenerationMismatch, "generation_mismatch"),
            (CursorStatus::Truncated, "truncated"),
            (CursorStatus::SnapshotUnconfirmed, "snapshot_unconfirmed"),
            (CursorStatus::SnapshotMismatch, "snapshot_mismatch"),
            (CursorStatus::InvalidCursor, "invalid_cursor"),
            (CursorStatus::InvalidLimits, "invalid_limits"),
        ];
        for (status, expected) in all_statuses {
            assert_eq!(status.as_str(), expected);
        }
    }
}
