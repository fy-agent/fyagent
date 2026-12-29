//! One local slot per desktop user, across projects. No message text or
//! project name is stored here. An uncertain delivery still spends the day.
use crate::database::{lock_conn, to_json_string, Database};
use crate::error::AppError;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    day: i32,
    receipt: Uuid,
    incarnation: String,
    confirmed: bool,
}

impl Database {
    pub(crate) fn reserve_experience_notice(
        &self,
        user: [u8; 32],
        day: i32,
        receipt: Uuid,
    ) -> Result<bool, AppError> {
        self.transition_notice(user, day, receipt, false)
    }
    pub(crate) fn confirm_experience_notice(
        &self,
        user: [u8; 32],
        day: i32,
        receipt: Uuid,
    ) -> Result<bool, AppError> {
        self.transition_notice(user, day, receipt, true)
    }
    fn transition_notice(
        &self,
        user: [u8; 32],
        day: i32,
        receipt: Uuid,
        confirmed: bool,
    ) -> Result<bool, AppError> {
        if day <= 0 || user == [0; 32] || receipt.is_nil() {
            return Ok(false);
        }
        let incarnation = self.route_incarnation()?;
        let key = format!("experience_notice_v1:{:x}", Sha256::digest(user));
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key=?1", [&key], |row| {
                row.get(0)
            })
            .optional()?;
        let allowed = match prior {
            None => !confirmed,
            Some(raw) => {
                let Ok(slot) = serde_json::from_str::<Slot>(&raw) else {
                    return Ok(false);
                };
                if slot.day <= 0 || slot.receipt.is_nil() || slot.incarnation.is_empty() {
                    return Ok(false);
                }
                if confirmed {
                    !slot.confirmed
                        && slot.day == day
                        && slot.receipt == receipt
                        && slot.incarnation == incarnation
                } else {
                    slot.day < day && slot.receipt != receipt
                }
            }
        };
        if !allowed {
            return Ok(false);
        }
        let row = Slot {
            day,
            receipt,
            incarnation,
            confirmed,
        };
        let n = tx.execute(
            "INSERT INTO settings(key,value) SELECT ?1,?2 FROM settings WHERE key=?3 AND value=?4
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![
                key,
                to_json_string(&row)?,
                Self::ROUTE_INCARNATION,
                row.incarnation
            ],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn experience_notice_only_confirms_the_reserved_user_and_day() {
        let db = Database::memory().unwrap();
        db.ensure_route_incarnation().unwrap();
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let user = [1; 32];
        assert!(db.reserve_experience_notice(user, 10, id).unwrap());
        assert!(!db.reserve_experience_notice(user, 10, other).unwrap());
        assert!(!db.confirm_experience_notice(user, 10, other).unwrap());
        assert!(!db.confirm_experience_notice([2; 32], 10, id).unwrap());
        assert!(db.confirm_experience_notice(user, 10, id).unwrap());
        assert!(!db.confirm_experience_notice(user, 10, id).unwrap());
        assert!(!db.reserve_experience_notice(user, 9, other).unwrap());
        assert!(db.reserve_experience_notice(user, 11, other).unwrap());
    }
}
