//! One pinned publisher per encrypted profile. Revocation publishes a durable
//! denial before cleanup. Only the publication lives in the organization area.
use super::*;
use crate::services::{mcp::capability_policy as caps, memory_policy as policy};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};
mod verified;
use verified::{Ban, Envelope, Kind, Package};
mod enforcement;
#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Active,
    Pending,
    Revoked,
    Expired,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Head {
    org: Uuid,
    fingerprint: String,
    digest: String,
    generation: u64,
    expires: u64,
    state: State,
    expired: bool,
}
impl Head {
    fn new(e: &Envelope, p: &Package) -> Result<Self> {
        Ok(Self {
            org: p.organization_id,
            fingerprint: e.fingerprint()?,
            digest: e.digest(),
            generation: p.generation,
            expires: p.expires_at_ms,
            state: if p.revoked {
                State::Revoked
            } else {
                State::Active
            },
            expired: false,
        })
    }
    fn path(&self, w: &Workspace) -> String {
        format!("{}/org/{}/publication", w.tenant, self.org)
    }
    fn summary(&self, w: &Workspace, p: Option<&Package>, drift: &str) -> Value {
        let mut value = json!({"scope":w.scope,"organizationId":self.org,"generation":self.generation,
            "expiresAtMs":self.expires,"fingerprint":self.fingerprint,"state":self.state,
            "rules":[],"bans":[],"drift":drift});
        if let Some(active) = p.filter(|_| self.state == State::Active) {
            value["rules"] = json!(active.rules);
            value["bans"] = json!(active.bans);
        }
        value
    }
    fn accepts(&self, next: &Head) -> bool {
        matches!(self.state, State::Active | State::Expired)
            && self.org == next.org
            && self.fingerprint == next.fingerprint
            && self.generation < next.generation
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Accept {
    token: Uuid,
    fingerprint: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Revoke {
    organization_id: Uuid,
    generation: u64,
    explicit_consent: bool,
}

pub(super) struct Ticket {
    at: Instant,
    scope: Option<Uuid>,
    tenant: Uuid,
    token: Uuid,
    previous: Option<Uuid>,
    publication: Option<Uuid>,
    envelope: Envelope,
}
type Authority = store::Document<Option<Head>>;
impl Workspace {
    fn team_key(&self) -> String {
        format!("{}/team-authority", self.tenant)
    }
    fn authority(&self) -> Result<Authority> {
        let r = store::read::<Option<Head>>(&self.team_key()).map_err(storage)?;
        if r.stamp.is_some() != r.value.is_some()
            || (r.stamp.is_none() && store::has_organization(self.tenant).map_err(storage)?)
            || !self.active()
        {
            return Err(Storage);
        }
        Ok(r)
    }
    fn verified_team(&self, head: &Head, at: u64) -> Result<Package> {
        if head.state != State::Active || at >= head.expires {
            return Err(Expired);
        }
        let e = store::read::<Option<Envelope>>(&head.path(self))
            .map_err(storage)?
            .value
            .ok_or(Storage)?;
        let p = e.verify()?;
        if p.issued_at_ms > at || Head::new(&e, &p)? != *head {
            return Err(Stale);
        }
        Ok(p)
    }
    fn inspect_envelope(
        &self,
        e: &Envelope,
        at: u64,
    ) -> Result<(Head, Package, Authority, Option<Uuid>)> {
        let p = e.verify()?;
        if at < p.issued_at_ms || at >= p.expires_at_ms {
            return Err(Expired);
        }
        let proposed = Head::new(e, &p)?;
        let auth = self.authority()?;
        let doc = store::read::<Option<Envelope>>(&proposed.path(self)).map_err(storage)?;
        // An erased organization still owns a stamped tombstone. A different
        // organization must pass first trust and cannot reuse such a slot.
        if let Some(head) = auth
            .value
            .as_ref()
            .filter(|old| old.state != State::Revoked)
        {
            if !head.accepts(&proposed) {
                return Err(Stale);
            }
            if head.state == State::Active && !p.revoked && at < head.expires {
                self.verified_team(head, at)?;
            }
        } else if p.revoked
            || doc.stamp.is_some()
            || auth
                .value
                .as_ref()
                .is_some_and(|old| old.org == proposed.org)
        {
            return Err(Stale);
        }
        Ok((proposed, p, auth, doc.stamp))
    }
    pub(crate) fn preview_team(&self, host: &Host, f: Focus, path: &Path) -> Result<Value> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Err(UnsafeInput);
        }
        let bytes = crate::services::change_snapshot::as_user(|| {
            crate::config::read_user_file_limited(path, verified::LIMIT as u64)
        })
        .map_err(|_| UnsafeInput)?
        .ok_or(UnsafeInput)?;
        self.preview_bytes(host, &f, &bytes, now())
    }
    fn preview_bytes(&self, host: &Host, f: &Focus, bytes: &[u8], at: u64) -> Result<Value> {
        let mut guard = host.team_preview.lock().map_err(|_| Storage)?;
        guard.take();
        if bytes.len() > verified::LIMIT {
            return Err(TooLong);
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| UnsafeInput)?;
        let (head, p, auth, publication) = self.inspect_envelope(&envelope, at)?;
        if !current(f) {
            return Err(NotFocused);
        }
        let token = Uuid::new_v4();
        *guard = Some(Ticket {
            at: Instant::now(),
            token,
            scope: self.scope,
            tenant: self.tenant,
            previous: auth.stamp,
            publication,
            envelope,
        });
        Ok(
            json!({"scope":self.scope,"token":token,"firstTrust":auth.value.as_ref().is_none_or(|old|old.state==State::Revoked),"proposed":head.summary(self,Some(&p),"none")}),
        )
    }
    pub(crate) fn accept_team(&self, host: &Host, f: Focus, req: Accept) -> Result<Value> {
        let ticket = host
            .team_preview
            .lock()
            .map_err(|_| Storage)?
            .take()
            .ok_or(Stale)?;
        if ticket.token != req.token
            || ticket.scope != self.scope
            || ticket.tenant != self.tenant
            || ticket.at.elapsed() >= Duration::from_secs(300)
        {
            return Err(Stale);
        }
        let (next, p, auth, stamp) = self.inspect_envelope(&ticket.envelope, now())?;
        if ticket.previous != auth.stamp
            || ticket.publication != stamp
            || req.fingerprint != next.fingerprint
            || !current(&f)
        {
            return Err(Stale);
        }
        self.anchor()?;
        if p.revoked {
            return self.disable(
                auth.stamp,
                next,
                Some(&f),
                Some((p.issued_at_ms, p.expires_at_ms)),
            );
        }
        let rev = store::write_pair(
            (&self.team_key(), auth.stamp, &Some(&next)),
            (&next.path(self), stamp, &Some(ticket.envelope)),
            || current(&f) && self.active() && (p.issued_at_ms..next.expires).contains(&now()),
        )
        .map_err(storage)?;
        if self.authority()?.stamp != Some(rev) {
            return Err(PendingVerification);
        }
        self.read_team()
    }
    pub(crate) fn revoke_team(&self, f: Focus, req: Revoke) -> Result<Value> {
        let auth = self.authority()?;
        let mut h = auth.value.ok_or(Stale)?;
        if !current(&f)
            || !req.explicit_consent
            || req.organization_id != h.org
            || req.generation != h.generation
        {
            return Err(Stale);
        }
        if h.state == State::Pending && !h.expired {
            return self.finish_cleanup(h, auth.stamp);
        }
        if h.state == State::Revoked {
            return Err(Stale);
        }
        h.expired = false;
        h.generation = h
            .generation
            .checked_add(1)
            .filter(|v| *v <= verified::MAX_VERSION)
            .ok_or(Stale)?;
        self.disable(auth.stamp, h, Some(&f), None)
    }
    fn disable(
        &self,
        stamp: Option<Uuid>,
        mut h: Head,
        f: Option<&Focus>,
        signed_window: Option<(u64, u64)>,
    ) -> Result<Value> {
        h.state = State::Pending;
        let rev = store::write(&self.team_key(), stamp, &Some(&h), || {
            self.active()
                && f.is_none_or(current)
                && signed_window.is_none_or(|(start, end)| (start..end).contains(&now()))
        })
        .map_err(storage)?;
        self.finish_cleanup(h, Some(rev))
    }
    fn personal_revisions(&self) -> Result<(Option<Uuid>, Option<Uuid>)> {
        Ok((self.load_memory()?.revision, self.book()?.stamp))
    }
    fn finish_cleanup(&self, h: Head, stamp: Option<Uuid>) -> Result<Value> {
        let pending = || h.summary(self, None, "unknown");
        let Ok(before) = self.personal_revisions() else {
            return Ok(pending());
        };
        let path = h.path(self);
        let Ok(old) = store::read::<Option<Envelope>>(&path) else {
            return Ok(pending());
        };
        // Use the pending record as a CAS guard. Cleanup is idempotent across
        // process death both before the erase and before verified retirement.
        let mark = if old.value.is_some() || old.stamp.is_none() {
            let Ok(mark) = store::write_pair(
                (&self.team_key(), stamp, &Some(&h)),
                (&path, old.stamp, &None::<Envelope>),
                || self.active(),
            ) else {
                return Ok(pending());
            };
            Some(mark)
        } else {
            stamp
        };
        if !store::read::<Option<Envelope>>(&path).is_ok_and(|doc| doc.value.is_none())
            || self.personal_revisions() != Ok(before)
        {
            return Ok(pending());
        }
        let mut retired = h.clone();
        retired.state = if retired.expired {
            State::Expired
        } else {
            State::Revoked
        };
        let Ok(rev) = store::write(&self.team_key(), mark, &Some(&retired), || self.active())
        else {
            return Ok(pending());
        };
        if self.authority()?.stamp != Some(rev) {
            return Err(PendingVerification);
        }
        Ok(retired.summary(self, None, "none"))
    }
    pub(crate) fn read_team(&self) -> Result<Value> {
        self.team_at(now())
    }
    fn team_at(&self, at: u64) -> Result<Value> {
        let auth = self.authority()?;
        let Some(mut h) = auth.value else {
            return Ok(
                json!({"scope":self.scope,"state":"none","generation":0,"organizationId":null,"fingerprint":null,"expiresAtMs":null,"rules":[],"bans":[],"drift":"none"}),
            );
        };
        match h.state {
            State::Pending => self.finish_cleanup(h, auth.stamp),
            State::Active if at >= h.expires => {
                h.expired = true;
                self.disable(auth.stamp, h, None, None)
            }
            State::Active => match self.verified_team(&h, at) {
                Ok(p) => Ok(h.summary(self, Some(&p), "none")),
                Err(e) => {
                    h.state = State::Pending;
                    Ok(h.summary(self, None, if e == Stale { "changed" } else { "unknown" }))
                }
            },
            State::Expired | State::Revoked => Ok(h.summary(self, None, "none")),
        }
    }
}

#[cfg(test)]
thread_local! {static TEST_TIME:std::cell::Cell<Option<u64>>=const{std::cell::Cell::new(None)};}
#[cfg(test)]
fn now() -> u64 {
    TEST_TIME.get().unwrap_or_else(super::now)
}
#[cfg(test)]
fn with_clock(time: u64, f: impl FnOnce()) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_TIME.set(None);
        }
    }
    let _reset = Reset;
    TEST_TIME.set(Some(time));
    f()
}
