//! One selected resource in one verified native environment. No global target
//! flags, path-based commands or authorization from a renderer-supplied preview.
pub use super::capability::{Authority, Kind, Product};
use super::{
    instance::{Evidence, Located},
    retry, scope,
};
use crate::{
    database::{
        dao::scoped_assignment::{Phase, Record, Slot},
        Database,
    },
    error::AppError,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry<'a> {
    Absent,
    Personal {
        digest: &'a str,
        identity: &'a str,
        effective: bool,
    },
    Shared,
    Conflict,
    Unknown,
}

/// A native adapter must re-read this immediately before a write. Revision
/// covers the configuration preimage, identity the actual resource incarnation.
/// Effective means the requested version was loaded or the tool was exercised.
#[derive(Clone, Copy)]
pub struct Observation<'a> {
    pub product: Product,
    pub kind: Kind,
    pub version: &'a str,
    pub installation: &'a str,
    pub account: &'a str,
    pub environment: &'a str,
    pub root_identity: &'a str,
    pub resource_id: &'a str,
    pub source_digest: &'a str,
    pub revision: &'a str,
    pub entry: Entry<'a>,
    pub authority: Authority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Assign,
    Withdraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ready,
    Applied,
    Withdrawn,
    Pending,
    NotWritten,
    Shared,
    Conflict,
    Blocked,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Preview {
    pub status: Status,
    pub version: u64,
    intent: Intent,
    baseline: Option<(Evidence, Slot)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub status: Status,
    pub version: u64,
}

pub struct WriteOutcome(Outcome);

enum Outcome {
    NotWritten,
    Observed(Option<Evidence>),
}

impl WriteOutcome {
    /// Only for a definitely untouched destination or a verified complete rollback.
    pub const fn not_written() -> Self {
        Self(Outcome::NotWritten)
    }

    pub fn observed(after: &Observation<'_>) -> Self {
        Self(Outcome::Observed(Evidence::read(after)))
    }
}

pub fn preview(
    db: &Database,
    observation: &Observation<'_>,
    intent: Intent,
) -> Result<Preview, AppError> {
    let Some(now) = Evidence::read(observation) else {
        return Ok(Preview {
            status: Status::Blocked,
            version: 0,
            intent,
            baseline: None,
        });
    };
    let slot = db.scoped_assignment(now.target)?;
    let status = scope::decide(now, slot.record(), observation.authority, intent);
    Ok(Preview {
        status,
        version: slot.version(),
        intent,
        baseline: Some((now, slot)),
    })
}

/// The adapter owns its usual live-file lock and exact preimage check. Claim
/// before invoking it, so an interrupted write never looks safe to repeat.
pub fn apply(
    db: &Database,
    expected: &Preview,
    fresh: &Observation<'_>,
    write: impl FnOnce() -> Result<WriteOutcome, AppError>,
) -> Result<Receipt, AppError> {
    let checked = preview(db, fresh, expected.intent)?;
    if &checked != expected {
        return Ok(Receipt {
            status: Status::Conflict,
            version: checked.version,
        });
    }
    if checked.status != Status::Ready {
        return Ok(Receipt {
            status: checked.status,
            version: checked.version,
        });
    }
    let Some((before, prior)) = checked.baseline else {
        return Ok(Receipt {
            status: Status::Blocked,
            version: 0,
        });
    };
    let phase = match (expected.intent, before.entry) {
        (Intent::Assign, Located::Absent) => Phase::Assigning,
        (Intent::Withdraw, Located::Personal { file, .. }) => Phase::Withdrawing { file },
        _ => {
            return Ok(Receipt {
                status: Status::Blocked,
                version: prior.version(),
            })
        }
    };
    let claim = Record {
        source: before.source,
        revision: before.revision,
        phase,
    };
    let pending = db.advance_scoped_assignment(&prior, claim)?;
    let uncertain = Receipt {
        status: Status::Pending,
        version: pending.version(),
    };
    let (record, status) = match write().map(|outcome| outcome.0) {
        Ok(Outcome::NotWritten) => (
            prior.record().unwrap_or(Record {
                phase: Phase::NotWritten,
                ..claim
            }),
            Status::NotWritten,
        ),
        Ok(Outcome::Observed(Some(after))) => {
            let Some(result) = scope::confirm(before, after, expected.intent) else {
                return Ok(uncertain);
            };
            result
        }
        // A lost result does not prove the destination was untouched.
        Err(_) | Ok(Outcome::Observed(None)) => return Ok(uncertain),
    };
    match db.advance_scoped_assignment(&pending, record) {
        Ok(saved) => Ok(Receipt {
            status,
            version: saved.version(),
        }),
        Err(_) => Ok(uncertain),
    }
}

/// A restart may finish native verification. Never adopt a matching file
/// without an acknowledged, identity-bound write from this installation.
pub fn reconcile(db: &Database, fresh: &Observation<'_>) -> Result<Receipt, AppError> {
    let Some(now) = Evidence::read(fresh) else {
        return Ok(Receipt {
            status: Status::Blocked,
            version: 0,
        });
    };
    let slot = db.scoped_assignment(now.target)?;
    let status = retry::inspect(now, slot.record());
    if let (Status::Applied, Some(record)) = (status, slot.record()) {
        if let Phase::Owned {
            file,
            effective: false,
        } = record.phase
        {
            let saved = db.advance_scoped_assignment(
                &slot,
                Record {
                    phase: Phase::Owned {
                        file,
                        effective: true,
                    },
                    ..record
                },
            )?;
            return Ok(Receipt {
                status,
                version: saved.version(),
            });
        }
    }
    Ok(Receipt {
        status,
        version: slot.version(),
    })
}

#[cfg(test)]
#[path = "assignment_tests.rs"]
mod tests;
