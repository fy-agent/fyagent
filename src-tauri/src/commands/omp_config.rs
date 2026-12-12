use crate::services::change_snapshot::receipts::{
    execute_once, Outcome, Stage, TargetReceipt, WithReceipt, WriteRequest,
};
use crate::{
    error::AppError,
    omp_config::{
        self, OmpApplyConfirmation, OmpCliDiscovery, OmpConfigRead, OmpSavePlan, OmpSavePreview,
        OmpSaveResult,
    },
};

fn sanitize_omp_ipc_error(err: AppError) -> String {
    match &err {
        AppError::Conflict(_) => "omp 配置已在外部变更，请重新读取后再操作".to_string(),
        AppError::InvalidInput(_) => "请检查 omp 配置参数后再试".to_string(),
        AppError::Config(code) if code.starts_with("config_") => {
            "无法安全访问 omp 配置，请检查目录和文件权限".to_string()
        }
        AppError::Config(_) => "无法读取 omp 配置，请检查 YAML 格式".to_string(),
        _ => TargetReceipt::from_error("omp", Stage::Readback, &err, Outcome::NotWritten)
            .reason
            .to_string(),
    }
}

#[tauri::command]
pub async fn read_omp_config() -> Result<OmpConfigRead, String> {
    tokio::task::spawn_blocking(omp_config::read_omp_config)
        .await
        .map_err(|_| "读取或写入 omp 配置失败".to_string())?
        .map_err(sanitize_omp_ipc_error)
}

#[tauri::command]
pub async fn preview_omp_save(plan: OmpSavePlan) -> Result<OmpSavePreview, String> {
    tokio::task::spawn_blocking(move || omp_config::preview_omp_save(&plan))
        .await
        .map_err(|_| "读取或写入 omp 配置失败".to_string())?
        .map_err(sanitize_omp_ipc_error)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OmpWriteError {
    receipt: TargetReceipt,
}

fn apply_once(
    plan: &OmpApplyConfirmation,
    write: Option<&WriteRequest>,
) -> Result<WithReceipt<OmpSaveResult>, OmpWriteError> {
    execute_once(write, "omp", (&plan.plan_id, &plan.plan_digest), || {
        if write
            .is_some_and(|w| w.preview_id != plan.plan_id || w.request_digest != plan.plan_digest)
        {
            return Err(OmpWriteError {
                receipt: TargetReceipt::failure(
                    "omp",
                    Stage::PathPolicy,
                    "invalid_request",
                    Outcome::NotWritten,
                ),
            });
        }
        let (result, receipt) =
            omp_config::apply_omp_tracked(plan, write.map(|w| w.expected_revision.as_str()));
        match result {
            Ok((value, _)) => Ok(WithReceipt { value, receipt }),
            Err(_) => Err(OmpWriteError { receipt }),
        }
    })
    .map_err(|receipt| OmpWriteError { receipt })?
}

#[tauri::command]
pub async fn apply_omp_save(
    plan: OmpApplyConfirmation,
    write: Option<WriteRequest>,
) -> Result<WithReceipt<OmpSaveResult>, OmpWriteError> {
    tokio::task::spawn_blocking(move || apply_once(&plan, write.as_ref()))
        .await
        .map_err(|_| OmpWriteError {
            receipt: TargetReceipt::failure(
                "omp",
                Stage::Readback,
                "worker_failed",
                Outcome::Unknown,
            ),
        })?
}

#[tauri::command]
pub async fn discover_omp_cli() -> Result<OmpCliDiscovery, String> {
    omp_config::discover_omp_cli()
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::omp_config::{test_support, OmpModelInput, OmpProviderPatch};

    fn prepare() -> (OmpApplyConfirmation, WriteRequest) {
        let read = omp_config::read_omp_config().unwrap();
        let preview = omp_config::preview_omp_save(&OmpSavePlan {
            provider: OmpProviderPatch {
                id: "fyagent-example".into(),
                base_url: "https://example.invalid/v1".into(),
                api: "openai-completions".into(),
                api_key: Some("TEST_CREDENTIAL_OMP_SECRET".into()),
                auth: Some("apiKey".into()),
                models: vec![OmpModelInput {
                    id: "model".into(),
                    name: None,
                }],
            },
            default_model: Some("fyagent-example/model".into()),
            expected_models_revision: read.models_revision.clone(),
            expected_config_revision: read.config_revision.clone(),
        })
        .unwrap();
        let write = WriteRequest {
            operation_id: uuid::Uuid::new_v4().to_string(),
            target_id: "omp".into(),
            request_digest: preview.plan_digest.clone(),
            preview_id: preview.plan_id.clone(),
            expected_revision: format!("{}|{}", read.models_revision, read.config_revision),
        };
        (
            OmpApplyConfirmation {
                plan_id: preview.plan_id,
                plan_digest: preview.plan_digest,
            },
            write,
        )
    }

    #[test]
    #[serial_test::serial]
    fn first_save_creates_missing_yaml_and_replays_one_redacted_receipt() {
        let _env = test_support::TestOmpEnv::new();
        let (plan, mut write) = prepare();
        let result = apply_once(&plan, Some(&write)).unwrap();
        let reply = serde_json::to_value(&result).unwrap();
        assert!(result.value.models_written && result.value.config_written);
        assert_eq!(reply["receipt"]["beforeRevision"], "missing|missing");
        assert_eq!(reply["receipt"]["outcome"], "confirmed");
        assert_eq!(reply["receipt"]["snapshotId"], reply["snapshotId"]);
        assert!(!reply.to_string().contains("TEST_CREDENTIAL_OMP_SECRET"));
        assert_eq!(
            result.receipt,
            apply_once(&plan, Some(&write)).unwrap().receipt
        );
        write.request_digest.push('x');
        assert_eq!(
            apply_once(&plan, Some(&write)).unwrap_err().receipt.reason,
            "operation_conflict"
        );
    }

    #[test]
    #[serial_test::serial]
    fn second_yaml_failure_reports_verified_restore_or_conflicting_edit() {
        for conflict in [false, true] {
            let _env = test_support::TestOmpEnv::new();
            let (plan, write) = prepare();
            if conflict {
                test_support::arm_config_write_fault_with_external_models(
                    b"providers: {}\n".to_vec(),
                );
            } else {
                test_support::arm_config_write_fault();
            }
            let result = apply_once(&plan, Some(&write)).unwrap_err();
            let reply = serde_json::to_value(&result).unwrap();
            assert_eq!(
                reply["receipt"]["stage"],
                if conflict { "Rollback" } else { "Write" }
            );
            assert_eq!(
                reply["receipt"]["outcome"],
                if conflict {
                    "rollback_failed"
                } else {
                    "rollback_verified"
                }
            );
            assert_eq!(
                apply_once(&plan, Some(&write)).unwrap_err().receipt,
                result.receipt
            );
            assert!(!reply.to_string().contains("TEST_CREDENTIAL_OMP_SECRET"));
        }
    }
}
