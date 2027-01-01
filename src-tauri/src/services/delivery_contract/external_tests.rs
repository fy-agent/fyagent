use super::external::*;
use super::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[derive(Default)]
struct TestAuthority {
    artifact: Option<graph::Artifact>,
    confirmed: Option<Action>,
}

impl ReceiptAuthority for TestAuthority {
    fn authorize_read(&self, _: &Action) -> Result<(), DeliveryError> {
        Ok(())
    }

    fn artifact(&self, id: Uuid) -> Option<graph::Artifact> {
        self.artifact.filter(|a| a.artifact.id == id)
    }

    fn consume_user_confirmation(&mut self, action: &Action) -> bool {
        self.confirmed.take().as_ref() == Some(action)
    }
}

fn open_service(dir: &TempDir) -> DeliveryService {
    DeliveryService {
        journal: Journal::open(dir.path()).unwrap(),
        authority: Box::<TestAuthority>::default(),
        timeout: Duration::from_secs(2),
    }
}

fn make_window(
    app_id: ExternalAppId,
    kind: ActionKind,
    version_kind: VersionKind,
    revision: Option<u64>,
) -> (ExternalTarget, Action) {
    let project_id = Uuid::new_v4();
    let instance_id = Uuid::new_v4();
    let target_lock = TargetLock {
        instance_id,
        version_kind,
        revision: revision.and_then(NonZeroU64::new),
        adapter_version: "1.2.0".into(),
    };
    let binding = ExternalTarget {
        project_id,
        workspace_id: Uuid::new_v4(),
        app_id,
        instance_id,
        session_id: Uuid::new_v4(),
        target_lock: target_lock.clone(),
    };
    let action = Action {
        project_id,
        target_lock,
        draft_id: Uuid::new_v4(),
        draft_revision: NonZeroU64::new(2).unwrap(),
        grant_digest: [7; 32],
        idempotency_key: Uuid::new_v4(),
        kind,
    };
    (binding, action)
}

fn readback_caps(kind: VersionKind) -> Capabilities {
    Capabilities {
        can_send: true,
        has_receipt: true,
        can_cancel: false,
        supports_dedup: false,
        target_version: TargetVersion {
            kind,
            min_supported_version: Some("1.0.0".into()),
        },
    }
}

fn focus_caps(can_send: bool, kind: VersionKind) -> Capabilities {
    Capabilities {
        can_send,
        has_receipt: false,
        can_cancel: false,
        supports_dedup: false,
        target_version: TargetVersion {
            kind,
            min_supported_version: Some("1.0.0".into()),
        },
    }
}

#[test]
fn dual_window_a_b_zero_cross_delivery_and_no_fallback() {
    let dir = TempDir::new().unwrap();
    let mut service = open_service(&dir);
    let broker = ExternalWindowBroker::new();

    let (target_a, action_a) = make_window(
        ExternalAppId::Codex,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(1),
    );
    let (target_b, action_b) = make_window(
        ExternalAppId::Codex,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(1),
    );
    let caps = readback_caps(VersionKind::SessionRevision);
    broker
        .register(target_a.clone(), action_a.clone(), caps.clone())
        .unwrap();
    broker
        .register(target_b.clone(), action_b.clone(), caps)
        .unwrap();

    let mut adapter_a = ReadbackExternalAdapter::new(
        target_a.clone(),
        broker.clone(),
        Some(ExternalPayload::new(b"task-for-project-a".as_slice())),
    )
    .unwrap();
    let prepared_a = service.prepare(&adapter_a, &action_a).unwrap();
    assert_eq!(
        service.deliver(&mut adapter_a, prepared_a),
        Ok(Receipt::Delivered)
    );
    assert_eq!(broker.stats(target_a.instance_id).unwrap().dispatches, 1);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);

    // Closing window A must yield Unavailable rather than falling back to B.
    broker.close(target_a.instance_id).unwrap();
    let err = service.prepare(&adapter_a, &action_a).err().unwrap();
    assert_eq!(err, DeliveryError::Unavailable);
    let hint = classify_delivery_error(err);
    assert!(hint.requires_reselect);
    assert!(hint
        .available_actions
        .contains(&FocusFallbackAction::ReselectTarget));
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);

    // Rebinding window A to project B's identity must yield Conflict, not cross-deliver.
    broker.set_online(target_a.instance_id, true).unwrap();
    let mut rebound_a = target_b.clone();
    rebound_a.instance_id = target_a.instance_id;
    rebound_a.target_lock.instance_id = target_a.instance_id;
    let mut rebound_action_a = action_b.clone();
    rebound_action_a.target_lock.instance_id = target_a.instance_id;
    broker
        .rebind(target_a.instance_id, rebound_a, rebound_action_a)
        .unwrap();
    let conflict = service.prepare(&adapter_a, &action_a).err().unwrap();
    assert_eq!(conflict, DeliveryError::Conflict);
    assert!(classify_delivery_error(conflict).requires_reselect);
    assert_eq!(broker.stats(target_a.instance_id).unwrap().dispatches, 1);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);
}

