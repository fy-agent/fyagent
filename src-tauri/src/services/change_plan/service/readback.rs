use super::*;

pub(super) fn set_resource(
    job: &mut ChangeJobSnapshot,
    kind: ChangeResourceKind,
    status: ChangeResourceStatus,
    code: &str,
) {
    if let Some(resource) = job.resources.iter_mut().find(|item| item.kind == kind) {
        resource.status = status;
        resource.code = code.to_string();
    }
}

fn definition_matches_after_first_secretref(
    stored: &StoredChangePlan,
    readback: &CodexSwitchInspection,
) -> bool {
    if readback.target_definition_digest == stored.target_definition_digest {
        return true;
    }
    // A first persist assigns credentialRef after preview. Compare the same
    // unbound definition the plan hashed; rotation of an existing binding
    // still mismatches because the stored digest includes that reference.
    let mut unbound = readback.target.clone();
    if let Some(settings) = unbound.settings_config.as_object_mut() {
        settings.remove("credentialRef");
    }
    provider_definition_digest(&unbound)
        .is_ok_and(|digest| digest == stored.target_definition_digest)
}

// Reconciliation does not run a writer. Its missing receipt cannot turn
// a successful or interrupted attempt into a confirmed failed write.
pub(super) fn recorded_writer_failure(job: &ChangeJobSnapshot) -> bool {
    job.steps.iter().any(|step| {
        step.kind == ChangeStepKind::ManagedWrite && step.status == ChangeStepStatus::Failed
    })
}

pub(super) fn classify_job(
    stored: &StoredChangePlan,
    job: &mut ChangeJobSnapshot,
    writer_result: Result<WriterReceipt, ()>,
    readback: Result<CodexSwitchInspection, ChangePlanErrorCode>,
    now: i64,
) {
    job.updated_at = now;
    let Ok(readback) = readback else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::ReadbackUnavailable;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.restart_requirement = RestartRequirement::Unknown;
        job.diagnostic_code = Some("readback_unavailable".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "readback_unavailable",
        );
        return;
    };

    let target_id = &stored.public.target_provider_id;
    let db_target = readback.db_current_provider_id.as_ref() == Some(target_id);
    let device_target = readback.device_current_provider_id.as_ref() == Some(target_id);
    let definition_target = definition_matches_after_first_secretref(stored, &readback);
    let live_target = readback.live_projection_available
        && readback.live_projection_digest == stored.target_projection_digest;
    let baseline_db = readback.db_current_provider_id == stored.public.db_baseline_provider_id;
    let baseline_device =
        readback.device_current_provider_id == stored.public.device_baseline_provider_id;
    let baseline_live = readback.live_projection_available
        && readback.live_projection_digest == stored.live_baseline_digest;

    set_resource(
        job,
        ChangeResourceKind::ProviderDbCurrent,
        if db_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if db_target {
            "target_current"
        } else {
            "target_not_current"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::DeviceCurrent,
        if device_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if device_target {
            "target_current"
        } else {
            "target_not_current"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::TargetDefinition,
        if definition_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if definition_target {
            "definition_matched"
        } else {
            "definition_drifted"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::CodexLiveProjection,
        if !readback.live_projection_available {
            ChangeResourceStatus::Unavailable
        } else if live_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if !readback.live_projection_available {
            "live_unavailable"
        } else if live_target {
            "live_matched"
        } else {
            "live_mismatched"
        },
    );

    if db_target && device_target && definition_target && live_target {
        match writer_result {
            Ok(receipt) => {
                job.live_config_changed = receipt.live_config_changed;
                job.restart_requirement = if job.live_config_changed {
                    RestartRequirement::Recommended
                } else {
                    RestartRequirement::NotRequired
                };
                job.status = ChangeJobStatus::Succeeded;
                job.result_code = if job.live_config_changed {
                    ChangeResultCode::AppliedRestartRecommended
                } else {
                    ChangeResultCode::Applied
                };
            }
            Err(()) => {
                job.live_config_changed = false;
                job.restart_requirement = RestartRequirement::Recommended;
                job.status = ChangeJobStatus::Warning;
                job.result_code = ChangeResultCode::WriterErrorTargetReached;
            }
        }
        job.recovery_state = RecoveryState::NotNeeded;
        job.diagnostic_code = Some("target_readback_matched".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "target_matched",
        );
    } else if recorded_writer_failure(job) && baseline_db && baseline_device && baseline_live && definition_target
        // Routing alone cannot establish that the reviewed file was restored.
        // Losing the process-local version also loses that proof.
        && readback.baseline_digest == stored.public.baseline_digest
    {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::WriterFailedBaselineRestored;
        job.restart_requirement = RestartRequirement::NotRequired;
        job.recovery_state = RecoveryState::Succeeded;
        job.diagnostic_code = Some("baseline_restored".to_string());
        if job
            .steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::ManagedWrite)
            .is_some_and(|step| step.status != ChangeStepStatus::Pending)
        {
            set_step(
                job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Compensated,
                "writer_owned_rollback_confirmed",
            );
        }
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "baseline_restored",
        );
    } else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = if readback.live_projection_available {
            ChangeResultCode::PostWriteMismatch
        } else {
            ChangeResultCode::ReadbackUnavailable
        };
        job.restart_requirement = RestartRequirement::Unknown;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.diagnostic_code = Some("recovery_required".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "state_mixed",
        );
    }
}

