//! Concrete external `DeliveryAdapter` implementations and canonical target
//! binding helpers built strictly on `delivery_contract` invariants.
//!
//! Only native adapters hold payloads, transport handles, and authority.
//! Nothing in this module silently falls back to a sibling window or upgrades
//! a focus-only handoff into an authoritative receipt or task completion.
use super::{
    Action, ActionKind, Capabilities, DeliveryAdapter, DeliveryError, Evidence, Inspection, Proof,
    Receipt, TargetLock, VersionKind,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use uuid::Uuid;

/// Closed identifier for supported external desktop/CLI agent clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAppId {
    Codex,
    ClaudeCode,
    GeminiCli,
    OpenCode,
    CustomDesktop,
}

/// Canonical binding tying a delivery target to one project/workspace, one
/// external client app, one live window instance, and one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalTarget {
    pub project_id: Uuid,
    pub workspace_id: Uuid,
    pub app_id: ExternalAppId,
    pub instance_id: Uuid,
    pub session_id: Uuid,
    pub target_lock: TargetLock,
}

impl ExternalTarget {
    pub fn validate(&self) -> Result<(), DeliveryError> {
        if self.project_id.is_nil()
            || self.workspace_id.is_nil()
            || self.instance_id.is_nil()
            || self.session_id.is_nil()
            || self.target_lock.instance_id.is_nil()
        {
            return Err(DeliveryError::Conflict);
        }
        if self.target_lock.instance_id != self.instance_id {
            return Err(DeliveryError::Conflict);
        }
        semver::Version::parse(&self.target_lock.adapter_version)
            .map_err(|_| DeliveryError::Unsupported)?;
        if (self.target_lock.version_kind == VersionKind::None)
            != self.target_lock.revision.is_none()
        {
            return Err(DeliveryError::Unsupported);
        }
        Ok(())
    }

    /// Strict identity match across project, workspace, app, window instance,
    /// and session. Never falls back to another instance of the same app.
    pub fn matches_identity(&self, other: &Self) -> bool {
        self.project_id == other.project_id
            && self.workspace_id == other.workspace_id
            && self.app_id == other.app_id
            && self.instance_id == other.instance_id
            && self.session_id == other.session_id
    }

    pub fn matches_action(&self, action: &Action) -> bool {
        self.project_id == action.project_id && self.target_lock == action.target_lock
    }
}

/// Read-only live observation returned by an external transport probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetObservation {
    pub binding: ExternalTarget,
    pub current: Action,
    pub capabilities: Capabilities,
}

/// Native-only opaque payload. Deliberately lacks `Serialize` and
/// `Deserialize` so untrusted boundaries never construct or inspect bodies.
#[derive(Clone)]
pub struct ExternalPayload(Arc<[u8]>);

impl ExternalPayload {
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Closed set of safe user-facing recovery / navigation actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusFallbackAction {
    FocusWindow,
    CopyToClipboard,
    ReselectTarget,
    ReconnectReadback,
    ConfirmManually,
}

/// Honest 5-state projection separating dispatch, configuration confirmation,
/// focus-only handoffs, uncertain/failed outcomes, and verified completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalReceiptStatus {
    /// Target accepted a task via a readback-capable adapter (`Receipt::Delivered`).
    Dispatched,
    /// Configuration write or load confirmed via readback (`Receipt::Saved` / `Receipt::Adopted`).
    Confirmed,
    /// Target only supports window focus / unreceipted handoff (`has_receipt == false`).
    FocusOnly,
    /// Outcome is ambiguous (e.g. lost receipt) or definitively rejected.
    UncertainOrFailed,
    /// Verified terminal artifact or explicit user confirmation (`Receipt::Completed`).
    Completed,
}

/// Closed summary derived from an authoritative `Receipt` and target capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalReceiptSummary {
    pub status: ExternalReceiptStatus,
    pub raw_receipt: Receipt,
    pub requires_reselect: bool,
    pub can_retry_readback: bool,
    pub available_actions: &'static [FocusFallbackAction],
}

/// Recovery hint for pre-dispatch or lookup errors (e.g. closed/rebound window).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetRecoveryHint {
    pub error: DeliveryError,
    pub requires_reselect: bool,
    pub available_actions: &'static [FocusFallbackAction],
}

