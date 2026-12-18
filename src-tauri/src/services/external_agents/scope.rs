use super::{
    assignment::{Authority, Intent, Status},
    instance::{Evidence, Located},
    retry,
};
use crate::database::dao::scoped_assignment::{Phase, Record};

pub(super) fn decide(
    now: Evidence,
    prior: Option<Record>,
    authority: Authority,
    intent: Intent,
) -> Status {
    let state = retry::inspect(now, prior);
    match (intent, state) {
        (Intent::Assign, Status::NotWritten | Status::Withdrawn) => {
            if authority.assign {
                Status::Ready
            } else {
                Status::Blocked
            }
        }
        (Intent::Withdraw, Status::Applied | Status::Pending)
            if matches!(prior.map(|row| row.phase), Some(Phase::Owned { .. })) =>
        {
            if authority.withdraw {
                Status::Ready
            } else {
                Status::Blocked
            }
        }
        (Intent::Withdraw, Status::NotWritten | Status::Shared) => Status::Blocked,
        _ => state,
    }
}

pub(super) fn confirm(
    before: Evidence,
    after: Evidence,
    intent: Intent,
) -> Option<(Record, Status)> {
    if before.target != after.target
        || before.source != after.source
        || before.revision == after.revision
    {
        return None;
    }
    let (phase, status) = match (intent, after.entry) {
        (
            Intent::Assign,
            Located::Personal {
                digest,
                file,
                effective,
            },
        ) if digest == before.source => (
            Phase::Owned { file, effective },
            if effective {
                Status::Applied
            } else {
                Status::Pending
            },
        ),
        (Intent::Withdraw, Located::Absent) => (Phase::Withdrawn, Status::Withdrawn),
        _ => return None,
    };
    Some((
        Record {
            source: before.source,
            revision: after.revision,
            phase,
        },
        status,
    ))
}