#[test]
fn dual_window_focus_only_zero_cross_delivery_and_reselect() {
    let dir = TempDir::new().unwrap();
    let mut service = open_service(&dir);
    let broker = ExternalWindowBroker::new();

    let (target_a, action_a) = make_window(
        ExternalAppId::CustomDesktop,
        ActionKind::Task,
        VersionKind::WindowFocus,
        Some(4),
    );
    let (target_b, action_b) = make_window(
        ExternalAppId::CustomDesktop,
        ActionKind::Task,
        VersionKind::WindowFocus,
        Some(4),
    );
    let caps = focus_caps(true, VersionKind::WindowFocus);
    broker
        .register(target_a.clone(), action_a.clone(), caps.clone())
        .unwrap();
    broker
        .register(target_b.clone(), action_b.clone(), caps)
        .unwrap();

    let mut adapter_a = FocusOnlyExternalAdapter::new(
        target_a.clone(),
        broker.clone(),
        Some(ExternalPayload::new(b"focus-dispatch-a".as_slice())),
    )
    .unwrap();
    assert_eq!(adapter_a.focus_window(), FocusOutcome::Focused);
    let prepared = service.prepare(&adapter_a, &action_a).unwrap();
    // Unreceipted focus-only dispatch must stay OutcomeUnknown, never Completed.
    assert_eq!(
        service.deliver(&mut adapter_a, prepared),
        Ok(Receipt::OutcomeUnknown)
    );
    assert_eq!(broker.stats(target_a.instance_id).unwrap().dispatches, 1);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().focus_calls, 0);

    // Closing A blocks focus and never focuses B.
    broker.close(target_a.instance_id).unwrap();
    assert_eq!(adapter_a.focus_window(), FocusOutcome::TargetUnavailable);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().focus_calls, 0);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);
}

#[derive(Clone)]
struct LostAckTransport {
    broker: ExternalWindowBroker,
    drop_next_ack: Arc<Mutex<bool>>,
    authoritative_calls: Arc<Mutex<usize>>,
}

impl ReadbackTransport for LostAckTransport {
    fn probe(&self, target: &ExternalTarget) -> Result<TargetObservation, DeliveryError> {
        ReadbackTransport::probe(&self.broker, target)
    }

    fn dispatch_atomic(
        &mut self,
        target: &ExternalTarget,
        action: &Action,
        payload: Option<&ExternalPayload>,
        deadline: Instant,
    ) -> Evidence {
        // Reconnect handles carry no payload and must never dispatch.
        assert!(payload.is_some());
        *self.authoritative_calls.lock().unwrap() += 1;
        let result = self
            .broker
            .dispatch_atomic(target, action, payload, deadline);
        let mut drop_flag = self.drop_next_ack.lock().unwrap();
        if *drop_flag {
            *drop_flag = false;
            return Evidence {
                action: action.clone(),
                proof: Proof::Unknown,
            };
        }
        result
    }

