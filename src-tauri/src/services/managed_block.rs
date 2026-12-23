//! Pure rule-block planning. The native caller owns project scope, explicit
//! confirmation, the compare-and-write transaction and authoritative reread.
//! A missing file is `None`; an unreadable file must never be passed as missing.
use std::ops::Range;
#[path = "managed_block/syntax.rs"]
mod syntax;
use syntax::{reserved, Literal};

const OPEN: &[u8] = b"<!-- fyagent:managed:start -->";
const CLOSE: &[u8] = b"<!-- fyagent:managed:end -->";
const PERSONA_OPEN: &[u8] = b"<!-- fuyu:persona:start -->";
const PERSONA_CLOSE: &[u8] = b"<!-- fuyu:persona:end -->";

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Rules,
    Persona,
}

impl Section {
    fn delimiters(self) -> (&'static [u8], &'static [u8]) {
        match self {
            Self::Rules => (OPEN, CLOSE),
            Self::Persona => (PERSONA_OPEN, PERSONA_CLOSE),
        }
    }
}

/// A whole-file prompt must never replace or re-import a persona publication,
/// including one with a torn or externally edited delimiter.
pub(crate) fn contains_persona(bytes: &[u8]) -> bool {
    let marker = b"<!-- fuyu:persona:";
    bytes.windows(marker.len()).any(|part| part == marker)
}

const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Agents,
    Claude,
}

impl Target {
    pub(crate) fn filename(self) -> &'static str {
        match self {
            Self::Agents => "AGENTS.md",
            Self::Claude => "CLAUDE.md",
        }
    }

    pub(crate) fn from_filename(name: &str) -> Option<Self> {
        [Self::Agents, Self::Claude]
            .into_iter()
            .find(|item| item.filename() == name)
    }
}

/// Base is the previously verified managed body, never the whole rules file.
#[derive(Clone, Copy)]
pub(crate) enum Request<'a> {
    Bind {
        proposed: &'a [u8],
    },
    Sync {
        base: Option<&'a [u8]>,
        proposed: &'a [u8],
    },
    Withdraw {
        base: Option<&'a [u8]>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Bind,
    Adopt,
    Update,
    Unchanged,
    Import,
    Conflict,
    Withdraw,
}

/// Supplied by the native authorization owner. No deserialization from IPC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Consent {
    None,
    Bind,
    Sync,
    Withdraw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockError {
    MissingBase,
    MissingBlock,
    Malformed,
    InvalidContent,
    Unauthorized,
    Stale,
    Conflict,
    ImportRequired,
}

struct Block {
    whole: Range<usize>,
    body: Range<usize>,
    empty_without_separator: bool,
}

pub(crate) struct Preview {
    section: Section,
    target: Target,
    original: Option<Vec<u8>>,
    block: Option<Block>,
    eol: &'static [u8],
    status: Status,
    proposed: Option<Vec<u8>>,
}

pub(crate) struct Applied {
    /// None means no file operation, including adoption and convergence.
    pub next: Option<Vec<u8>>,
    /// Save only after exact readback. Withdrawal clears the prior baseline.
    pub base: Option<Vec<u8>>,
}

struct Line<'a> {
    start: usize,
    end: usize,
    content: &'a [u8],
    eol: &'static [u8],
}

fn lines(bytes: &[u8], mut offset: usize) -> impl Iterator<Item = Line<'_>> {
    std::iter::from_fn(move || {
        if offset >= bytes.len() {
            return None;
        }
        let start = offset;
        let tail = &bytes[start..];
        let len = tail
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .unwrap_or(tail.len());
        let eol: &'static [u8] = match &tail[len..] {
            [b'\r', b'\n', ..] => b"\r\n",
            [b'\r', ..] => b"\r",
            [b'\n', ..] => b"\n",
            _ => b"",
        };
        offset = start + len + eol.len();
        Some(Line {
            start,
            end: offset,
            content: &tail[..len],
            eol,
        })
    })
}

fn bom_len(bytes: &[u8]) -> usize {
    if bytes.starts_with(BOM) {
        BOM.len()
    } else {
        0
    }
}

