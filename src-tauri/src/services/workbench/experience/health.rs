//! Pure M01 delivery-health attribution for FY-11 Codex experience rules.
//! Evaluates closed local observations without I/O, timers, network, or UI.

use std::fmt;

/// Closed attribution result for M01 experience delivery and recovery checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeliveryHealth {
    /// Authorized, online, managed config loaded, and first draft verified to follow.
    Healthy,
    /// Previously faulted path verified healthy again via readback or full compliance.
    Recovered,
    /// No applicable adopted rule for this turn (unmatched task, turn exception, or out of budget).
    NoMatch,
    /// Feature disabled, license expired, permission denied/revoked, or scope identity mismatch.
    Unauthorized,
    /// Target client is closed, disconnected, or unreachable.
    TargetOffline,
    /// Applicable rule was not delivered (pending reload, missing managed config, or dropped turn).
    Undelivered,
    /// Rule delivery was confirmed, but the first draft did not follow it (not a connection fault).
    DeliveredUnfollowed,
    /// External manual edit or non-managed override detected; user changes must be preserved.
    ManualOverride,
    /// Missing verifiable proof of auth, config, connection, delivery, or first-draft compliance.
    InsufficientEvidence,
}

impl DeliveryHealth {
    /// Stable `snake_case` identifier for parent-module persistence, ports, and notice routing.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Recovered => "recovered",
            Self::NoMatch => "no_match",
            Self::Unauthorized => "unauthorized",
            Self::TargetOffline => "target_offline",
            Self::Undelivered => "undelivered",
            Self::DeliveredUnfollowed => "delivered_unfollowed",
            Self::ManualOverride => "manual_override",
            Self::InsufficientEvidence => "insufficient_evidence",
        }
    }

    /// Parses a persisted `snake_case` identifier back into the closed enum.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "healthy" => Some(Self::Healthy),
            "recovered" => Some(Self::Recovered),
            "no_match" => Some(Self::NoMatch),
            "unauthorized" => Some(Self::Unauthorized),
            "target_offline" => Some(Self::TargetOffline),
            "undelivered" => Some(Self::Undelivered),
            "delivered_unfollowed" => Some(Self::DeliveredUnfollowed),
            "manual_override" => Some(Self::ManualOverride),
            "insufficient_evidence" => Some(Self::InsufficientEvidence),
            _ => None,
        }
    }

    /// True only for proven delivery/configuration/connection faults eligible for M01 fault notice.
    /// Single-draft misses (`DeliveredUnfollowed`) and missing proof (`InsufficientEvidence`) are excluded.
    pub const fn is_proven_fault(self) -> bool {
        matches!(
            self,
            Self::Unauthorized | Self::TargetOffline | Self::Undelivered | Self::ManualOverride
        )
    }

    /// Deduplicates fault reminders so the same unresolved fault does not re-alert repeatedly.
    pub const fn should_alert_fault(self, active_alerted_fault: Option<Self>) -> bool {
        if !self.is_proven_fault() {
            return false;
        }
        match active_alerted_fault {
            Some(previous) => !matches!(
                (self, previous),
                (Self::Unauthorized, Self::Unauthorized)
                    | (Self::TargetOffline, Self::TargetOffline)
                    | (Self::Undelivered, Self::Undelivered)
                    | (Self::ManualOverride, Self::ManualOverride)
            ),
            None => true,
        }
    }

    /// True once recovery or normal health is verified so prior fault reminders stop.
    pub const fn stops_fault_alert(self) -> bool {
        matches!(self, Self::Healthy | Self::Recovered)
    }
}

impl fmt::Display for DeliveryHealth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Feature enablement, grant validity, and verified user/account/project scope status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthState {
    Authorized,
    Unauthorized,
    Unknown,
}

/// Current project's FyAgent-managed configuration readback state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigState {
    /// Managed configuration matches expected state and is loaded by the target.
    Loaded,
    /// Managed configuration is intact on disk, but the target has not reloaded it yet.
    PendingReload,
    /// Verified FyAgent-managed entry was removed without external user edits.
    MissingManaged,
    /// User or external tool manually modified or overrode the configuration.
    ManualOverride,
    /// Configuration could not be verified or ownership baseline is unknown.
    Unknown,
}

/// Target client connectivity and workspace reachability for the current project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetState {
    Online,
    Offline,
    Unknown,
}

