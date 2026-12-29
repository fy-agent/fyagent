//! Read-only before/after verification for DeepSeek Harness single-item MCP changes.
//! Pure core: no filesystem I/O, no product wiring, no invented upstream fields.
//! Upstream: `deepseek-ai/deepseek-harness` 0.3.0-rc.4 (`9e7a0955611d0ce6ad198b8b750cbb90ee1d120b`, MIT).
#![forbid(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity<'a> {
    Desktop(&'a str, &'a str),
    SourceOnly(&'a str),
    Unconfirmed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patch<'a> {
    Clean(&'a str),
    WholeTable,
    Invalid,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Inherited,
    Plugin,
    Existing,
    Disabled,
    UserRow,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub origin: Origin,
    pub digest: &'a str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot<'a> {
    pub identity: Identity<'a>,
    pub profile: &'a str,
    pub patch: Patch<'a>,
    pub entries: &'a [Entry<'a>],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Apply,
    Withdraw,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target<'a> {
    /// Pinned by the original native preview. A later snapshot cannot
    /// substitute another desktop just because both new readings agree.
    pub reviewed_host: Identity<'a>,
    pub expected_tool: &'a str,
    /// Fixed harmless challenge response. Never a real document or secret.
    pub expected_answer: &'a str,
    pub op: Op,
    pub server: &'a str,
    pub digest: &'a str,
    pub before_rev: &'a str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe<'a> {
    NotReopened,
    Disconnected,
    Receipt(&'a str, &'a str),
    Requeried(&'a str, &'a str),
    QueryFailed,
    AbsentAfterReopen,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Receipt,
    Requeried,
    Withdrawn,
    UnconfirmedDesktop,
    PendingReopen,
    RequeryAfterDisconnect,
    Protected(Origin),
    HandEdited,
    WholeTableForbidden,
    Blocked,
}
impl Verdict {
    pub const fn is_formal_pass(self) -> bool {
        matches!(self, Self::Receipt | Self::Requeried | Self::Withdrawn)
    }
}

fn tok(s: &str) -> bool {
    !s.is_empty() && s.trim() == s
}
pub fn is_valid_server_name(s: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    !s.is_empty() && s.len() <= 32 && s.bytes().all(ok)
}
pub fn matches_tool_name(full: &str, srv: &str) -> bool {
    let tail = full.strip_prefix("mcp__").and_then(|x| x.strip_prefix(srv));
    is_valid_server_name(srv) && tail.and_then(|x| x.strip_prefix("__")).is_some_and(tok)
}
fn find<'a>(xs: &'a [Entry<'a>], name: &str) -> Option<&'a Entry<'a>> {
    xs.iter().find(|e| e.name.eq_ignore_ascii_case(name))
}
fn bad_list(xs: &[Entry<'_>]) -> bool {
    xs.iter().enumerate().any(|(i, e)| {
        !is_valid_server_name(e.name) || !tok(e.digest) || find(&xs[i + 1..], e.name).is_some()
    })
}

pub fn verify(t: Target<'_>, b: Snapshot<'_>, a: Snapshot<'_>, p: Probe<'_>) -> Verdict {
    use {Op::*, Origin::*, Verdict::*};
    let (bs, as_) = (b.entries, a.entries);
    let ok =
        is_valid_server_name(t.server) && [t.digest, t.before_rev, b.profile].into_iter().all(tok);
    if !ok || (b.identity, b.profile) != (a.identity, a.profile) {
        return Blocked;
    }
    let (b_rev, a_rev) = match (b.patch, a.patch) {
        (Patch::WholeTable, _) | (_, Patch::WholeTable) => return WholeTableForbidden,
        (Patch::Clean(br), Patch::Clean(ar))
            if tok(br) && tok(ar) && !bad_list(bs) && !bad_list(as_) =>
        {
            (br, ar)
        }
        _ => return Blocked,
    };
    if b_rev != t.before_rev {
        return HandEdited;
    }
    let same = |n: &str| n.eq_ignore_ascii_case(t.server);
    let owned = |e: &Entry<'_>| e.origin == UserRow && e.name == t.server && e.digest == t.digest;
    for e in bs {
        if !same(e.name) && find(as_, e.name) != Some(e) {
            return Protected(e.origin);
        }
    }
    for e in as_ {
        if !same(e.name) && find(bs, e.name).is_none() {
            return match e.origin {
                UserRow => HandEdited,
                o => Protected(o),
            };
        }
    }
    let hand = |e: &Entry<'_>| matches!(e.origin, UserRow | Disabled);
    match (t.op, find(bs, t.server), find(as_, t.server)) {
        (Apply, Some(e), _) => return Protected(e.origin),
        (Apply, None, Some(e)) if owned(e) => {}
        (Withdraw, Some(e), None) if owned(e) => {}
        (Withdraw, Some(e), _) if !owned(e) && e.origin == UserRow => return HandEdited,
        (Withdraw, Some(e), _) if e.origin == Disabled && e.digest == t.digest => {
            return HandEdited
        }
        (Withdraw, Some(e), _) if !owned(e) => return Protected(e.origin),
        (Apply, None, Some(e)) | (Withdraw, Some(_), Some(e)) if hand(e) && !owned(e) => {
            return HandEdited
        }
        (Apply, None, Some(e)) => return Protected(e.origin),
        _ => return Blocked,
    }
    let pass = |v| match a.identity {
        Identity::Desktop(id, ver)
            if a.identity == t.reviewed_host && a.profile == "desktop" && tok(id) && tok(ver) =>
        {
            v
        }
        _ => UnconfirmedDesktop,
    };
    let rx = |tool: &str, out: &str| {
        matches_tool_name(tool, t.server)
            && tool == t.expected_tool
            && tok(out)
            && out == t.expected_answer
    };
    match (t.op, p) {
        _ if b_rev == a_rev => Blocked,
        (_, Probe::NotReopened) => PendingReopen,
        (_, Probe::Disconnected) => RequeryAfterDisconnect,
        (Apply, Probe::Receipt(tool, out)) if rx(tool, out) => pass(Receipt),
        (Apply, Probe::Requeried(tool, out)) if rx(tool, out) => pass(Requeried),
        (Withdraw, Probe::AbsentAfterReopen) => pass(Withdrawn),
        _ => Blocked,
    }
}
