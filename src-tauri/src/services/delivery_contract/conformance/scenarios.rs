use super::*;
use DeliveryError::{Conflict, NotFound, Revoked, Unavailable, Unsupported};
use Receipt::{Adopted, Completed, Delivered, Failed, OutcomeUnknown, Saved};

pub(super) fn receipt_order<A: DeliveryAdapter>(mount: Mount<A>) {
    for terminal_first in [false, true] {
        let dir = TempDir::new().unwrap();
        let mut host = service(&dir);
        let a = task();
        let mut rig = Rig::new(mount, a.clone(), native());
        let artifact = graph::Artifact {
            artifact: graph::RevisionRef {
                id: Uuid::new_v4(),
                revision: a.draft_revision,
            },
            project_id: a.project_id,
            source_action: a.idempotency_key,
            location_ref: Uuid::new_v4(),
            content_digest: [7; 32],
            verified: true,
        };
        let terminal = Proof::TerminalArtifact(artifact.artifact.id);
        assert_eq!(rig.start(&mut host, Proof::Unknown), Ok(OutcomeUnknown));
        // An adapter alone cannot attest to user confirmation or an artifact.
        for proof in [Proof::UserConfirmed, terminal] {
            assert_eq!(rig.observe(&mut host, &a, proof), OutcomeUnknown);
        }
        host.authority = Box::new(Authority {
            artifact: Some(artifact),
            confirmed: None,
        });
        let pending = [
            Proof::TargetAccepted,
            Proof::TargetAccepted,
            Proof::Unknown,
            Proof::Rejected,
        ];
        if !terminal_first {
            for proof in pending {
                assert_eq!(rig.observe(&mut host, &a, proof), Delivered);
            }
        }
        assert_eq!(rig.observe(&mut host, &a, terminal), Completed);
        drop(host);
        let mut host = service(&dir);
        rig.adapter = mount(rig.control.clone());
        for proof in [terminal, Proof::TargetAccepted, Proof::Rejected] {
            assert_eq!(rig.observe(&mut host, &a, proof), Completed);
        }
        rig.audit(1, 1, if terminal_first { 3 } else { 3 + pending.len() });
    }
    let dir = TempDir::new().unwrap();
    let mut host = service(&dir);
    let mut rig = Rig::new(mount, task(), native());
    assert_eq!(rig.start(&mut host, Proof::Rejected), Ok(Failed));
    assert_eq!(
        rig.observe(&mut host, &rig.action, Proof::TargetAccepted),
        Failed
    );
    rig.audit(1, 0, 0);
}

pub(super) fn configuration<A: DeliveryAdapter>(mount: Mount<A>) {
    for loaded_first in [false, true] {
        let dir = TempDir::new().unwrap();
        let mut host = service(&dir);
        let mut a = task();
        a.kind = ActionKind::Configuration;
        a.target_lock.version_kind = VersionKind::DocumentRevision;
        let mut caps = native();
        caps.target_version.kind = a.target_lock.version_kind;
        let mut rig = Rig::new(mount, a.clone(), caps);
        let saved = Proof::StorageReadback(a.draft_revision);
        let loaded = Proof::Loaded(a.draft_revision);
        if loaded_first {
            assert_eq!(rig.start(&mut host, loaded), Ok(Adopted));
        } else {
            assert_eq!(rig.start(&mut host, saved), Ok(Saved));
            for proof in [
                saved,
                Proof::Loaded(NonZeroU64::new(1).unwrap()),
                Proof::TargetAccepted,
            ] {
                assert_eq!(rig.observe(&mut host, &a, proof), Saved);
            }
            assert_eq!(rig.observe(&mut host, &a, loaded), Adopted);
        }
        assert_eq!(rig.observe(&mut host, &a, saved), Adopted);
        rig.audit(1, 1, if loaded_first { 0 } else { 4 });
    }
}

pub(super) fn interrupted<A: DeliveryAdapter>(mount: Mount<A>) {
    for supports_dedup in [false, true] {
        let dir = TempDir::new().unwrap();
        let mut host = service(&dir);
        let mut rig = Rig::new(
            mount,
            task(),
            Capabilities {
                supports_dedup,
                ..native()
            },
        );
        assert_eq!(rig.start(&mut host, Proof::Unknown), Ok(OutcomeUnknown));
        rig.audit(1, 1, 0);
        drop(host);
        let mut host = service(&dir);
        rig.adapter = mount(rig.control.clone());
        rig.control.lock().unwrap().online = false;
        assert_eq!(
            host.query_receipt(&rig.adapter, &rig.action),
            Ok(OutcomeUnknown)
        );
        assert!(matches!(
            host.prepare(&rig.adapter, &rig.action),
            Err(Unavailable)
        ));
        rig.control.lock().unwrap().online = true;
        // Upgrading an adapter does not transfer ownership of the original key.
        let mut upgraded = rig.action.clone();
        upgraded.target_lock.adapter_version = "1.3.0".into();
        let mut other = Rig::new(
            mount,
            upgraded,
            rig.control.lock().unwrap().capabilities.clone(),
        );
        assert_eq!(other.start(&mut host, Proof::TargetAccepted), Err(Conflict));
        other.audit(0, 0, 0);
        // Even if a caller submits the original action again, only query it.
        let repeated = host.prepare(&rig.adapter, &rig.action).unwrap();
        assert_eq!(host.deliver(&mut rig.adapter, repeated), Ok(OutcomeUnknown));
        assert_eq!(
            rig.observe(&mut host, &rig.action, Proof::TargetAccepted),
            Delivered
        );
        rig.audit(1, 1, 3);
    }
    // Claim persisted, but the worker deadline has elapsed before dispatch.
    let dir = TempDir::new().unwrap();
    let mut host = service(&dir);
    let mut rig = Rig::new(mount, task(), native());
    host.timeout = Duration::ZERO;
    assert_eq!(
        rig.start(&mut host, Proof::TargetAccepted),
        Ok(OutcomeUnknown)
    );
    drop(host);
    let mut host = service(&dir);
    rig.adapter = mount(rig.control.clone());
    let repeated = host.prepare(&rig.adapter, &rig.action).unwrap();
    assert_eq!(host.deliver(&mut rig.adapter, repeated), Ok(OutcomeUnknown));
    rig.audit(0, 0, 1);
}

