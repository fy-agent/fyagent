//! Each retry reads only its own target. Completed, uncertain and externally
//! changed entries must never be replayed by a retry of another environment.
use super::{
    assignment::Status,
    instance::{Evidence, Located},
};
use crate::database::dao::scoped_assignment::{Phase, Record};

pub(super) fn inspect(now: Evidence, prior: Option<Record>) -> Status {
    if let Some(record) = prior {
        match record.phase {
            Phase::Assigning | Phase::Withdrawing { .. } => return Status::Pending,
            Phase::Owned { file, .. } => {
                return match now.entry {
                    Located::Personal {
                        digest,
                        file: observed,
                        effective,
                    } if observed == file
                        && digest == record.source
                        && digest == now.source
                        && record.revision == now.revision =>
                    {
                        if effective {
                            Status::Applied
                        } else {
                            Status::Pending
                        }
                    }
                    Located::Unknown => Status::Blocked,
                    _ => Status::Conflict,
                };
            }
            Phase::Withdrawn if now.entry == Located::Absent => return Status::Withdrawn,
            Phase::NotWritten | Phase::Withdrawn => {}
        }
    }
    match now.entry {
        Located::Absent => Status::NotWritten,
        Located::Shared => Status::Shared,
        Located::Personal {
            digest,
            effective: true,
            ..
        } if digest == now.source => Status::Shared,
        Located::Conflict | Located::Personal { .. } => Status::Conflict,
        Located::Unknown => Status::Blocked,
    }
}
