use super::*;
use std::cell::Cell;
use tempfile::TempDir;

fn fixture() -> Action {
    Action {
        project_id: Uuid::new_v4(),
        target_lock: TargetLock {
            instance_id: Uuid::new_v4(),
            version_kind: VersionKind::WindowFocus,
            revision: NonZeroU64::new(12),
            adapter_version: "1.1.0".into(),
        },
        draft_id: Uuid::new_v4(),
        draft_revision: NonZeroU64::new(3).unwrap(),
        grant_digest: [42; 32],
        idempotency_key: Uuid::new_v4(),
        kind: ActionKind::Task,
    }
}

struct Target {
    current: Action,
    caps: Capabilities,
    calls: usize,
    reads: Cell<usize>,
    proof: Proof,
    reply: Option<Proof>,
    foreign: bool,
}

impl Target {
    fn new(action: &Action) -> Self {
        Self {
            current: action.clone(),
            calls: 0,
            reads: Cell::new(0),
            proof: Proof::Unknown,
            reply: None,
            foreign: false,
            caps: Capabilities {
                can_send: true,
                has_receipt: true,
                can_cancel: false,
                supports_dedup: false,
                target_version: TargetVersion {
                    kind: VersionKind::WindowFocus,
                    min_supported_version: Some("1.0.0".into()),
                },
            },
        }
    }
    fn evidence(&self, proof: Proof) -> Evidence {
        let mut action = self.current.clone();
        if self.foreign {
            action.project_id = Uuid::new_v4();
        }
        Evidence { action, proof }
    }
}

impl DeliveryAdapter for Target {
    fn inspect(&self, _: &Action) -> Result<Inspection, DeliveryError> {
        Ok(Inspection {
            current: self.current.clone(),
            capabilities: self.caps.clone(),
        })
    }
    fn prepare(&self, _: &Action) -> Result<(), DeliveryError> {
        Ok(())
    }
    fn deliver(&mut self, _: &Action) -> Evidence {
        self.calls += 1;
        self.evidence(self.proof)
    }
    fn query_receipt(&self, _: &Action) -> Option<Evidence> {
        self.reads.set(self.reads.get() + 1);
        self.reply.map(|proof| self.evidence(proof))
    }
}

fn open(home: &TempDir) -> DeliveryService {
    DeliveryService {
        journal: Journal::open(home.path()).unwrap(),
    }
}

#[test]
fn lost_ack_reopens_only_the_original_receipt_without_dedup_support() {
    let home = TempDir::new().unwrap();
    let action = fixture();
    let mut target = Target::new(&action);
    let mut service = open(&home);
    let ready = service.prepare(&target, &action).unwrap();
    assert_eq!(
        service.deliver(&mut target, ready),
        Ok(Receipt::OutcomeUnknown)
    );
    drop(service);
    let mut service = open(&home);
    let duplicate = service.prepare(&target, &action).unwrap();
    assert_eq!(
        service.deliver(&mut target, duplicate),
        Ok(Receipt::OutcomeUnknown)
    );
    target.reply = Some(Proof::TargetAccepted);
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Delivered)
    );
    target.reply = Some(Proof::Rejected);
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Delivered)
    );
    target.reply = Some(Proof::TerminalArtifact(Uuid::new_v4()));
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Completed)
    );
    assert_eq!(target.calls, 1);
    assert_eq!(target.reads.get(), 4);
}