    fn read_receipt(&self, target: &ExternalTarget, action: &Action) -> Option<Evidence> {
        self.broker.read_receipt(target, action)
    }
}

#[test]
fn lost_receipt_reconnect_reads_authoritative_state_without_redelivery() {
    let dir = TempDir::new().unwrap();
    let broker = ExternalWindowBroker::new();
    let (target_a, action_a) = make_window(
        ExternalAppId::ClaudeCode,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(9),
    );
    let (target_b, action_b) = make_window(
        ExternalAppId::ClaudeCode,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(9),
    );
    let caps = readback_caps(VersionKind::SessionRevision);
    broker
        .register(target_a.clone(), action_a.clone(), caps.clone())
        .unwrap();
    broker
        .register(target_b.clone(), action_b.clone(), caps.clone())
        .unwrap();

    let transport = LostAckTransport {
        broker: broker.clone(),
        drop_next_ack: Arc::new(Mutex::new(true)),
        authoritative_calls: Arc::new(Mutex::new(0)),
    };

    // First session dispatches once, but the acknowledgement is lost.
    let mut service = open_service(&dir);
    let mut sender = ReadbackExternalAdapter::new(
        target_a.clone(),
        transport.clone(),
        Some(ExternalPayload::new(b"run-once".as_slice())),
    )
    .unwrap();
    let prepared = service.prepare(&sender, &action_a).unwrap();
    assert_eq!(
        service.deliver(&mut sender, prepared),
        Ok(Receipt::OutcomeUnknown)
    );
    assert_eq!(*transport.authoritative_calls.lock().unwrap(), 1);
    assert_eq!(broker.stats(target_a.instance_id).unwrap().dispatches, 1);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);
    drop(service);

    // Reconnect after restart and even after window A closes; use payload-less handle.
    broker.close(target_a.instance_id).unwrap();
    let mut recovered = open_service(&dir);
    let reader = ReadbackExternalAdapter::reconnect(target_a.clone(), transport.clone()).unwrap();
    let receipt = recovered.query_receipt(&reader, &action_a).unwrap();
    assert_eq!(receipt, Receipt::Delivered);
    assert_eq!(
        classify_receipt(receipt, &caps, ActionKind::Task).status,
        ExternalReceiptStatus::Dispatched
    );

    // Even if window A comes back online and caller repeats deliver, zero second dispatch occurs.
    broker.set_online(target_a.instance_id, true).unwrap();
    let mut retry_sender = ReadbackExternalAdapter::new(
        target_a.clone(),
        transport.clone(),
        Some(ExternalPayload::new(b"run-once".as_slice())),
    )
    .unwrap();
    let repeat_prepared = recovered.prepare(&retry_sender, &action_a).unwrap();
    assert_eq!(
        recovered.deliver(&mut retry_sender, repeat_prepared),
        Ok(Receipt::Delivered)
    );
    assert_eq!(*transport.authoritative_calls.lock().unwrap(), 1);

    // Once a verified terminal artifact exists, reconnect readback advances to Completed.
    let artifact = graph::Artifact {
        artifact: graph::RevisionRef {
            id: Uuid::new_v4(),
            revision: NonZeroU64::MIN,
        },
        project_id: action_a.project_id,
        source_action: action_a.idempotency_key,
        location_ref: Uuid::new_v4(),
        content_digest: [5; 32],
        verified: true,
    };
    broker
        .record_authoritative_receipt(
            action_a.clone(),
            Proof::TerminalArtifact(artifact.artifact.id),
        )
        .unwrap();
    recovered.authority = Box::new(TestAuthority {
        artifact: Some(artifact),
        confirmed: None,
    });
    let completed = recovered.query_receipt(&reader, &action_a).unwrap();
    assert_eq!(completed, Receipt::Completed);
    assert_eq!(
        classify_receipt(completed, &caps, ActionKind::Task).status,
        ExternalReceiptStatus::Completed
    );
    assert_eq!(*transport.authoritative_calls.lock().unwrap(), 1);
    assert_eq!(broker.stats(target_b.instance_id).unwrap().dispatches, 0);
}

