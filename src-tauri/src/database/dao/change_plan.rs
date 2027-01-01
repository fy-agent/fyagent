use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::change_plan::{
    approval_for, ChangeReceipt, ChangeReceiptPage, ChangeReceiptQuery,
    CHANGE_PLAN_CONTRACT_VERSION, HEADER_CONTRACT,
};
use crate::services::change_plan::{
    descriptor_for_operation, enum_json, ApplyChangePlanOutcome, ChangeApplyOutcomeKind,
    ChangeJobEvent, ChangeJobSnapshot, ChangeJobStatus, ChangeJobStep, ChangeOperation, ChangePlan,
    ChangePlanErrorCode, ChangePlanRisk, ChangeResultCode, ChangeStepKind, ChangeStepStatus,
    RestartRequirement, StoredChangePlan,
};
use rusqlite::{params, Connection, OptionalExtension};

// Project approvals are only observable through their native project contract.
const GUI_JOBS: &str = "FROM change_jobs j JOIN change_plans p ON p.plan_id=j.plan_id
    WHERE p.status='consumed' AND (p.contract_digest=?1
        OR (p.contract_digest=?2 AND p.operation='codex_provider_upsert_and_switch'))";

impl Database {
    pub(crate) fn insert_change_plan(&self, plan: &StoredChangePlan) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT INTO change_plans (
                plan_id, operation, target_provider_id, target_provider_name, plan_digest,
                baseline_digest, db_baseline_provider_id, device_baseline_provider_id,
                target_definition_digest, live_baseline_digest, target_projection_digest,
                contract_digest, secret_capability, created_at, expires_at, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                plan.public.plan_id,
                enum_json(plan.public.operation)?,
                plan.public.target_provider_id,
                plan.public.target_provider_name,
                plan.public.plan_digest,
                plan.public.baseline_digest,
                plan.public.db_baseline_provider_id,
                plan.public.device_baseline_provider_id,
                plan.target_definition_digest,
                plan.live_baseline_digest,
                plan.target_projection_digest,
                plan.contract_digest,
                enum_json(plan.public.secret_capability)?,
                plan.public.created_at,
                plan.public.expires_at,
                enum_json(plan.public.status)?,
            ],
        )
        .map_err(|error| AppError::Database(format!("insert change plan failed: {error}")))?;
        Ok(())
    }

    pub(crate) fn get_stored_change_plan(
        &self,
        plan_id: &str,
    ) -> Result<Option<StoredChangePlan>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::stored_plan_on(&conn, plan_id)
    }

    fn stored_plan_on(
        conn: &Connection,
        plan_id: &str,
    ) -> Result<Option<StoredChangePlan>, AppError> {
        conn.query_row(
            "SELECT operation, target_provider_id, target_provider_name, plan_digest,
                    baseline_digest, db_baseline_provider_id, device_baseline_provider_id,
                    target_definition_digest, live_baseline_digest, target_projection_digest,
                    contract_digest, secret_capability, created_at, expires_at, status
             FROM change_plans WHERE plan_id = ?1",
            params![plan_id],
            |row| {
                let operation: ChangeOperation = parse_enum(row.get(0)?)?;
                Ok(StoredChangePlan {
                    public: ChangePlan {
                        request_header_preview: None,
                        plan_id: plan_id.to_string(),
                        operation,
                        target_provider_id: row.get(1)?,
                        target_provider_name: row.get(2)?,
                        plan_digest: row.get(3)?,
                        baseline_digest: row.get(4)?,
                        db_baseline_provider_id: row.get(5)?,
                        device_baseline_provider_id: row.get(6)?,
                        secret_capability: parse_enum(row.get(11)?)?,
                        created_at: row.get(12)?,
                        expires_at: row.get(13)?,
                        status: parse_enum(row.get(14)?)?,
                        adapter: descriptor_for_operation(operation),
                        current_provider_code: current_provider_code(
                            &row.get::<_, Option<String>>(5)?,
                            &row.get::<_, Option<String>>(6)?,
                        ),
                        target_provider_code: "existing_provider".to_string(),
                        restart_expectation: RestartRequirement::Recommended,
                        risks: vec![ChangePlanRisk {
                            code: "local_configuration_write".to_string(),
                            severity: "notice".to_string(),
                        }],
                        evidence_note: "usage_not_observed".to_string(),
                    },
                    target_definition_digest: row.get(7)?,
                    live_baseline_digest: row.get(8)?,
                    target_projection_digest: row.get(9)?,
                    contract_digest: row.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|error| AppError::Database(format!("read change plan failed: {error}")))
    }

    pub(crate) fn admit_change_plan(
        &self,
        plan_id: &str,
        plan_digest: &str,
        observed_baseline_digest: &str,
        job_id: &str,
        now: i64,
    ) -> Result<ApplyChangePlanOutcome, AppError> {
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|error| AppError::Database(format!("start admission failed: {error}")))?;
        let row = tx
            .query_row(
                "SELECT target_provider_id, plan_digest, baseline_digest, expires_at,
                        status, secret_capability, operation
                 FROM change_plans WHERE plan_id = ?1",
                params![plan_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| AppError::Database(format!("read admission plan failed: {error}")))?;

        let Some((
            target_id,
            expected_digest,
            baseline_digest,
            expires_at,
            status,
            secret,
            operation_value,
        )) = row
        else {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::PlanNotFound,
            ));
        };
        let operation: ChangeOperation = parse_enum(operation_value).map_err(|error| {
            AppError::Database(format!("read admission operation failed: {error}"))
        })?;
        let rejection = if expected_digest != plan_digest {
            Some(ChangePlanErrorCode::InvalidDigest)
        } else if status != "ready" {
            Some(ChangePlanErrorCode::Consumed)
        } else if expires_at <= now {
            Some(ChangePlanErrorCode::Expired)
        } else if baseline_digest != observed_baseline_digest {
            Some(ChangePlanErrorCode::Stale)
        } else if secret != "no_new_credential_material" {
            Some(ChangePlanErrorCode::SecretDependencyUnavailable)
        } else {
            None
        };
        if let Some(code) = rejection {
            return Ok(ApplyChangePlanOutcome::rejected(code));
        }

        let updated = tx
            .execute(
                "UPDATE change_plans SET status = 'consumed', consumed_at = ?2
                 WHERE plan_id = ?1 AND status = 'ready'",
                params![plan_id, now],
            )
            .map_err(|error| AppError::Database(format!("consume plan failed: {error}")))?;
        if updated != 1 {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::Consumed,
            ));
        }

        let job = ChangeJobSnapshot::planned(
            job_id.to_string(),
            plan_id.to_string(),
            target_id,
            now,
            operation,
        );
        Self::insert_change_job_on_conn(&tx, &job)?;
        let event = job
            .events
            .first()
            .ok_or_else(|| AppError::Database("planned change event missing".to_string()))?;
        Self::insert_change_job_event_on_conn(&tx, &job.job_id, event)?;
        tx.commit()
            .map_err(|error| AppError::Database(format!("commit admission failed: {error}")))?;
        Ok(ApplyChangePlanOutcome {
            kind: ChangeApplyOutcomeKind::Admitted,
            job: Some(job),
            error_code: None,
        })
    }

    fn insert_change_job_on_conn(
        conn: &Connection,
        job: &ChangeJobSnapshot,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO change_jobs (
                job_id, plan_id, target_provider_id, revision, event_seq, status,
                result_code, steps_json, resources_json, restart_requirement,
                usage_evidence, recovery_state, diagnostic_code, live_config_changed,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                job.job_id,
                job.plan_id,
                job.target_provider_id,
                job.revision,
                job.event_seq,
                enum_json(persisted_job_status(job.status))?,
                enum_json(job.result_code)?,
                serde_json::to_string(&job.steps)
                    .map_err(|error| AppError::Database(error.to_string()))?,
                serde_json::to_string(&job.resources)
                    .map_err(|error| AppError::Database(error.to_string()))?,
                enum_json(job.restart_requirement)?,
                enum_json(job.usage_evidence)?,
                enum_json(job.recovery_state)?,
                job.diagnostic_code,
                job.live_config_changed,
                job.created_at,
                job.updated_at,
            ],
        )
        .map_err(|error| AppError::Database(format!("insert change job failed: {error}")))?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn get_change_job(
        &self,
        job_id: &str,
    ) -> Result<Option<ChangeJobSnapshot>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::get_change_job_on_conn(&conn, job_id)
    }

    pub(crate) fn get_gui_change_job(
        &self,
        job_id: &str,
    ) -> Result<Option<ChangeJobSnapshot>, AppError> {
        let conn = lock_conn!(self.conn);
        let tx = conn.unchecked_transaction()?;
        let visible: bool = tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 {GUI_JOBS} AND j.job_id=?3)"),
            params![CHANGE_PLAN_CONTRACT_VERSION, HEADER_CONTRACT, job_id],
            |row| row.get(0),
        )?;
        let job = if visible {
            Self::get_change_job_on_conn(&tx, job_id)?
        } else {
            None
        };
        tx.commit()?;
        Ok(job)
    }

    /// Query only admitted orders from the native project scope. A failed
    /// preflight cannot hide an earlier receipt. This path never runs a writer.
    pub(crate) fn palette_receipts(
        &self,
        contract: &str,
    ) -> Result<Vec<ChangeJobSnapshot>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut select = conn
            .prepare(
                "SELECT j.job_id FROM change_jobs j
            JOIN change_plans p ON p.plan_id=j.plan_id WHERE p.contract_digest=?1
            ORDER BY j.created_at DESC, j.rowid DESC LIMIT 10",
            )
            .map_err(|_| AppError::Database("palette_receipt_read_failed".into()))?;
        let mut jobs = Vec::new();
        for row in select
            .query_map([contract], |row| row.get::<_, String>(0))
            .map_err(|_| AppError::Database("palette_receipt_read_failed".into()))?
        {
            let id = row.map_err(|_| AppError::Database("palette_receipt_read_failed".into()))?;
            jobs.push(
                Self::get_change_job_on_conn(&conn, &id)?
                    .ok_or_else(|| AppError::Database("palette_receipt_read_failed".into()))?,
            );
        }
        Ok(jobs)
    }

    // This view is intentionally independent of reconciliation. A read must
    // not advance a job, mark a receipt as delivered or trigger a second save.
    pub(crate) fn gui_change_receipts(
        &self,
        query: &ChangeReceiptQuery,
        contract: &str,
        extra_contract: Option<&str>,
    ) -> Result<ChangeReceiptPage, AppError> {
        let conn = lock_conn!(self.conn);
        let tx = conn.unchecked_transaction()?;
        let operation = enum_json(query.operation)?;
        let invalid = || AppError::Database("change_receipt_unavailable".into());
        const SCOPE: &str = "FROM change_jobs j JOIN change_plans p ON p.plan_id=j.plan_id
            WHERE p.operation=?1 AND p.contract_digest IN (?2,?3) AND p.status='consumed'";
        let cursor: Option<(i64, i64)> = query
            .before_plan_id
            .as_deref()
            .map(|id| {
                tx.query_row(
                    &format!("SELECT j.created_at,j.rowid {SCOPE} AND p.plan_id=?4"),
                    params![operation, contract, extra_contract, id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|_| invalid())
            })
            .transpose()?;
        let mut items = Vec::new();
        let mut next_before_plan_id = None;
        {
            let mut select = tx.prepare(&format!(
                "SELECT j.job_id,p.plan_id,p.target_provider_id,p.target_provider_name {SCOPE}
                 AND (?4 IS NULL OR p.plan_id=?4)
                 AND (?5 IS NULL OR (j.created_at,j.rowid) < (?5,?6))
                 ORDER BY j.created_at DESC,j.rowid DESC LIMIT 11"
            ))?;
            let mut rows = select.query(params![
                operation,
                contract,
                extra_contract,
                query.plan_id,
                cursor.map(|v| v.0),
                cursor.map(|v| v.1)
            ])?;
            while let Some(row) = rows.next()? {
                if items.len() == 10 {
                    next_before_plan_id = items
                        .last()
                        .map(|item: &ChangeReceipt| item.job.plan_id.clone());
                    break;
                }
                let job_id: String = row.get(0)?;
                let job = Self::get_change_job_on_conn(&tx, &job_id)?.ok_or_else(invalid)?;
                let plan = Self::stored_plan_on(&tx, &job.plan_id)?.ok_or_else(invalid)?;
                if plan.public.plan_digest != approval_for(&plan.public)
                    || job.plan_id != row.get::<_, String>(1)?
                    || job.target_provider_id != row.get::<_, String>(2)?
                {
                    return Err(invalid());
                }
                items.push(ChangeReceipt {
                    operation: query.operation,
                    target_provider_name: row.get(3)?,
                    job,
                });
            }
        }
        tx.commit()?;
        Ok(ChangeReceiptPage {
            items,
            next_before_plan_id,
        })
    }

    pub(crate) fn get_change_job_by_plan_id(
        &self,
        plan_id: &str,
    ) -> Result<Option<ChangeJobSnapshot>, AppError> {
        let conn = lock_conn!(self.conn);
        let job_id = conn
            .query_row(
                "SELECT job_id FROM change_jobs WHERE plan_id = ?1",
                params![plan_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| AppError::Database(format!("read change job id failed: {error}")))?;
        job_id
            .as_deref()
            .map(|job_id| Self::get_change_job_on_conn(&conn, job_id))
            .transpose()
            .map(Option::flatten)
    }

    fn get_change_job_on_conn(
        conn: &Connection,
        job_id: &str,
    ) -> Result<Option<ChangeJobSnapshot>, AppError> {
        let job = conn
            .query_row(
                "SELECT plan_id, target_provider_id, revision, event_seq, status, result_code,
                        steps_json, resources_json, restart_requirement, usage_evidence,
                        recovery_state, diagnostic_code, live_config_changed, created_at, updated_at
                 FROM change_jobs WHERE job_id = ?1",
                params![job_id],
                |row| {
                    let result_code: ChangeResultCode = parse_enum(row.get(5)?)?;
                    let stored_status: ChangeJobStatus = parse_enum(row.get(4)?)?;
                    let stored_steps: serde_json::Value =
                        serde_json::from_str(&row.get::<_, String>(6)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?;
                    let snapshot_id = stored_steps
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find_map(|step| step.get("snapshotId").and_then(|id| id.as_str()))
                        .map(str::to_owned);
                    let steps: Vec<ChangeJobStep> = serde_json::from_value(stored_steps)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?;
                    Ok(ChangeJobSnapshot {
                        snapshot_id,
                        job_id: job_id.to_string(),
                        execution_id: job_id.to_string(),
                        plan_id: row.get(0)?,
                        idempotency_key: row.get(0)?,
                        target_provider_id: row.get(1)?,
                        revision: row.get(2)?,
                        event_seq: row.get(3)?,
                        status: public_job_status(stored_status, result_code),
                        result_code,
                        adapter_error_code: None,
                        steps: normalize_job_steps(steps),
                        resources: serde_json::from_str(&row.get::<_, String>(7)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        partial_result: None,
                        events: Vec::new(),
                        restart_requirement: parse_enum(row.get(8)?)?,
                        usage_evidence: parse_enum(row.get(9)?)?,
                        recovery_state: parse_enum(row.get(10)?)?,
                        diagnostic_code: row.get(11)?,
                        live_config_changed: row.get(12)?,
                        created_at: row.get(13)?,
                        updated_at: row.get(14)?,
                    })
                },
            )
            .optional()
            .map_err(|error| AppError::Database(format!("read change job failed: {error}")))?;
        let Some(mut job) = job else {
            return Ok(None);
        };
        job.events = Self::list_change_job_events_on_conn(conn, job_id)?;
        normalize_job_events(&mut job.events);
        Ok(Some(job))
    }

    pub(crate) fn save_change_job(
        &self,
        job: &ChangeJobSnapshot,
        event: &ChangeJobEvent,
    ) -> Result<(), AppError> {
        if event.sequence != job.event_seq {
            return Err(AppError::Database(
                "change event sequence does not match snapshot".to_string(),
            ));
        }
        let mut conn = lock_conn!(self.conn);
        let tx = conn
            .transaction()
            .map_err(|error| AppError::Database(format!("start job update failed: {error}")))?;
        let mut steps =
            serde_json::to_value(&job.steps).map_err(|e| AppError::Database(e.to_string()))?;
        if let Some(id) = &job.snapshot_id {
            if let Some(step) = steps
                .as_array_mut()
                .and_then(|items| items.iter_mut().find(|step| step["kind"] == "snapshot"))
            {
                step["snapshotId"] = serde_json::Value::String(id.clone());
            }
        }
        let updated = tx
            .execute(
                "UPDATE change_jobs SET revision=?2, event_seq=?3, status=?4, result_code=?5,
                        steps_json=?6, resources_json=?7, restart_requirement=?8,
                        usage_evidence=?9, recovery_state=?10, diagnostic_code=?11,
                        live_config_changed=?12, updated_at=?13
                 WHERE job_id=?1 AND revision < ?2 AND event_seq < ?3",
                params![
                    job.job_id,
                    job.revision,
                    job.event_seq,
                    enum_json(persisted_job_status(job.status))?,
                    enum_json(job.result_code)?,
                    steps.to_string(),
                    serde_json::to_string(&job.resources)
                        .map_err(|error| AppError::Database(error.to_string()))?,
                    enum_json(job.restart_requirement)?,
                    enum_json(job.usage_evidence)?,
                    enum_json(job.recovery_state)?,
                    job.diagnostic_code,
                    job.live_config_changed,
                    job.updated_at,
                ],
            )
            .map_err(|error| AppError::Database(format!("update change job failed: {error}")))?;
        if updated != 1 {
            return Err(AppError::Database(
                "stale change job snapshot rejected".to_string(),
            ));
        }
        Self::insert_change_job_event_on_conn(&tx, &job.job_id, event)?;
        tx.commit()
            .map_err(|error| AppError::Database(format!("commit job update failed: {error}")))?;
        Ok(())
    }

    fn insert_change_job_event_on_conn(
        conn: &Connection,
        job_id: &str,
        event: &ChangeJobEvent,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO change_job_events (job_id, event_seq, phase, reason_code, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                job_id,
                event.sequence,
                enum_json(event.phase)?,
                event.reason_code,
                event.created_at,
            ],
        )
        .map_err(|error| AppError::Database(format!("append change event failed: {error}")))?;
        Ok(())
    }

    fn list_change_job_events_on_conn(
        conn: &Connection,
        job_id: &str,
    ) -> Result<Vec<ChangeJobEvent>, AppError> {
        let mut stmt = conn
            .prepare(
                "SELECT event_seq, phase, reason_code, created_at
                 FROM change_job_events WHERE job_id=?1 ORDER BY event_seq ASC",
            )
            .map_err(|error| AppError::Database(error.to_string()))?;
        let events = stmt
            .query_map(params![job_id], |row| {
                Ok(ChangeJobEvent {
                    sequence: row.get(0)?,
                    phase: parse_enum(row.get(1)?)?,
                    reason_code: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })
            .map_err(|error| AppError::Database(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| AppError::Database(error.to_string()))?;
        Ok(events)
    }

    pub(crate) fn list_recoverable_change_jobs(&self) -> Result<Vec<ChangeJobSnapshot>, AppError> {
        let conn = lock_conn!(self.conn);
        let ids = {
            let mut stmt = conn
                .prepare(
                    &format!("SELECT j.job_id {GUI_JOBS}
                     AND (j.status IN ('planned','running') OR j.recovery_state = 'recovery_required')
                     ORDER BY j.updated_at ASC, j.job_id ASC"),
                )
                .map_err(|error| AppError::Database(error.to_string()))?;
            let ids = stmt
                .query_map(
                    params![CHANGE_PLAN_CONTRACT_VERSION, HEADER_CONTRACT],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| AppError::Database(error.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| AppError::Database(error.to_string()))?;
            ids
        };
        ids.into_iter()
            .map(|id| {
                Self::get_change_job_on_conn(&conn, &id)?.ok_or_else(|| {
                    AppError::Database("recoverable change job disappeared".to_string())
                })
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn create_change_plan_tables_for_tests(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        Self::create_change_plan_tables_on_conn(&conn)
    }
}

fn parse_enum<T: serde::de::DeserializeOwned>(value: String) -> Result<T, rusqlite::Error> {
    serde_json::from_value(serde_json::Value::String(value))
        .map_err(|_| rusqlite::Error::InvalidQuery)
}

fn current_provider_code(db: &Option<String>, device: &Option<String>) -> String {
    match (db, device) {
        (None, None) => "current_unconfigured",
        (Some(db), Some(device)) if db == device => "current_configured",
        _ => "current_mixed",
    }
    .to_string()
}

fn persisted_job_status(status: ChangeJobStatus) -> ChangeJobStatus {
    match status {
        // Schema v20 intentionally stays immutable. Public cancellation is
        // represented durably by result_code=cancelled_before_write while the
        // coarse SQLite status remains a v20-legal terminal value.
        ChangeJobStatus::Cancelled => ChangeJobStatus::Failed,
        other => other,
    }
}

fn public_job_status(
    stored_status: ChangeJobStatus,
    result_code: ChangeResultCode,
) -> ChangeJobStatus {
    if result_code == ChangeResultCode::CancelledBeforeWrite {
        ChangeJobStatus::Cancelled
    } else {
        stored_status
    }
}

fn normalize_job_steps(steps: Vec<ChangeJobStep>) -> Vec<ChangeJobStep> {
    let mut normalized = steps
        .into_iter()
        .map(|mut step| {
            step.kind = match step.kind {
                ChangeStepKind::Apply => ChangeStepKind::ManagedWrite,
                ChangeStepKind::Reconcile => ChangeStepKind::Finalize,
                other => other,
            };
            step
        })
        .collect::<Vec<_>>();

    if !normalized
        .iter()
        .any(|step| step.kind == ChangeStepKind::Snapshot)
    {
        normalized.push(ChangeJobStep {
            kind: ChangeStepKind::Snapshot,
            status: ChangeStepStatus::Skipped,
            code: "legacy_not_recorded".to_string(),
        });
    }

    let order = [
        ChangeStepKind::Precheck,
        ChangeStepKind::Snapshot,
        ChangeStepKind::ManagedWrite,
        ChangeStepKind::Readback,
        ChangeStepKind::Finalize,
    ];
    normalized.sort_by_key(|step| {
        order
            .iter()
            .position(|kind| *kind == step.kind)
            .unwrap_or(order.len())
    });
    normalized.dedup_by_key(|step| step.kind);
    normalized
}

fn normalize_job_events(events: &mut [ChangeJobEvent]) {
    for event in events {
        event.phase = match event.phase {
            ChangeStepKind::Apply => ChangeStepKind::ManagedWrite,
            ChangeStepKind::Reconcile => ChangeStepKind::Finalize,
            other => other,
        };
    }
}

#[cfg(test)]
mod tests;