pub(super) fn binding<A: DeliveryAdapter>(mount: Mount<A>) {
    let dir = TempDir::new().unwrap();
    let mut host = service(&dir);
    let a = task();
    let mut b = a.clone();
    b.target_lock.instance_id = Uuid::new_v4();
    type Drift = (fn(&mut Scenario), DeliveryError);
    let drifts: &[Drift] = &[
        (
            |s| s.current.target_lock.adapter_version = "1.3.0".into(),
            Conflict,
        ),
        (
            |s| s.current.target_lock.revision = NonZeroU64::new(2),
            Conflict,
        ),
        (|s| s.current.project_id = Uuid::new_v4(), Conflict),
        (
            |s| s.current.draft_revision = NonZeroU64::new(3).unwrap(),
            Conflict,
        ),
        (|s| s.current.grant_digest = [0; 32], Revoked),
        (|s| s.capabilities.can_cancel = true, Conflict),
        (|s| s.online = false, Unavailable),
    ];
    for &(change, expected) in drifts {
        let mut rig = Rig::new(mount, a.clone(), native());
        let ready = rig.prepare(&host);
        change(&mut rig.control.lock().unwrap());
        assert_eq!(host.deliver(&mut rig.adapter, ready), Err(expected));
        rig.audit(0, 0, 0);
    }
    let mut caps = native();
    caps.target_version.min_supported_version = Some("2.0.0".into());
    let rig = Rig::new(mount, a.clone(), caps);
    assert!(matches!(host.prepare(&rig.adapter, &a), Err(Unsupported)));
    rig.audit(0, 0, 0);
    let mut rig = Rig::new(mount, a.clone(), native());
    rig.control.lock().unwrap().switch_at_commit = Some(b);
    assert_eq!(
        rig.start(&mut host, Proof::TargetAccepted),
        Ok(OutcomeUnknown)
    );
    rig.audit(1, 0, 0);

    let a = task();
    let mut b = a.clone();
    b.target_lock.instance_id = Uuid::new_v4();
    let mut first = Rig::new(mount, a.clone(), native());
    let mut other = Rig::new(mount, b.clone(), native());
    assert_eq!(first.start(&mut host, Proof::Unknown), Ok(OutcomeUnknown));
    assert_eq!(
        first.observe(&mut host, &b, Proof::TargetAccepted),
        OutcomeUnknown
    );
    assert_eq!(host.query_receipt(&other.adapter, &b), Err(Conflict));
    assert_eq!(other.start(&mut host, Proof::TargetAccepted), Err(Conflict));
    other.audit(0, 0, 0);
    assert_eq!(
        first.observe(&mut host, &a, Proof::TargetAccepted),
        Delivered
    );
    first.audit(1, 1, 2);
    b.idempotency_key = Uuid::new_v4();
    let mut independent = Rig::new(mount, b, native());
    assert_eq!(
        independent.start(&mut host, Proof::TargetAccepted),
        Ok(Delivered)
    );
    independent.audit(1, 1, 0);
    first.audit(1, 1, 2);
}

pub(super) fn paste_only<A: DeliveryAdapter>(mount: Mount<A>) {
    let dir = TempDir::new().unwrap();
    let mut host = service(&dir);
    let mut a = task();
    a.target_lock.version_kind = VersionKind::WindowFocus;
    let mut caps = native();
    caps.target_version.kind = a.target_lock.version_kind;
    caps.can_send = false;
    caps.has_receipt = false;
    let mut rig = Rig::new(mount, a, caps);
    assert_eq!(
        rig.start(&mut host, Proof::TargetAccepted),
        Err(Unsupported)
    );
    assert_eq!(host.query_receipt(&rig.adapter, &rig.action), Err(NotFound));
    rig.audit(0, 0, 0);
}

pub(super) fn unreceipted<A: DeliveryAdapter>(mount: Mount<A>) {
    let dir = TempDir::new().unwrap();
    let mut host = service(&dir);
    let mut a = task();
    a.target_lock.version_kind = VersionKind::None;
    a.target_lock.revision = None;
    let mut caps = native();
    caps.target_version.kind = a.target_lock.version_kind;
    caps.has_receipt = false;
    let mut rig = Rig::new(mount, a.clone(), caps);
    assert_eq!(
        rig.start(&mut host, Proof::TargetAccepted),
        Ok(OutcomeUnknown)
    );
    drop(host);
    let mut host = service(&dir);
    rig.adapter = mount(rig.control.clone());
    let repeated = host.prepare(&rig.adapter, &a).unwrap();
    assert_eq!(host.deliver(&mut rig.adapter, repeated), Ok(OutcomeUnknown));
    assert_eq!(
        rig.observe(&mut host, &a, Proof::UserConfirmed),
        OutcomeUnknown
    );
    assert_eq!(host.confirm_completion(&a), Err(Revoked));
    host.authority = Box::new(Authority {
        artifact: None,
        confirmed: Some(a.clone()),
    });
    assert_eq!(host.confirm_completion(&a), Ok(Completed));
    rig.audit(1, 1, 0);
}