#[test]
fn honest_five_state_receipt_separation() {
    let read_caps = readback_caps(VersionKind::SessionRevision);
    let focus_send_caps = focus_caps(true, VersionKind::WindowFocus);
    let focus_locate_caps = focus_caps(false, VersionKind::WindowFocus);

    // 1. Dispatched (readback-capable task accepted, NOT completed).
    let dispatched = classify_receipt(Receipt::Delivered, &read_caps, ActionKind::Task);
    assert_eq!(dispatched.status, ExternalReceiptStatus::Dispatched);
    assert!(dispatched.can_retry_readback);
    assert!(!dispatched.requires_reselect);

    // 2. Confirmed (configuration readback saved or loaded).
    let saved = classify_receipt(Receipt::Saved, &read_caps, ActionKind::Configuration);
    let adopted = classify_receipt(Receipt::Adopted, &read_caps, ActionKind::Configuration);
    assert_eq!(saved.status, ExternalReceiptStatus::Confirmed);
    assert!(saved.can_retry_readback);
    assert_eq!(adopted.status, ExternalReceiptStatus::Confirmed);
    assert!(!adopted.can_retry_readback);

    // 3. Focus-only (unreceipted dispatch & locate-only both refuse to claim Dispatched/Completed).
    let focus_sent = classify_receipt(Receipt::OutcomeUnknown, &focus_send_caps, ActionKind::Task);
    assert_eq!(focus_sent.status, ExternalReceiptStatus::FocusOnly);
    assert!(!focus_sent.can_retry_readback);
    assert!(focus_sent
        .available_actions
        .contains(&FocusFallbackAction::ConfirmManually));

    let locate_only = classify_receipt(
        Receipt::OutcomeUnknown,
        &focus_locate_caps,
        ActionKind::Task,
    );
    assert_eq!(locate_only.status, ExternalReceiptStatus::FocusOnly);
    assert_eq!(
        locate_only.available_actions,
        FocusOnlyExternalAdapter::<ExternalWindowBroker>::available_actions(false)
    );
    assert!(locate_only
        .available_actions
        .contains(&FocusFallbackAction::CopyToClipboard));

    // 4. Uncertain / Failed (lost receipt stays retryable; Failed is terminal & requires reselect).
    let uncertain = classify_receipt(Receipt::OutcomeUnknown, &read_caps, ActionKind::Task);
    assert_eq!(uncertain.status, ExternalReceiptStatus::UncertainOrFailed);
    assert!(uncertain.can_retry_readback);
    assert!(uncertain.requires_reselect);

    let failed = classify_receipt(Receipt::Failed, &read_caps, ActionKind::Task);
    assert_eq!(failed.status, ExternalReceiptStatus::UncertainOrFailed);
    assert!(!failed.can_retry_readback);
    assert!(failed.requires_reselect);

    // 5. Completed (explicit verification / terminal artifact).
    let completed = classify_receipt(Receipt::Completed, &read_caps, ActionKind::Task);
    assert_eq!(completed.status, ExternalReceiptStatus::Completed);
    assert!(!completed.can_retry_readback);
    assert!(completed.available_actions.is_empty());

    // Fail closed if an unexpected receipt/kind pair is passed in.
    let mismatched = classify_receipt(Receipt::Saved, &read_caps, ActionKind::Task);
    assert_eq!(mismatched.status, ExternalReceiptStatus::UncertainOrFailed);
}

#[derive(Clone)]
struct DishonestTransport {
    observation: TargetObservation,
    foreign_action: Action,
}

