mod adapter;
mod codex_review;
mod domain;
mod merge;
mod projection;
mod sanitize;
mod workbuddy_merge;
pub(crate) use sanitize::{is_safe_opaque_id, sanitize_display_name};
mod service;
pub(crate) use service::{approval_for, palette, HEADER_CONTRACT};

#[allow(unused_imports)]
pub use domain::{
    ApplyChangePlanOutcome, CancelChangeJobOutcome, ChangeAdapterDescriptor,
    ChangeAdapterErrorCode, ChangeApplyOutcomeKind, ChangeCancelCode, ChangeCancelMode,
    ChangeCompensationMode, ChangeFaultPoint, ChangeIdempotencyScope, ChangeJobEvent,
    ChangeJobEventHint, ChangeJobSnapshot, ChangeJobStatus, ChangeJobStep, ChangeManualActionCode,
    ChangeOperation, ChangePartialResult, ChangePlan, ChangePlanErrorCode, ChangePlanRisk,
    ChangePlanStatus, ChangeResourceKind, ChangeResourceResult, ChangeResourceStatus,
    ChangeResultCode, ChangeStepKind, ChangeStepStatus, RecoveryState, RestartRequirement,
    SecretCapabilityResult, UsageEvidence,
};
pub use domain::{ChangeReceipt, ChangeReceiptPage, ChangeReceiptQuery};
pub(crate) use service::write_workbuddy_save_locked;
pub use service::ChangePlanService;

pub(crate) use adapter::descriptor_for_operation;
#[allow(unused_imports)]
pub(crate) use domain::{
    enum_json, StoredChangePlan, WriterReceipt, CHANGE_PLAN_CONTRACT_VERSION,
    CHANGE_PLAN_TTL_SECONDS,
};