fn parse_section(
    file: &[u8],
    section: Section,
) -> Result<(Option<Block>, &'static [u8]), BlockError> {
    if file.contains(&0) || std::str::from_utf8(file).is_err() {
        return Err(BlockError::Malformed);
    }
    let (open, close) = section.delimiters();
    let (other_open, other_close) = match section {
        Section::Persona => Section::Rules,
        Section::Rules => Section::Persona,
    }
    .delimiters();
    let mut other = false;
    let mut opening = None;
    let mut found = None;
    let mut newline: Option<&'static [u8]> = None;
    let mut previous_eol = 0;
    let mut literal = Literal::default();
    for line in lines(file, bom_len(file)) {
        if newline.is_none() && !line.eol.is_empty() {
            newline = Some(line.eol);
        }
        match line.content {
            OPEN | CLOSE | PERSONA_OPEN | PERSONA_CLOSE if !literal.plain() => {
                return Err(BlockError::Malformed)
            }
            c if c == other_open => {
                if opening.is_some() || other {
                    return Err(BlockError::Malformed);
                }
                other = true;
            }
            c if c == other_close => {
                if !other {
                    return Err(BlockError::Malformed);
                }
                other = false;
            }
            c if c == open => {
                if other {
                    return Err(BlockError::Malformed);
                }
                if opening.is_some() || found.is_some() || line.eol.is_empty() {
                    return Err(BlockError::Malformed);
                }
                opening = Some((line.start, line.end));
                newline = Some(line.eol);
            }
            c if c == close => {
                let (first, body_start) = opening.take().ok_or(BlockError::Malformed)?;
                let empty_without_separator = body_start == line.start;
                let body_end = if empty_without_separator {
                    body_start
                } else {
                    line.start - previous_eol
                };
                found = Some(Block {
                    whole: first..line.end,
                    body: body_start..body_end,
                    empty_without_separator,
                });
            }
            other if reserved(other) => return Err(BlockError::Malformed),
            other => literal.observe(other),
        }
        previous_eol = line.eol.len();
    }
    if opening.is_some() || other || !literal.plain() {
        return Err(BlockError::Malformed);
    }
    Ok((found, newline.unwrap_or(b"\n")))
}

fn validate_content(body: &[u8]) -> Result<(), BlockError> {
    if body.starts_with(BOM)
        || body.contains(&0)
        || std::str::from_utf8(body).map_or(true, |s| s.trim().is_empty())
    {
        return Err(BlockError::InvalidContent);
    }
    let mut literal = Literal::default();
    for line in lines(body, 0) {
        if reserved(line.content) {
            return Err(BlockError::InvalidContent);
        }
        literal.observe(line.content);
    }
    if !literal.plain() {
        return Err(BlockError::InvalidContent);
    }
    Ok(())
}

fn with_eol(body: &[u8], eol: &[u8]) -> Vec<u8> {
    let mut formatted = Vec::with_capacity(body.len());
    for line in lines(body, 0) {
        formatted.extend_from_slice(line.content);
        if !line.eol.is_empty() {
            formatted.extend_from_slice(eol);
        }
    }
    formatted
}

pub(crate) fn preview(
    target: Target,
    current: Option<&[u8]>,
    request: Request<'_>,
) -> Result<Preview, BlockError> {
    preview_section(target, current, request, Section::Rules)
}

pub(crate) fn preview_persona(
    current: Option<&[u8]>,
    request: Request<'_>,
) -> Result<Preview, BlockError> {
    preview_section(Target::Agents, current, request, Section::Persona)
}