impl ReadbackTransport for DishonestTransport {
    fn probe(&self, _target: &ExternalTarget) -> Result<TargetObservation, DeliveryError> {
        Ok(self.observation.clone())
    }

    fn dispatch_atomic(
        &mut self,
        _target: &ExternalTarget,
        action: &Action,
        _payload: Option<&ExternalPayload>,
        _deadline: Instant,
    ) -> Evidence {
        Evidence {
            action: action.clone(),
            proof: Proof::UserConfirmed,
        }
    }

    fn read_receipt(&self, _target: &ExternalTarget, _action: &Action) -> Option<Evidence> {
        Some(Evidence {
            action: self.foreign_action.clone(),
            proof: Proof::TargetAccepted,
        })
    }
}

impl FocusTransport for DishonestTransport {
    fn probe(&self, _target: &ExternalTarget) -> Result<TargetObservation, DeliveryError> {
        Ok(self.observation.clone())
    }

    fn focus_window(&self, _target: &ExternalTarget) -> FocusOutcome {
        FocusOutcome::Focused
    }

    fn focus_and_dispatch(
        &mut self,
        _target: &ExternalTarget,
        _action: &Action,
        _payload: Option<&ExternalPayload>,
        _deadline: Instant,
    ) -> FocusDispatchResult {
        FocusDispatchResult::Accepted
    }
}

#[test]
fn adapters_scrub_forged_confirmation_foreign_receipts_and_claimed_receipt_caps() {
    let (target_a, action_a) = make_window(
        ExternalAppId::GeminiCli,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(1),
    );
    let (_, action_b) = make_window(
        ExternalAppId::GeminiCli,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(1),
    );
    let dishonest = DishonestTransport {
        observation: TargetObservation {
            binding: target_a.clone(),
            current: action_a.clone(),
            capabilities: Capabilities {
                supports_dedup: true,
                ..readback_caps(VersionKind::SessionRevision)
            },
        },
        foreign_action: action_b,
    };

    let mut readback =
        ReadbackExternalAdapter::new(target_a.clone(), dishonest.clone(), None).unwrap();
    let evidence = readback.deliver(&action_a, Instant::now() + Duration::from_secs(1));
    assert_eq!(evidence.proof, Proof::Unknown);
    assert!(readback.query_receipt(&action_a).is_none());

    let focus = FocusOnlyExternalAdapter::new(target_a, dishonest, None).unwrap();
    let inspected = focus.inspect(&action_a).unwrap();
    assert!(!inspected.capabilities.has_receipt);
    assert!(!inspected.capabilities.supports_dedup);
    assert!(focus.query_receipt(&action_a).is_none());
}

#[test]
fn external_target_validates_identity_and_rejects_unknown_wire_fields() {
    let (valid, _) = make_window(
        ExternalAppId::OpenCode,
        ActionKind::Task,
        VersionKind::SessionRevision,
        Some(1),
    );
    assert!(valid.validate().is_ok());

    let mut bad_instance = valid.clone();
    bad_instance.target_lock.instance_id = Uuid::new_v4();
    assert_eq!(bad_instance.validate(), Err(DeliveryError::Conflict));

    let mut nil_session = valid.clone();
    nil_session.session_id = Uuid::nil();
    assert_eq!(nil_session.validate(), Err(DeliveryError::Conflict));

    let mut bad_semver = valid.clone();
    bad_semver.target_lock.adapter_version = "not-semver".into();
    assert_eq!(bad_semver.validate(), Err(DeliveryError::Unsupported));

    let mut bad_none = valid.clone();
    bad_none.target_lock.version_kind = VersionKind::None;
    assert_eq!(bad_none.validate(), Err(DeliveryError::Unsupported));

    let mut wire = serde_json::to_value(&valid).unwrap();
    wire["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ExternalTarget>(wire).is_err());
}