/// Independent verification of whether the first draft actually followed the delivered rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FirstDraftState {
    /// First draft was checked and satisfied the delivered requirement.
    Followed,
    /// First draft was checked and missed the delivered requirement.
    Unfollowed,
    /// Delivery alone does not prove first-draft compliance; draft outcome is unverified.
    Unverified,
}

/// Turn-level rule matching, delivery receipt, and first-draft compliance observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExchangeState {
    /// Read-only desktop recheck or post-restore readback with no active prompt submission.
    ConfigReadback,
    /// Turn has no applicable rule (non-matching request, turn exception, or budget exclusion).
    NoMatch,
    /// Applicable rule existed for this turn and was provably not delivered.
    Undelivered,
    /// Applicable rule existed, but whether it reached the target could not be confirmed.
    DeliveryUnknown,
    /// Applicable rule was provably delivered; first-draft compliance is tracked separately.
    Delivered(FirstDraftState),
}

/// Closed input snapshot for a single M01 health attribution check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Observation {
    pub auth: AuthState,
    pub config: ConfigState,
    pub target: TargetState,
    pub exchange: ExchangeState,
    pub prior_fault: bool,
}

impl Observation {
    /// M01.2 guard: allows one-click managed restore only when ownership, auth, and target are
    /// verified and no external manual edit occurred.
    pub const fn can_restore_managed(self) -> bool {
        matches!(self.auth, AuthState::Authorized)
            && matches!(self.target, TargetState::Online)
            && matches!(self.config, ConfigState::MissingManaged)
    }

    /// True only when an applicable rule was both delivered and verified in the first draft.
    pub const fn first_draft_followed(self) -> bool {
        matches!(self.auth, AuthState::Authorized)
            && matches!(self.config, ConfigState::Loaded)
            && matches!(self.target, TargetState::Online)
            && matches!(
                self.exchange,
                ExchangeState::Delivered(FirstDraftState::Followed)
            )
    }
}