const NO_ACTIONS: &[FocusFallbackAction] = &[];
const RESELECT_ONLY: &[FocusFallbackAction] = &[FocusFallbackAction::ReselectTarget];
const RECONNECT_OR_RESELECT: &[FocusFallbackAction] = &[
    FocusFallbackAction::ReconnectReadback,
    FocusFallbackAction::ReselectTarget,
];
const DISPATCHED_ACTIONS: &[FocusFallbackAction] = &[
    FocusFallbackAction::ReconnectReadback,
    FocusFallbackAction::ConfirmManually,
];
const UNCERTAIN_READBACK_ACTIONS: &[FocusFallbackAction] = &[
    FocusFallbackAction::ReconnectReadback,
    FocusFallbackAction::ReselectTarget,
    FocusFallbackAction::ConfirmManually,
];
const LOCATE_ONLY_ACTIONS: &[FocusFallbackAction] = &[
    FocusFallbackAction::FocusWindow,
    FocusFallbackAction::CopyToClipboard,
    FocusFallbackAction::ReselectTarget,
];
const FOCUS_DISPATCH_ACTIONS: &[FocusFallbackAction] = &[
    FocusFallbackAction::FocusWindow,
    FocusFallbackAction::ReselectTarget,
    FocusFallbackAction::ConfirmManually,
];

/// Classifies an authoritative `Receipt` into the honest 5-state summary.
pub fn classify_receipt(
    receipt: Receipt,
    capabilities: &Capabilities,
    action_kind: ActionKind,
) -> ExternalReceiptSummary {
    match (receipt, capabilities.has_receipt, action_kind) {
        (Receipt::Completed, _, _) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::Completed,
            raw_receipt: receipt,
            requires_reselect: false,
            can_retry_readback: false,
            available_actions: NO_ACTIONS,
        },
        (Receipt::Failed, _, _) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::UncertainOrFailed,
            raw_receipt: receipt,
            requires_reselect: true,
            can_retry_readback: false,
            available_actions: RESELECT_ONLY,
        },
        (Receipt::Saved, has_receipt, ActionKind::Configuration) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::Confirmed,
            raw_receipt: receipt,
            requires_reselect: false,
            can_retry_readback: has_receipt,
            available_actions: if has_receipt {
                RECONNECT_OR_RESELECT
            } else {
                NO_ACTIONS
            },
        },
        (Receipt::Adopted, _, ActionKind::Configuration) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::Confirmed,
            raw_receipt: receipt,
            requires_reselect: false,
            can_retry_readback: false,
            available_actions: NO_ACTIONS,
        },
        (Receipt::Delivered, true, _) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::Dispatched,
            raw_receipt: receipt,
            requires_reselect: false,
            can_retry_readback: true,
            available_actions: DISPATCHED_ACTIONS,
        },
        (_, false, _) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::FocusOnly,
            raw_receipt: receipt,
            requires_reselect: false,
            can_retry_readback: false,
            available_actions: if capabilities.can_send {
                FOCUS_DISPATCH_ACTIONS
            } else {
                LOCATE_ONLY_ACTIONS
            },
        },
        (Receipt::OutcomeUnknown, true, _) => ExternalReceiptSummary {
            status: ExternalReceiptStatus::UncertainOrFailed,
            raw_receipt: receipt,
            requires_reselect: true,
            can_retry_readback: true,
            available_actions: UNCERTAIN_READBACK_ACTIONS,
        },
        // Fail closed for mismatched receipt/kind combinations.
        _ => ExternalReceiptSummary {
            status: ExternalReceiptStatus::UncertainOrFailed,
            raw_receipt: receipt,
            requires_reselect: true,
            can_retry_readback: capabilities.has_receipt,
            available_actions: if capabilities.has_receipt {
                RECONNECT_OR_RESELECT
            } else {
                RESELECT_ONLY
            },
        },
    }
}