#[test]
fn recheck_focus_grant_capabilities_and_canonical_binding_before_dispatch() {
    let home = TempDir::new().unwrap();
    let action = fixture();
    let mut target = Target::new(&action);
    let mut service = open(&home);
    let ready = service.prepare(&target, &action).unwrap();
    target.current.target_lock.revision = NonZeroU64::new(13);
    assert_eq!(
        service.deliver(&mut target, ready),
        Err(DeliveryError::Conflict)
    );
    target.current = action.clone();
    let ready = service.prepare(&target, &action).unwrap();
    target.current.grant_digest = [8; 32];
    assert_eq!(
        service.deliver(&mut target, ready),
        Err(DeliveryError::Revoked)
    );
    target.current = action.clone();
    let ready = service.prepare(&target, &action).unwrap();
    target.caps.has_receipt = false;
    assert_eq!(
        service.deliver(&mut target, ready),
        Err(DeliveryError::Conflict)
    );
    assert_eq!(target.calls, 0);
    target.caps.can_send = false;
    let draft = service.prepare(&target, &action).unwrap();
    assert_eq!(
        service.deliver(&mut target, draft),
        Err(DeliveryError::Unsupported)
    );
    assert_eq!(target.calls, 0);
    target.caps.can_send = true;
    target.proof = Proof::TargetAccepted;
    let ready = service.prepare(&target, &action).unwrap();
    assert_eq!(
        service.deliver(&mut target, ready),
        Ok(Receipt::OutcomeUnknown)
    );
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::OutcomeUnknown)
    );
    assert_eq!(target.reads.get(), 0);
    target.current.draft_id = Uuid::new_v4();
    let changed = service.prepare(&target, &target.current).unwrap();
    assert_eq!(
        service.deliver(&mut target, changed),
        Err(DeliveryError::Conflict)
    );
    assert_eq!(target.calls, 1);
}

#[test]
fn projection_cannot_borrow_task_or_wrong_revision_evidence() {
    let home = TempDir::new().unwrap();
    let mut action = fixture();
    action.kind = ActionKind::Configuration;
    let mut target = Target::new(&action);
    let mut service = open(&home);
    target.proof = Proof::StorageReadback(NonZeroU64::new(1).unwrap());
    let prepared = service.prepare(&target, &action).unwrap();
    assert_eq!(
        service.deliver(&mut target, prepared),
        Ok(Receipt::OutcomeUnknown)
    );
    target.reply = Some(Proof::TargetAccepted);
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::OutcomeUnknown)
    );
    target.reply = Some(Proof::StorageReadback(action.draft_revision));
    assert_eq!(service.query_receipt(&target, &action), Ok(Receipt::Saved));
    target.reply = Some(Proof::Loaded(action.draft_revision));
    target.foreign = true;
    assert_eq!(service.query_receipt(&target, &action), Ok(Receipt::Saved));
    target.foreign = false;
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Adopted)
    );
}

#[test]
fn interrupted_claim_reopens_unknown_and_takes_no_second_dispatch() {
    let home = TempDir::new().unwrap();
    let action = fixture();
    let mut target = Target::new(&action);
    let mut first = open(&home);
    let mut other = open(&home);
    assert!(first.journal.claim(&action).unwrap());
    assert!(!other.journal.claim(&action).unwrap());
    drop(first);
    drop(other);
    let mut recovered = open(&home);
    let pending = recovered.prepare(&target, &action).unwrap();
    assert_eq!(
        recovered.deliver(&mut target, pending),
        Ok(Receipt::OutcomeUnknown)
    );
    assert_eq!(target.calls, 0);
    target.reply = Some(Proof::Rejected);
    assert_eq!(
        recovered.query_receipt(&target, &action),
        Ok(Receipt::Failed)
    );
    target.reply = Some(Proof::UserConfirmed);
    assert_eq!(
        recovered.query_receipt(&target, &action),
        Ok(Receipt::Failed)
    );
}

#[test]
fn reached_target_is_not_a_proof_of_completion_and_empty_evidence_is_ignored() {
    let home = TempDir::new().unwrap();
    let action = fixture();
    let mut target = Target::new(&action);
    target.proof = Proof::TargetAccepted;
    let mut service = open(&home);
    let ready = service.prepare(&target, &action).unwrap();
    assert_eq!(service.deliver(&mut target, ready), Ok(Receipt::Delivered));
    target.reply = Some(Proof::TerminalArtifact(Uuid::nil()));
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Delivered)
    );
    target.reply = Some(Proof::UserConfirmed);
    assert_eq!(
        service.query_receipt(&target, &action),
        Ok(Receipt::Completed)
    );
}

