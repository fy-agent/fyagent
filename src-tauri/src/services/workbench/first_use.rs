//! One encrypted sample per local installation. No user or project identifiers,
//! text, model details, or delivery payloads cross the readback boundary.
use super::*;
use crate::settings::FirstUseGuideState;
use chrono::{Days, Local, TimeZone};
use delivery::Environment;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FirstUseObservation {
    environment: Environment,
    interactive_at_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attempt {
    start: FirstUseObservation,
    completion: Option<Completion>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    at_ms: u64,
    window: Option<std::ops::Range<u64>>,
    reused: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FirstUseSample {
    kind: &'static str,
    environment: Environment,
    completed: bool,
    elapsed_ms: Option<u64>,
    reused_within7_days: Option<bool>,
}

// Use complete local dates D+1 through D+7. Resolve each boundary once,
// even across daylight-saving changes. A missing midnight can be a zone
// transition. In that case the local day starts at the first valid minute.
fn return_window(first: u64) -> Option<std::ops::Range<u64>> {
    let date = Local
        .timestamp_millis_opt(first.try_into().ok()?)
        .single()?
        .date_naive();
    let midnight = |days| {
        let next = date.checked_add_days(Days::new(days))?;
        (0..1440).find_map(|minute| {
            let wall = next.and_hms_opt(minute / 60, minute % 60, 0)?;
            let instant = Local.from_local_datetime(&wall).earliest()?;
            instant.timestamp_millis().try_into().ok()
        })
    };
    Some(midnight(1)?..midnight(8)?)
}

impl Attempt {
    // Only called for a new, explicitly confirmed receipt. Old results waiting
    // for review before this first attempt cannot supply its completion.
    fn confirm(&mut self, started: u64, at: u64) -> bool {
        if started < self.start.interactive_at_ms || at < started {
            return false;
        }
        if let Some(first) = &mut self.completion {
            if first.reused
                || started < first.at_ms
                || !first
                    .window
                    .as_ref()
                    .is_some_and(|range| range.contains(&at))
            {
                return false;
            }
            first.reused = true;
        } else {
            self.completion = Some(Completion {
                at_ms: at,
                window: return_window(at),
                reused: false,
            });
        }
        true
    }

    fn sample(&self, as_of: u64) -> Result<FirstUseSample> {
        let start = self.start.interactive_at_ms;
        let mut sample = FirstUseSample {
            kind: "real",
            environment: self.start.environment,
            completed: false,
            elapsed_ms: None,
            reused_within7_days: None,
        };
        if let Some(first) = &self.completion {
            sample.completed = true;
            sample.elapsed_ms = Some(first.at_ms.checked_sub(start).ok_or(Storage)?);
            if first
                .window
                .as_ref()
                .is_some_and(|range| as_of >= range.end)
            {
                sample.reused_within7_days = Some(first.reused);
            }
        }
        Ok(sample)
    }
}

// Only the initial event can create a sample. The renderer cannot predate
// this application session. A saved attempt remains valid across restarts.
pub(super) struct SessionStart(u64);

impl Default for SessionStart {
    fn default() -> Self {
        Self(now())
    }
}

impl FirstUseObservation {
    pub(crate) fn check_session(&self, host: &Host) -> Result<()> {
        if self.interactive_at_ms < host.session_start.0 {
            return Err(UnsafeInput);
        }
        Ok(())
    }
}

impl Workspace {
    pub(super) fn first_use_key(&self) -> String {
        format!("{}/first-use-v1", self.tenant)
    }

    pub(crate) fn observe_first_use(
        &self,
        start: FirstUseObservation,
        state: FirstUseGuideState,
    ) -> Result<()> {
        if state != FirstUseGuideState::Pending
            || start.interactive_at_ms == 0
            || start.interactive_at_ms > now()
        {
            return Err(UnsafeInput);
        }
        let key = self.first_use_key();
        if store::read::<Option<Attempt>>(&key)
            .map_err(storage)?
            .value
            .is_some()
        {
            return Ok(());
        }
        self.anchor()?;
        let attempt = Attempt {
            start,
            completion: None,
        };
        let stamp = store::write(&key, None, &attempt, || self.active()).map_err(storage)?;
        let stored = store::read::<Option<Attempt>>(&key).map_err(|_| PendingVerification)?;
        if stored.stamp != Some(stamp) || stored.value.is_none() {
            return Err(PendingVerification);
        }
        Ok(())
    }

    pub(super) fn first_use_confirmation(
        &self,
        started: u64,
        at: u64,
    ) -> Result<Option<store::Document<Attempt>>> {
        let doc = store::read::<Option<Attempt>>(&self.first_use_key()).map_err(storage)?;
        let Some(mut attempt) = doc.value else {
            return Ok(None);
        };
        Ok(attempt.confirm(started, at).then_some(store::Document {
            stamp: doc.stamp,
            value: attempt,
        }))
    }

    pub(crate) fn read_first_use_sample(&self) -> Result<Option<FirstUseSample>> {
        store::read::<Option<Attempt>>(&self.first_use_key())
            .map_err(storage)?
            .value
            .map(|attempt| attempt.sample(now()))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task510_rejects_pre_session_timing() {
        let host = Host::default();
        let mut start = FirstUseObservation {
            environment: Environment::Ready,
            interactive_at_ms: host.session_start.0 - 1,
        };
        assert!(start.check_session(&host).is_err());
        start.interactive_at_ms += 1;
        start.check_session(&host).unwrap();
    }

    #[test]
    fn task510_matures_only_after_seven_days_and_rejects_unrelated_old_results() {
        let interactive = 1_750_000_000_000;
        let first = interactive + 10_000;
        for env in ["ready", "offline", "not_installed", "missing_account"] {
            let mut attempt = Attempt {
                start: serde_json::from_value(serde_json::json!({
                    "interactiveAtMs":interactive,"environment":env
                }))
                .unwrap(),
                completion: None,
            };
            assert!(!attempt.confirm(interactive - 1, first));
            assert!(attempt.confirm(interactive, first));
            let window = attempt.completion.as_ref().unwrap().window.clone().unwrap();
            let end = window.end;
            assert!(window.start > first);
            assert!(!attempt.confirm(first, window.start - 1));
            assert!(end > first + 6 * 86_400_000);
            let day = |ms: u64| {
                Local
                    .timestamp_millis_opt(ms as i64)
                    .single()
                    .unwrap()
                    .date_naive()
            };
            assert_eq!((day(window.start) - day(first)).num_days(), 1);
            assert_eq!((day(end) - day(first)).num_days(), 8);
            assert!(!attempt.confirm(first - 1, first + 1));
            assert!(
                !attempt.confirm(first + 1, first + 2),
                "a second confirmation on day zero is not a return on days one to seven"
            );
            assert!(!attempt.confirm(end - 1, end));
            assert_eq!(
                attempt.sample(end).unwrap().reused_within7_days,
                Some(false)
            );
            assert!(attempt.confirm(first + 1, end - 1));
            assert!(!attempt.confirm(first + 2, end));
            assert_eq!(attempt.sample(end - 1).unwrap().reused_within7_days, None);
            assert_eq!(attempt.sample(end).unwrap().reused_within7_days, Some(true));
            assert_eq!(attempt.sample(end).unwrap().elapsed_ms, Some(10_000));
        }
    }
}
