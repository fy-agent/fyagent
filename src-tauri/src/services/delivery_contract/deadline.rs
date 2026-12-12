//! A late adapter result must never cause a second dispatch. The journal
//! remains authoritative. Workers are bounded even if a backend never returns.
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
const MAX_IN_FLIGHT: usize = 8;
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn run<T: Send + 'static>(
    timeout: Duration,
    work: impl FnOnce(Instant) -> T + Send + 'static,
) -> Option<T> {
    let end = Instant::now() + timeout;
    ACTIVE
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_IN_FLIGHT).then_some(n + 1)
        })
        .ok()?;
    let slot = Slot;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("fyagent-delivery".into())
        .spawn(move || {
            let _slot = slot;
            if Instant::now() < end {
                let reply = work(end);
                if Instant::now() < end {
                    let _ = tx.send(reply);
                }
            }
        })
        .ok()?;
    rx.recv_timeout(end.saturating_duration_since(Instant::now()))
        .ok()
}