#[test]
fn unknown_adapter_version_and_unrecognized_action_fields_are_rejected() {
    let home = TempDir::new().unwrap();
    let action = fixture();
    let mut target = Target::new(&action);
    target.caps.target_version.min_supported_version = Some("2.0.0".into());
    assert_eq!(
        open(&home).inspect(&target, &action),
        Err(DeliveryError::Unsupported)
    );
    let mut wire = serde_json::to_value(&action).unwrap();
    assert!(wire.get("targetLock").is_some());
    wire["command"] = serde_json::json!("unrecognized");
    assert!(serde_json::from_value::<Action>(wire).is_err());
}

#[test]
fn unassigned_archived_other_projects_and_revoked_memory_cannot_transfer() {
    use graph::*;
    struct Scope {
        project: Project,
        source: Session,
        target: Session,
        allowed: RevisionRef,
    }
    impl ContextAuthority for Scope {
        fn project(&self, _: Uuid) -> Option<Project> {
            Some(self.project.clone())
        }
        fn session(&self, id: Uuid) -> Option<Session> {
            [self.source, self.target]
                .into_iter()
                .find(|session| session.session_id == id)
        }
        fn can_read(&self, _: Session, item: ContextItem) -> bool {
            item == ContextItem::Memory(MemoryItem(self.allowed))
        }
    }
    let versioned = || RevisionRef {
        id: Uuid::new_v4(),
        revision: NonZeroU64::MIN,
    };
    let project = Project {
        project: versioned(),
        directories: vec![Uuid::new_v4()],
        archived: false,
    };
    let session = || Session {
        session_id: Uuid::new_v4(),
        project_id: Some(project.project.id),
        instance_id: Uuid::new_v4(),
        external_session_ref: Uuid::new_v4(),
    };
    let mut scope = Scope {
        source: session(),
        target: session(),
        project,
        allowed: versioned(),
    };
    let manifest = ContextManifest {
        project: scope.project.project,
        source_session_id: scope.source.session_id,
        items: vec![ContextItem::Memory(MemoryItem(scope.allowed))],
    };
    let target = scope.target.session_id;
    assert_eq!(
        manifest.for_session(&scope, target).unwrap().items,
        manifest.items
    );
    for kind in ["credential_ref", "capability", "capture"] {
        let mut wire = serde_json::to_value(&manifest).unwrap();
        wire["items"][0]["kind"] = serde_json::json!(kind);
        assert!(serde_json::from_value::<ContextManifest>(wire).is_err());
    }
    for id in [None, Some(Uuid::new_v4())] {
        scope.target.project_id = id;
        assert_eq!(
            manifest.for_session(&scope, target),
            Err(DeliveryError::Revoked)
        );
    }
    scope.target.project_id = scope.source.project_id;
    scope.project.archived = true;
    assert_eq!(
        manifest.for_session(&scope, target),
        Err(DeliveryError::Revoked)
    );
    scope.project.archived = false;
    scope.allowed = versioned();
    assert_eq!(
        manifest.for_session(&scope, target),
        Err(DeliveryError::Revoked)
    );
}

#[test]
fn missing_database_with_hot_journal_does_not_reinitialize_claims() {
    let home = TempDir::new().unwrap();
    let db = home.path().join("delivery-v1.sqlite3");
    let hot = home.path().join("delivery-v1.sqlite3-wal");
    std::fs::write(&hot, b"fixture").unwrap();
    assert!(Journal::open(home.path()).is_err());
    assert!(!db.exists());
    std::fs::write(&db, []).unwrap();
    assert!(Journal::open(home.path()).is_err());
    assert_eq!(std::fs::read(hot).unwrap(), b"fixture");
}