/// Maps a `DeliveryError` into honest recovery actions for the caller.
pub fn classify_delivery_error(error: DeliveryError) -> TargetRecoveryHint {
    match error {
        DeliveryError::Conflict | DeliveryError::Revoked => TargetRecoveryHint {
            error,
            requires_reselect: true,
            available_actions: RESELECT_ONLY,
        },
        DeliveryError::Unavailable => TargetRecoveryHint {
            error,
            requires_reselect: true,
            available_actions: RECONNECT_OR_RESELECT,
        },
        DeliveryError::Unsupported => TargetRecoveryHint {
            error,
            requires_reselect: false,
            available_actions: LOCATE_ONLY_ACTIONS,
        },
        DeliveryError::NotFound => TargetRecoveryHint {
            error,
            requires_reselect: false,
            available_actions: RESELECT_ONLY,
        },
    }
}

fn sanitize_proof(proof: Proof) -> Proof {
    // An adapter can never attest explicit user confirmation on its own.
    match proof {
        Proof::UserConfirmed => Proof::Unknown,
        other => other,
    }
}

/// Driver boundary for external clients capable of atomic target-checked
/// dispatch and independent authoritative receipt readback.
pub trait ReadbackTransport: Clone + Send + 'static {
    /// Read-only live probe. Never dispatches, focuses, or creates side effects.
    fn probe(&self, target: &ExternalTarget) -> Result<TargetObservation, DeliveryError>;
    /// Atomically re-check `target`, grant, and `deadline` at the mutation
    /// boundary. Return `Proof::Unknown` for any post-dispatch ambiguity.
    fn dispatch_atomic(
        &mut self,
        target: &ExternalTarget,
        action: &Action,
        payload: Option<&ExternalPayload>,
        deadline: Instant,
    ) -> Evidence;
    /// Read-only receipt lookup keyed strictly by the original `action`. Must
    /// not require the live window to remain open or focused.
    fn read_receipt(&self, target: &ExternalTarget, action: &Action) -> Option<Evidence>;
}

/// Concrete readback-capable external `DeliveryAdapter`.
///
/// Binds strictly to a canonical `ExternalTarget`, never falls back to a
/// sibling window on close/rebind, never retries blindly on lost ACK, and
/// supports payload-less reconnect handles for authoritative readback.
#[derive(Clone)]
pub struct ReadbackExternalAdapter<T: ReadbackTransport> {
    binding: ExternalTarget,
    transport: T,
    payload: Option<ExternalPayload>,
}

impl<T: ReadbackTransport> ReadbackExternalAdapter<T> {
    pub fn new(
        binding: ExternalTarget,
        transport: T,
        payload: Option<ExternalPayload>,
    ) -> Result<Self, DeliveryError> {
        binding.validate()?;
        Ok(Self {
            binding,
            transport,
            payload,
        })
    }

    /// Creates a payload-less handle for authoritative readback after
    /// reconnect. It cannot carry or resend a request body.
    pub fn reconnect(binding: ExternalTarget, transport: T) -> Result<Self, DeliveryError> {
        Self::new(binding, transport, None)
    }

    pub fn target(&self) -> &ExternalTarget {
        &self.binding
    }
}

impl<T: ReadbackTransport> DeliveryAdapter for ReadbackExternalAdapter<T> {
    fn inspect(&self, _action: &Action) -> Result<Inspection, DeliveryError> {
        self.binding.validate()?;
        let observed = self.transport.probe(&self.binding)?;
        if !observed.binding.matches_identity(&self.binding) {
            return Err(DeliveryError::Conflict);
        }
        Ok(Inspection {
            current: observed.current,
            capabilities: observed.capabilities,
        })
    }

    fn prepare(&self, action: &Action) -> Result<(), DeliveryError> {
        self.binding.validate()?;
        if !self.binding.matches_action(action) {
            return Err(DeliveryError::Conflict);
        }
        let observed = self.transport.probe(&self.binding)?;
        if !observed.binding.matches_identity(&self.binding) {
            return Err(DeliveryError::Conflict);
        }
        if observed.current.grant_digest != action.grant_digest || action.grant_digest == [0; 32] {
            return Err(DeliveryError::Revoked);
        }
        if observed.current != *action {
            return Err(DeliveryError::Conflict);
        }
        Ok(())
    }

    fn deliver(&mut self, action: &Action, deadline: Instant) -> Evidence {
        let unknown = Evidence {
            action: action.clone(),
            proof: Proof::Unknown,
        };
        if Instant::now() >= deadline
            || self.binding.validate().is_err()
            || !self.binding.matches_action(action)
            || action.grant_digest == [0; 32]
        {
            return unknown;
        }
        let evidence =
            self.transport
                .dispatch_atomic(&self.binding, action, self.payload.as_ref(), deadline);
        if evidence.action != *action {
            return unknown;
        }
        Evidence {
            action: action.clone(),
            proof: sanitize_proof(evidence.proof),
        }
    }