fn preview_section(
    target: Target,
    current: Option<&[u8]>,
    request: Request<'_>,
    section: Section,
) -> Result<Preview, BlockError> {
    let file = current.unwrap_or_default();
    let (block, eol) = parse_section(file, section)?;
    let managed = block.as_ref().map(|part| &file[part.body.clone()]);
    let proposal = match request {
        Request::Bind { proposed } | Request::Sync { proposed, .. } => Some(proposed),
        Request::Withdraw { .. } => None,
    };
    if let Some(body) = proposal {
        validate_content(body)?;
    }
    let proposed = proposal.map(|body| with_eol(body, eol));
    let status = match request {
        Request::Bind { .. } => match managed {
            None => Status::Bind,
            Some(_) if managed == proposal || managed == proposed.as_deref() => Status::Adopt,
            Some(_) => Status::Import,
        },
        Request::Sync { base, .. } | Request::Withdraw { base } => {
            let baseline = base.ok_or(BlockError::MissingBase)?;
            validate_content(baseline)?;
            let live = managed.ok_or(BlockError::MissingBlock)?;
            match proposed.as_deref() {
                None if live == baseline => Status::Withdraw,
                None => Status::Conflict,
                Some(next) if live == next || managed == proposal => Status::Unchanged,
                Some(_) if live == baseline => Status::Update,
                Some(next) if next == baseline || proposal == base => Status::Import,
                Some(_) => Status::Conflict,
            }
        }
    };
    Ok(Preview {
        section,
        target,
        original: current.map(<[u8]>::to_vec),
        block,
        eol,
        status,
        proposed,
    })
}

impl Preview {
    pub(crate) fn status(&self) -> Status {
        self.status
    }

    /// Read-only import candidate. Excludes the two delimiter lines and the
    /// single structural newline before the close. No handwritten bytes.
    pub(crate) fn managed(&self) -> Option<&[u8]> {
        Some(&self.original.as_deref()?[self.block.as_ref()?.body.clone()])
    }

    pub(crate) fn apply(
        self,
        target: Target,
        live: Option<&[u8]>,
        consent: Consent,
    ) -> Result<Applied, BlockError> {
        if consent == Consent::None {
            return Err(BlockError::Unauthorized);
        }
        if self.target != target || self.original.as_deref() != live {
            return Err(BlockError::Stale);
        }
        let file = live.unwrap_or_default();
        let (open, close) = self.section.delimiters();
        let bytes = match (self.status, consent) {
            (Status::Adopt, Consent::Bind) | (Status::Unchanged, Consent::Sync) => {
                return Ok(Applied {
                    next: None,
                    base: self.managed().map(<[u8]>::to_vec),
                })
            }
            (Status::Bind, Consent::Bind) => {
                // An unterminated final line owns no separator. Insert after
                // the BOM instead of manufacturing a newline in that line.
                let offset = if file.ends_with(b"\n") || file.ends_with(b"\r") {
                    file.len()
                } else {
                    bom_len(file)
                };
                let body = self.proposed.as_deref().ok_or(BlockError::InvalidContent)?;
                [
                    &file[..offset],
                    open,
                    self.eol,
                    body,
                    self.eol,
                    close,
                    self.eol,
                    &file[offset..],
                ]
                .concat()
            }
            (Status::Update, Consent::Sync) => {
                let part = self.block.ok_or(BlockError::MissingBlock)?;
                let body = self.proposed.as_deref().ok_or(BlockError::InvalidContent)?;
                let separator = if part.empty_without_separator {
                    self.eol
                } else {
                    b""
                };
                [
                    &file[..part.body.start],
                    body,
                    separator,
                    &file[part.body.end..],
                ]
                .concat()
            }
            (Status::Withdraw, Consent::Withdraw) => {
                let part = self.block.ok_or(BlockError::MissingBlock)?;
                [&file[..part.whole.start], &file[part.whole.end..]].concat()
            }
            (Status::Import, _) => return Err(BlockError::ImportRequired),
            (Status::Conflict, _) => return Err(BlockError::Conflict),
            _ => return Err(BlockError::Unauthorized),
        };
        let (parsed, _) = parse_section(&bytes, self.section)?;
        let verified = parsed.as_ref().map(|block| &bytes[block.body.clone()]);
        if verified != self.proposed.as_deref() {
            return Err(BlockError::Malformed);
        }
        Ok(Applied {
            next: Some(bytes),
            base: self.proposed,
        })
    }
}

#[cfg(test)]
#[path = "managed_block/tests.rs"]
mod tests;
