//! Test-only transport controls. The adapter under test and all evidence,
//! service calls, journal transitions and confirmations use delivery_contract.
use super::*;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::TempDir;

mod scenarios;

type Control = Arc<Mutex<Scenario>>;
type Mount<A> = fn(Control) -> A;

// Adapter-specific test transports consume the controls and record actual effects
// independently. They do not decide which Receipt to persist.
struct Scenario {
    current: Action,
    capabilities: Capabilities,
    online: bool,
    switch_at_commit: Option<Action>,
    response: Proof,
    reply: Option<(Action, Proof)>,
    attempts: Vec<Action>,
    writes: Vec<Action>,
    queries: Vec<Action>,
}

#[derive(Clone)]
struct Simulated(Control);

impl DeliveryAdapter for Simulated {
    fn inspect(&self, _: &Action) -> Result<Inspection, DeliveryError> {
        let s = self.0.lock().unwrap();
        if !s.online {
            return Err(DeliveryError::Unavailable);
        }
        Ok(Inspection {
            current: s.current.clone(),
            capabilities: s.capabilities.clone(),
        })
    }
    fn prepare(&self, action: &Action) -> Result<(), DeliveryError> {
        if &self.0.lock().unwrap().current != action {
            return Err(DeliveryError::Conflict);
        }
        Ok(())
    }
    fn deliver(&mut self, action: &Action, deadline: Instant) -> Evidence {
        let mut s = self.0.lock().unwrap();
        s.attempts.push(action.clone());
        if let Some(next) = s.switch_at_commit.take() {
            s.current = next;
        }
        // The same lock guards the final observation and the simulated write.
        let proof = if !s.online || Instant::now() >= deadline || &s.current != action {
            Proof::Unknown
        } else {
            if s.response != Proof::Rejected {
                s.writes.push(action.clone());
            }
            s.response
        };
        Evidence {
            action: action.clone(),
            proof,
        }
    }
    fn query_receipt(&self, action: &Action) -> Option<Evidence> {
        let mut s = self.0.lock().unwrap();
        s.queries.push(action.clone());
        if !s.online {
            return None;
        }
        s.reply.as_ref().map(|(bound, proof)| Evidence {
            action: bound.clone(),
            proof: *proof,
        })
    }
}

#[derive(Default)]
struct Authority {
    artifact: Option<graph::Artifact>,
    confirmed: Option<Action>,
}
impl ReceiptAuthority for Authority {
    fn authorize_read(&self, _: &Action) -> Result<(), DeliveryError> {
        Ok(())
    }
    fn artifact(&self, id: Uuid) -> Option<graph::Artifact> {
        self.artifact.filter(|a| a.artifact.id == id)
    }
    fn consume_user_confirmation(&mut self, a: &Action) -> bool {
        self.confirmed.take().as_ref() == Some(a)
    }
}

fn service(dir: &TempDir) -> DeliveryService {
    DeliveryService {
        journal: Journal::open(dir.path()).unwrap(),
        authority: Box::<Authority>::default(),
        timeout: Duration::from_secs(2),
    }
}

fn task() -> Action {
    Action {
        project_id: Uuid::new_v4(),
        target_lock: TargetLock {
            instance_id: Uuid::new_v4(),
            version_kind: VersionKind::SessionRevision,
            revision: NonZeroU64::new(1),
            adapter_version: "1.2.0".into(),
        },
        draft_id: Uuid::new_v4(),
        draft_revision: NonZeroU64::new(2).unwrap(),
        grant_digest: [9; 32],
        idempotency_key: Uuid::new_v4(),
        kind: ActionKind::Task,
    }
}

fn native() -> Capabilities {
    Capabilities {
        can_send: true,
        has_receipt: true,
        can_cancel: false,
        supports_dedup: false,
        target_version: TargetVersion {
            kind: VersionKind::SessionRevision,
            min_supported_version: Some("1.2.0".into()),
        },
    }
}

struct Rig<A> {
    action: Action,
    control: Control,
    adapter: A,
}

impl<A: DeliveryAdapter> Rig<A> {
    fn new(mount: Mount<A>, action: Action, capabilities: Capabilities) -> Self {
        let control = Arc::new(Mutex::new(Scenario {
            current: action.clone(),
            capabilities,
            online: true,
            switch_at_commit: None,
            response: Proof::Unknown,
            reply: None,
            attempts: vec![],
            writes: vec![],
            queries: vec![],
        }));
        let adapter = mount(control.clone());
        Self {
            action,
            control,
            adapter,
        }
    }
    fn prepare(&self, service: &DeliveryService) -> Prepared {
        let declared = service.inspect(&self.adapter, &self.action).unwrap();
        let prepared = service.prepare(&self.adapter, &self.action).unwrap();
        assert_eq!(prepared.action(), &self.action);
        let s = self.control.lock().unwrap();
        assert_eq!(declared, s.capabilities);
        assert!(s.attempts.is_empty() && s.writes.is_empty() && s.queries.is_empty());
        prepared
    }
    fn start(
        &mut self,
        service: &mut DeliveryService,
        proof: Proof,
    ) -> Result<Receipt, DeliveryError> {
        self.control.lock().unwrap().response = proof;
        let ready = self.prepare(service);
        service.deliver(&mut self.adapter, ready)
    }
    fn observe(&self, service: &mut DeliveryService, who: &Action, proof: Proof) -> Receipt {
        self.control.lock().unwrap().reply = Some((who.clone(), proof));
        service.query_receipt(&self.adapter, &self.action).unwrap()
    }
    fn audit(&self, attempts: usize, writes: usize, queries: usize) {
        let s = self.control.lock().unwrap();
        assert_eq!(s.attempts, vec![self.action.clone(); attempts]);
        assert_eq!(s.writes, vec![self.action.clone(); writes]);
        assert_eq!(s.queries, vec![self.action.clone(); queries]);
    }
}

#[test]
fn native_receipts_and_failures() {
    scenarios::receipt_order(Simulated);
    scenarios::configuration(Simulated);
    scenarios::interrupted(Simulated);
    scenarios::binding(Simulated);
}

#[test]
fn degraded_and_paste_only_targets() {
    scenarios::paste_only(Simulated);
    scenarios::unreceipted(Simulated);
}