    fn query_receipt(&self, action: &Action) -> Option<Evidence> {
        let evidence = self.transport.read_receipt(&self.binding, action)?;
        if evidence.action != *action || evidence.proof == Proof::UserConfirmed {
            return None;
        }
        Some(evidence)
    }
}

/// Outcome of locating/focusing an external window without dispatching work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusOutcome {
    Focused,
    TargetUnavailable,
    BindingConflict,
}

/// Outcome reported by a focus-only transport after a best-effort handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusDispatchResult {
    Accepted,
    Rejected,
    Ambiguous,
    Unsupported,
}

/// Driver boundary for external clients that only support window focus (and
/// optional unreceipted handoff) with zero authoritative readback channel.
pub trait FocusTransport: Clone + Send + 'static {
    /// Read-only live probe. Never focuses or dispatches.
    fn probe(&self, target: &ExternalTarget) -> Result<TargetObservation, DeliveryError>;
    /// Explicit navigation action to focus only the bound window.
    fn focus_window(&self, target: &ExternalTarget) -> FocusOutcome;
    /// Single best-effort dispatch after atomically verifying focus and target.
    fn focus_and_dispatch(
        &mut self,
        target: &ExternalTarget,
        action: &Action,
        payload: Option<&ExternalPayload>,
        deadline: Instant,
    ) -> FocusDispatchResult;
}

/// Concrete focus-only external `DeliveryAdapter`.
///
/// Always reports `has_receipt = false` and `supports_dedup = false`, never
/// fabricates a receipt in `query_receipt`, and exposes understandable
/// fallback actions for both locate-only and unreceipted-dispatch targets.
#[derive(Clone)]
pub struct FocusOnlyExternalAdapter<T: FocusTransport> {
    binding: ExternalTarget,
    transport: T,
    payload: Option<ExternalPayload>,
}

impl<T: FocusTransport> FocusOnlyExternalAdapter<T> {
    pub fn new(
        binding: ExternalTarget,
        transport: T,
        payload: Option<ExternalPayload>,
    ) -> Result<Self, DeliveryError> {
        binding.validate()?;
        Ok(Self {
            binding,
            transport,
            payload,
        })
    }

    pub fn target(&self) -> &ExternalTarget {
        &self.binding
    }

    pub fn focus_window(&self) -> FocusOutcome {
        if self.binding.validate().is_err() {
            return FocusOutcome::BindingConflict;
        }
        self.transport.focus_window(&self.binding)
    }

    pub fn available_actions(can_send: bool) -> &'static [FocusFallbackAction] {
        if can_send {
            FOCUS_DISPATCH_ACTIONS
        } else {
            LOCATE_ONLY_ACTIONS
        }
    }
}

impl<T: FocusTransport> DeliveryAdapter for FocusOnlyExternalAdapter<T> {
    fn inspect(&self, _action: &Action) -> Result<Inspection, DeliveryError> {
        self.binding.validate()?;
        let observed = self.transport.probe(&self.binding)?;
        if !observed.binding.matches_identity(&self.binding) {
            return Err(DeliveryError::Conflict);
        }
        // Focus-only adapters must never claim authoritative receipt or dedup.
        let capabilities = Capabilities {
            has_receipt: false,
            supports_dedup: false,
            ..observed.capabilities
        };
        Ok(Inspection {
            current: observed.current,
            capabilities,
        })
    }

    fn prepare(&self, action: &Action) -> Result<(), DeliveryError> {
        self.binding.validate()?;
        if !self.binding.matches_action(action) {
            return Err(DeliveryError::Conflict);
        }
        let observed = self.transport.probe(&self.binding)?;
        if !observed.binding.matches_identity(&self.binding) {
            return Err(DeliveryError::Conflict);
        }
        if observed.current.grant_digest != action.grant_digest || action.grant_digest == [0; 32] {
            return Err(DeliveryError::Revoked);
        }
        if observed.current != *action {
            return Err(DeliveryError::Conflict);
        }
        Ok(())
    }