pub(super) fn classify_workbuddy_job(
    stored: &StoredChangePlan,
    job: &mut ChangeJobSnapshot,
    writer_result: Result<WriterReceipt, ()>,
    readback: Result<WorkBuddySaveInspection, ChangePlanErrorCode>,
    expected_config: Option<&str>,
    now: i64,
) {
    job.updated_at = now;
    let Ok(readback) = readback else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::ReadbackUnavailable;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.restart_requirement = RestartRequirement::Unknown;
        job.diagnostic_code = Some("readback_unavailable".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "readback_unavailable",
        );
        return;
    };

    let absent = workbuddy_file_digest(None);
    let original_existed = stored.target_definition_digest != absent;
    let config_at_baseline = readback.config_digest == stored.target_definition_digest;
    let config_matches = expected_config == Some(readback.config_digest.as_str());
    let backup_at_baseline = readback.backup_digest == stored.live_baseline_digest;
    let backup_is_old_config = readback.backup_digest == stored.target_definition_digest;
    let backup_ok = if original_existed {
        backup_is_old_config
    } else {
        backup_at_baseline
    };
    let target_reached = config_matches && backup_ok;

    set_resource(
        job,
        ChangeResourceKind::WorkBuddyModelsConfig,
        if config_matches || config_at_baseline {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if config_matches {
            "config_matched"
        } else if config_at_baseline {
            "config_baseline"
        } else {
            "config_drifted"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::WorkBuddyBackup,
        if backup_ok || backup_at_baseline {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if backup_ok {
            "backup_matched"
        } else if backup_at_baseline {
            "backup_baseline"
        } else {
            "backup_drifted"
        },
    );

    if target_reached {
        match writer_result {
            Ok(receipt) => {
                job.live_config_changed = receipt.live_config_changed;
                job.restart_requirement = RestartRequirement::NotRequired;
                job.status = ChangeJobStatus::Succeeded;
                job.result_code = ChangeResultCode::Applied;
            }
            Err(()) => {
                job.live_config_changed = false;
                job.restart_requirement = RestartRequirement::NotRequired;
                job.status = ChangeJobStatus::Warning;
                job.result_code = ChangeResultCode::WriterErrorTargetReached;
            }
        }
        job.recovery_state = RecoveryState::NotNeeded;
        job.diagnostic_code = Some("target_readback_matched".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "target_matched",
        );
    } else if recorded_writer_failure(job)
        && config_at_baseline
        && (backup_at_baseline || backup_ok)
    {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::WriterFailedBaselineRestored;
        job.restart_requirement = RestartRequirement::NotRequired;
        job.recovery_state = RecoveryState::Succeeded;
        job.diagnostic_code = Some("baseline_restored".to_string());
        if job
            .steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::ManagedWrite)
            .is_some_and(|step| step.status != ChangeStepStatus::Pending)
        {
            set_step(
                job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Compensated,
                "writer_owned_rollback_confirmed",
            );
        }
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "baseline_restored",
        );
    } else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::PostWriteMismatch;
        job.restart_requirement = RestartRequirement::Unknown;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.diagnostic_code = Some("recovery_required".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "state_mixed",
        );
    }
}
