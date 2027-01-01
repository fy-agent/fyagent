#![cfg(test)]
use crate::database::Database;
use crate::error::AppError;

#[tokio::test]
async fn test_pricing_model_source_round_trip_and_validation() -> Result<(), AppError> {
    let db = Database::memory()?;

    let default = db.get_pricing_model_source("claude").await?;
    assert_eq!(default, "response");

    db.set_pricing_model_source("claude", "request").await?;
    let updated = db.get_pricing_model_source("claude").await?;
    assert_eq!(updated, "request");

    let err = db
        .set_pricing_model_source("claude", "invalid")
        .await
        .unwrap_err();
    // AppError::localized returns AppError::Localized variant
    assert!(matches!(
        err,
        AppError::Localized {
            key: "error.invalidPricingMode",
            ..
        }
    ));

    Ok(())
}

#[tokio::test]
async fn complete_app_restore_rolls_back_when_second_statement_fails() -> Result<(), AppError> {
    let db = Database::memory()?;
    let mut config = db.get_proxy_config_for_app("claude").await?;
    let retries = config.max_retries;
    config.enabled = true;
    db.update_proxy_config_for_app(config).await?;
    db.save_live_backup_sync("claude", r#"{"env":{}}"#)?;
    {
        let conn = db.conn.lock().expect("db lock");
        conn.execute_batch(
            "CREATE TEMP TRIGGER fixture_fail_complete_app_restore
                 BEFORE DELETE ON proxy_live_backup
                 BEGIN
                   SELECT RAISE(ABORT, 'fixture sql failure after first statement');
                 END;",
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    }
    assert!(db.complete_app_restore("claude").is_err());
    let rolled_back = db.get_proxy_config_for_app("claude").await?;
    assert!(rolled_back.enabled);
    assert_eq!(rolled_back.max_retries, retries);
    assert!(db.get_live_backup_sync("claude")?.is_some());
    {
        let conn = db.conn.lock().expect("db lock");
        conn.execute_batch("DROP TRIGGER IF EXISTS fixture_fail_complete_app_restore;")
            .map_err(|e| AppError::Database(e.to_string()))?;
    }
    db.complete_app_restore("claude")?;
    let finished = db.get_proxy_config_for_app("claude").await?;
    assert!(!finished.enabled);
    assert_eq!(finished.max_retries, retries);
    assert!(db.get_live_backup_sync("claude")?.is_none());
    Ok(())
}