    fn deliver(&mut self, action: &Action, deadline: Instant) -> Evidence {
        let unknown = Evidence {
            action: action.clone(),
            proof: Proof::Unknown,
        };
        if Instant::now() >= deadline
            || self.binding.validate().is_err()
            || !self.binding.matches_action(action)
            || action.grant_digest == [0; 32]
        {
            return unknown;
        }
        let proof = match self.transport.focus_and_dispatch(
            &self.binding,
            action,
            self.payload.as_ref(),
            deadline,
        ) {
            // Without `has_receipt`, DeliveryService records OutcomeUnknown
            // (never Completed or falsely Confirmed).
            FocusDispatchResult::Accepted => Proof::TargetAccepted,
            FocusDispatchResult::Rejected => Proof::Rejected,
            FocusDispatchResult::Ambiguous | FocusDispatchResult::Unsupported => Proof::Unknown,
        };
        Evidence {
            action: action.clone(),
            proof,
        }
    }

    fn query_receipt(&self, _action: &Action) -> Option<Evidence> {
        None
    }
}

/// Per-window counters exposed by `ExternalWindowBroker` for auditability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowStats {
    pub dispatches: usize,
    pub focus_calls: usize,
    pub receipt_reads: usize,
}

struct WindowEntry {
    binding: ExternalTarget,
    current_action: Action,
    capabilities: Capabilities,
    online: bool,
    stats: WindowStats,
}

#[derive(Default)]
struct BrokerState {
    windows: BTreeMap<Uuid, WindowEntry>,
    receipts: BTreeMap<Uuid, Evidence>,
}

/// Thread-safe in-process registry coordinating multiple external windows of
/// the same app. Strictly keyed by `instance_id` + full `ExternalTarget`
/// identity; closing or rebinding window A never routes to window B.
/// Authoritative receipts are stored separately from live windows so readback
/// succeeds after a window closes or focus moves.
#[derive(Clone, Default)]
pub struct ExternalWindowBroker(Arc<Mutex<BrokerState>>);

impl ExternalWindowBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        binding: ExternalTarget,
        current_action: Action,
        capabilities: Capabilities,
    ) -> Result<(), DeliveryError> {
        binding.validate()?;
        let mut state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        state.windows.insert(
            binding.instance_id,
            WindowEntry {
                binding,
                current_action,
                capabilities,
                online: true,
                stats: WindowStats::default(),
            },
        );
        Ok(())
    }

    pub fn set_online(&self, instance_id: Uuid, online: bool) -> Result<(), DeliveryError> {
        let mut state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        let entry = state
            .windows
            .get_mut(&instance_id)
            .ok_or(DeliveryError::NotFound)?;
        entry.online = online;
        Ok(())
    }

    pub fn close(&self, instance_id: Uuid) -> Result<(), DeliveryError> {
        self.set_online(instance_id, false)
    }

    pub fn rebind(
        &self,
        instance_id: Uuid,
        new_binding: ExternalTarget,
        new_action: Action,
    ) -> Result<(), DeliveryError> {
        new_binding.validate()?;
        if new_binding.instance_id != instance_id {
            return Err(DeliveryError::Conflict);
        }
        let mut state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        let entry = state
            .windows
            .get_mut(&instance_id)
            .ok_or(DeliveryError::NotFound)?;
        entry.binding = new_binding;
        entry.current_action = new_action;
        Ok(())
    }

    pub fn record_authoritative_receipt(
        &self,
        action: Action,
        proof: Proof,
    ) -> Result<(), DeliveryError> {
        let mut state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        state.receipts.insert(
            action.idempotency_key,
            Evidence {
                action,
                proof: sanitize_proof(proof),
            },
        );
        Ok(())
    }

    pub fn stats(&self, instance_id: Uuid) -> Option<WindowStats> {
        self.0
            .lock()
            .ok()?
            .windows
            .get(&instance_id)
            .map(|entry| entry.stats)
    }

    fn probe_locked(
        state: &BrokerState,
        target: &ExternalTarget,
    ) -> Result<TargetObservation, DeliveryError> {
        let entry = state
            .windows
            .get(&target.instance_id)
            .ok_or(DeliveryError::Unavailable)?;
        if !entry.online {
            return Err(DeliveryError::Unavailable);
        }
        if !entry.binding.matches_identity(target) {
            return Err(DeliveryError::Conflict);
        }
        Ok(TargetObservation {
            binding: entry.binding.clone(),
            current: entry.current_action.clone(),
            capabilities: entry.capabilities.clone(),
        })
    }
}