/// Evaluates M01 delivery health in strict causal order:
/// 1. Feature enablement, license, and scope authorization;
/// 2. External manual override, target offline state, and managed config load/presence;
/// 3. Turn applicability, verifiable delivery receipt, and independent first-draft compliance.
///
/// Delivery receipt alone never counts as first-draft compliance (`Delivered(Unverified)` yields
/// `InsufficientEvidence`, and `Delivered(Unfollowed)` yields `DeliveredUnfollowed`).
pub const fn assess(observation: Observation) -> DeliveryHealth {
    match observation.auth {
        AuthState::Unauthorized => return DeliveryHealth::Unauthorized,
        AuthState::Unknown => return DeliveryHealth::InsufficientEvidence,
        AuthState::Authorized => {}
    }

    match observation.config {
        ConfigState::ManualOverride => return DeliveryHealth::ManualOverride,
        ConfigState::Loaded
        | ConfigState::PendingReload
        | ConfigState::MissingManaged
        | ConfigState::Unknown => {}
    }

    match observation.target {
        TargetState::Offline => return DeliveryHealth::TargetOffline,
        TargetState::Online | TargetState::Unknown => {}
    }

    match observation.config {
        ConfigState::PendingReload | ConfigState::MissingManaged => {
            return DeliveryHealth::Undelivered;
        }
        ConfigState::Unknown => return DeliveryHealth::InsufficientEvidence,
        ConfigState::ManualOverride => return DeliveryHealth::ManualOverride,
        ConfigState::Loaded => {}
    }

    if matches!(observation.target, TargetState::Unknown) {
        return DeliveryHealth::InsufficientEvidence;
    }

    match observation.exchange {
        ExchangeState::NoMatch => DeliveryHealth::NoMatch,
        ExchangeState::Undelivered => DeliveryHealth::Undelivered,
        ExchangeState::DeliveryUnknown => DeliveryHealth::InsufficientEvidence,
        ExchangeState::Delivered(FirstDraftState::Unfollowed) => {
            DeliveryHealth::DeliveredUnfollowed
        }
        ExchangeState::Delivered(FirstDraftState::Unverified) => {
            DeliveryHealth::InsufficientEvidence
        }
        ExchangeState::Delivered(FirstDraftState::Followed) | ExchangeState::ConfigReadback => {
            if observation.prior_fault {
                DeliveryHealth::Recovered
            } else {
                DeliveryHealth::Healthy
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn healthy_base() -> Observation {
        Observation {
            auth: AuthState::Authorized,
            config: ConfigState::Loaded,
            target: TargetState::Online,
            exchange: ExchangeState::Delivered(FirstDraftState::Followed),
            prior_fault: false,
        }
    }

    #[test]
    fn stable_snake_case_ids_roundtrip_and_classify_faults() {
        let all = [
            (DeliveryHealth::Healthy, "healthy", false, true),
            (DeliveryHealth::Recovered, "recovered", false, true),
            (DeliveryHealth::NoMatch, "no_match", false, false),
            (DeliveryHealth::Unauthorized, "unauthorized", true, false),
            (DeliveryHealth::TargetOffline, "target_offline", true, false),
            (DeliveryHealth::Undelivered, "undelivered", true, false),
            (
                DeliveryHealth::DeliveredUnfollowed,
                "delivered_unfollowed",
                false,
                false,
            ),
            (
                DeliveryHealth::ManualOverride,
                "manual_override",
                true,
                false,
            ),
            (
                DeliveryHealth::InsufficientEvidence,
                "insufficient_evidence",
                false,
                false,
            ),
        ];

        for (idx, &(state, expected_id, expected_fault, expected_stops)) in all.iter().enumerate() {
            assert_eq!(state.as_str(), expected_id);
            assert_eq!(state.to_string(), expected_id);
            assert_eq!(DeliveryHealth::from_id(expected_id), Some(state));
            assert_eq!(state.is_proven_fault(), expected_fault);
            assert_eq!(state.stops_fault_alert(), expected_stops);
            assert!(
                expected_id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_')
                    && !expected_id.starts_with('_')
                    && !expected_id.ends_with('_')
                    && !expected_id.contains("__")
            );
            for &(other, other_id, _, _) in &all[..idx] {
                assert_ne!(state, other);
                assert_ne!(expected_id, other_id);
            }
        }
        assert_eq!(DeliveryHealth::from_id(""), None);
        assert_eq!(DeliveryHealth::from_id("unknown"), None);
    }

    #[test]
    fn delivery_alone_is_never_treated_as_first_draft_compliance() {
        let delivered_unverified = Observation {
            exchange: ExchangeState::Delivered(FirstDraftState::Unverified),
            ..healthy_base()
        };
        assert_eq!(
            assess(delivered_unverified),
            DeliveryHealth::InsufficientEvidence
        );
        assert!(!assess(delivered_unverified).is_proven_fault());
        assert!(!delivered_unverified.first_draft_followed());

        let delivered_unverified_after_fault = Observation {
            prior_fault: true,
            ..delivered_unverified
        };
        assert_eq!(
            assess(delivered_unverified_after_fault),
            DeliveryHealth::InsufficientEvidence
        );
        assert!(!assess(delivered_unverified_after_fault).stops_fault_alert());

        let delivered_unfollowed = Observation {
            exchange: ExchangeState::Delivered(FirstDraftState::Unfollowed),
            ..healthy_base()
        };
        assert_eq!(
            assess(delivered_unfollowed),
            DeliveryHealth::DeliveredUnfollowed
        );
        assert!(!assess(delivered_unfollowed).is_proven_fault());
        assert!(!delivered_unfollowed.first_draft_followed());

        let delivered_followed = healthy_base();
        assert_eq!(assess(delivered_followed), DeliveryHealth::Healthy);
        assert!(delivered_followed.first_draft_followed());

        let readback_only = Observation {
            exchange: ExchangeState::ConfigReadback,
            ..healthy_base()
        };
        assert_eq!(assess(readback_only), DeliveryHealth::Healthy);
        assert!(!readback_only.first_draft_followed());
    }

    #[test]
    fn covers_all_closed_attribution_outcomes_and_causal_precedence() {
        // 1. Unauthorized precedes offline / manual override / turn outcome.
        let unauthorized = Observation {
            auth: AuthState::Unauthorized,
            config: ConfigState::ManualOverride,
            target: TargetState::Offline,
            ..healthy_base()
        };
        assert_eq!(assess(unauthorized), DeliveryHealth::Unauthorized);

        // 2. Missing auth proof fails closed into InsufficientEvidence.
        let unknown_auth = Observation {
            auth: AuthState::Unknown,
            config: ConfigState::MissingManaged,
            ..healthy_base()
        };
        assert_eq!(assess(unknown_auth), DeliveryHealth::InsufficientEvidence);

        // 3. Manual override is preserved and reported before target offline.
        let manual_override = Observation {
            config: ConfigState::ManualOverride,
            target: TargetState::Offline,
            ..healthy_base()
        };
        assert_eq!(assess(manual_override), DeliveryHealth::ManualOverride);

        // 4. Target offline.
        let offline = Observation {
            target: TargetState::Offline,
            config: ConfigState::PendingReload,
            ..healthy_base()
        };
        assert_eq!(assess(offline), DeliveryHealth::TargetOffline);

        // 5. Undelivered: pending reload, missing managed config, or turn undelivered.
        let pending_reload = Observation {
            config: ConfigState::PendingReload,
            exchange: ExchangeState::ConfigReadback,
            ..healthy_base()
        };
        assert_eq!(assess(pending_reload), DeliveryHealth::Undelivered);

        let missing_managed = Observation {
            config: ConfigState::MissingManaged,
            exchange: ExchangeState::ConfigReadback,
            ..healthy_base()
        };
        assert_eq!(assess(missing_managed), DeliveryHealth::Undelivered);

        let turn_undelivered = Observation {
            exchange: ExchangeState::Undelivered,
            ..healthy_base()
        };
        assert_eq!(assess(turn_undelivered), DeliveryHealth::Undelivered);

        // 6. Insufficient evidence when config, target, or delivery receipt is unknown.
        assert_eq!(
            assess(Observation {
                config: ConfigState::Unknown,
                ..healthy_base()
            }),
            DeliveryHealth::InsufficientEvidence
        );
        assert_eq!(
            assess(Observation {
                target: TargetState::Unknown,
                ..healthy_base()
            }),
            DeliveryHealth::InsufficientEvidence
        );
        assert_eq!(
            assess(Observation {
                exchange: ExchangeState::DeliveryUnknown,
                ..healthy_base()
            }),
            DeliveryHealth::InsufficientEvidence
        );

        // 7. No match when connection and config are healthy but turn has no applicable rule.
        let no_match = Observation {
            exchange: ExchangeState::NoMatch,
            ..healthy_base()
        };
        assert_eq!(assess(no_match), DeliveryHealth::NoMatch);
        assert!(!assess(no_match).is_proven_fault());
    }

    #[test]
    fn recovery_lifecycle_deduplicates_alerts_and_guards_managed_restore() {
        let lost = Observation {
            config: ConfigState::MissingManaged,
            exchange: ExchangeState::ConfigReadback,
            ..healthy_base()
        };
        assert!(lost.can_restore_managed());
        let fault = assess(lost);
        assert_eq!(fault, DeliveryHealth::Undelivered);
        assert!(fault.should_alert_fault(None));
        assert!(!fault.should_alert_fault(Some(DeliveryHealth::Undelivered)));
        assert!(fault.should_alert_fault(Some(DeliveryHealth::TargetOffline)));

        // Forbidden restore cases: manual override, auth change, unknown/offline target, pending reload.
        assert!(!Observation {
            config: ConfigState::ManualOverride,
            ..lost
        }
        .can_restore_managed());
        assert!(!Observation {
            auth: AuthState::Unauthorized,
            ..lost
        }
        .can_restore_managed());
        assert!(!Observation {
            auth: AuthState::Unknown,
            ..lost
        }
        .can_restore_managed());
        assert!(!Observation {
            target: TargetState::Unknown,
            ..lost
        }
        .can_restore_managed());
        assert!(!Observation {
            target: TargetState::Offline,
            ..lost
        }
        .can_restore_managed());
        assert!(!Observation {
            config: ConfigState::PendingReload,
            ..lost
        }
        .can_restore_managed());

        // Post-restore readback with prior_fault transitions to Recovered and stops alerting.
        let post_restore_readback = Observation {
            config: ConfigState::Loaded,
            exchange: ExchangeState::ConfigReadback,
            prior_fault: true,
            ..healthy_base()
        };
        let recovered = assess(post_restore_readback);
        assert_eq!(recovered, DeliveryHealth::Recovered);
        assert!(!recovered.is_proven_fault());
        assert!(!recovered.should_alert_fault(Some(fault)));
        assert!(recovered.stops_fault_alert());

        // Also recovers when a real turn completes with verified first-draft compliance.
        let recovered_via_turn = Observation {
            prior_fault: true,
            ..healthy_base()
        };
        assert_eq!(assess(recovered_via_turn), DeliveryHealth::Recovered);

        // Subsequent check without active fault settles to Healthy.
        let settled = Observation {
            prior_fault: false,
            ..post_restore_readback
        };
        assert_eq!(assess(settled), DeliveryHealth::Healthy);
    }
}