impl ReadbackTransport for ExternalWindowBroker {
    fn probe(&self, target: &ExternalTarget) -> Result<TargetObservation, DeliveryError> {
        let state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        Self::probe_locked(&state, target)
    }

    fn dispatch_atomic(
        &mut self,
        target: &ExternalTarget,
        action: &Action,
        _payload: Option<&ExternalPayload>,
        deadline: Instant,
    ) -> Evidence {
        let unknown = Evidence {
            action: action.clone(),
            proof: Proof::Unknown,
        };
        let Ok(mut state) = self.0.lock() else {
            return unknown;
        };
        let Some(entry) = state.windows.get_mut(&target.instance_id) else {
            return unknown;
        };
        if !entry.online
            || Instant::now() >= deadline
            || !entry.binding.matches_identity(target)
            || !entry.binding.matches_action(action)
            || entry.current_action != *action
            || !entry.capabilities.can_send
            || action.grant_digest == [0; 32]
        {
            return unknown;
        }
        entry.stats.dispatches += 1;
        let accepted = Evidence {
            action: action.clone(),
            proof: if entry.capabilities.has_receipt {
                Proof::TargetAccepted
            } else {
                Proof::Unknown
            },
        };
        if entry.capabilities.has_receipt {
            state.receipts.insert(
                action.idempotency_key,
                Evidence {
                    action: action.clone(),
                    proof: Proof::TargetAccepted,
                },
            );
        }
        accepted
    }

    fn read_receipt(&self, target: &ExternalTarget, action: &Action) -> Option<Evidence> {
        let mut state = self.0.lock().ok()?;
        if let Some(entry) = state.windows.get_mut(&target.instance_id) {
            entry.stats.receipt_reads += 1;
        }
        let stored = state.receipts.get(&action.idempotency_key)?;
        if stored.action != *action {
            return None;
        }
        Some(Evidence {
            action: stored.action.clone(),
            proof: sanitize_proof(stored.proof),
        })
    }
}

impl FocusTransport for ExternalWindowBroker {
    fn probe(&self, target: &ExternalTarget) -> Result<TargetObservation, DeliveryError> {
        let state = self.0.lock().map_err(|_| DeliveryError::Unavailable)?;
        Self::probe_locked(&state, target)
    }

    fn focus_window(&self, target: &ExternalTarget) -> FocusOutcome {
        let Ok(mut state) = self.0.lock() else {
            return FocusOutcome::TargetUnavailable;
        };
        let Some(entry) = state.windows.get_mut(&target.instance_id) else {
            return FocusOutcome::TargetUnavailable;
        };
        if !entry.online {
            return FocusOutcome::TargetUnavailable;
        }
        if !entry.binding.matches_identity(target) {
            return FocusOutcome::BindingConflict;
        }
        entry.stats.focus_calls += 1;
        FocusOutcome::Focused
    }

    fn focus_and_dispatch(
        &mut self,
        target: &ExternalTarget,
        action: &Action,
        _payload: Option<&ExternalPayload>,
        deadline: Instant,
    ) -> FocusDispatchResult {
        let Ok(mut state) = self.0.lock() else {
            return FocusDispatchResult::Ambiguous;
        };
        let Some(entry) = state.windows.get_mut(&target.instance_id) else {
            return FocusDispatchResult::Rejected;
        };
        if !entry.online {
            return FocusDispatchResult::Rejected;
        }
        if !entry.binding.matches_identity(target)
            || !entry.binding.matches_action(action)
            || entry.current_action != *action
            || action.grant_digest == [0; 32]
        {
            return FocusDispatchResult::Rejected;
        }
        if !entry.capabilities.can_send {
            return FocusDispatchResult::Unsupported;
        }
        if Instant::now() >= deadline {
            return FocusDispatchResult::Ambiguous;
        }
        entry.stats.focus_calls += 1;
        entry.stats.dispatches += 1;
        FocusDispatchResult::Accepted
    }
}
