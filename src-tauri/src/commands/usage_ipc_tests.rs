use crate::{AppState, Database};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::ipc::CallbackFn;
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

/// Exercise the generated Tauri handlers, including argument casing and the
/// serialized response. Use a private home so AppState loads no real accounts.
#[test]
#[serial_test::serial]
fn usage_dashboard_ipc_accepts_renderer_keys_and_preserves_unknown_values() {
    struct RestoreHome(Option<std::ffi::OsString>);
    impl Drop for RestoreHome {
        fn drop(&mut self) {
            if let Some(previous) = &self.0 {
                std::env::set_var("FYAGENT_TEST_HOME", previous);
            } else {
                std::env::remove_var("FYAGENT_TEST_HOME");
            }
        }
    }
    let home = tempfile::tempdir().unwrap();
    let _restore = RestoreHome(std::env::var_os("FYAGENT_TEST_HOME"));
    std::env::set_var("FYAGENT_TEST_HOME", home.path());

    let db = Database::memory().unwrap();
    db.conn.lock().unwrap().execute(
        "INSERT INTO proxy_request_logs
         (request_id,provider_id,app_type,model,session_id,data_source,input_tokens,output_tokens,
          cache_read_reported,cache_creation_reported,latency_ms,status_code,created_at)
         VALUES ('fixture','p','claude','fixture-model','session-1','session_log',24,8,1,1,10,200,?1),
                ('partial','p','claude','other-model','session-2','session_log',15,3,0,0,10,200,?1)",
        [chrono::Utc::now().timestamp()],
    ).unwrap();
    let app = mock_builder()
        .manage(AppState::new(Arc::new(db)))
        .invoke_handler(tauri::generate_handler![
            super::get_usage_dashboard,
            super::get_usage_day_breakdown,
            super::get_session_usage_summary,
            super::list_usage_quota_channels,
            super::get_usage_quota_channel
        ])
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let invoke = |cmd: &str, payload: Value| {
        get_ipc_response(
            &window,
            tauri::webview::InvokeRequest {
                cmd: cmd.to_owned(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: window.url().unwrap(),
                body: tauri::ipc::InvokeBody::Json(payload),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_owned(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    };
    let dashboard = invoke(
        "get_usage_dashboard",
        json!({"days":1,"appType":"claude","model":"fixture-model"}),
    )
    .unwrap();
    assert_eq!(dashboard["summary"]["outputTokens"]["value"], 8);
    assert_eq!(
        dashboard["summary"]["cacheHitRate"]["value"].as_f64(),
        Some(0.0)
    );
    let partial = invoke(
        "get_usage_dashboard",
        json!({"days":1,"appType":"claude","model":"other-model"}),
    )
    .unwrap();
    assert_eq!(
        partial["summary"]["cacheHitRate"]["reason"]["code"],
        "cache_field_absent"
    );
    assert!(partial["summary"]["cacheHitRate"]["value"].is_null());
    let day = &dashboard["trends"][0]["date"];
    let detail = invoke(
        "get_usage_day_breakdown",
        json!({"date":day,"appType":"claude","model":"fixture-model"}),
    )
    .unwrap();
    assert_eq!(detail["topSessions"][0]["sessionId"], "session-1");

    let session = invoke(
        "get_session_usage_summary",
        json!({"appType":"claude","sessionId":"session-1"}),
    )
    .unwrap();
    assert_eq!(session["totalOutputTokens"], 8);
    assert_eq!(session["metrics"]["outputTokens"]["value"], 8);
    assert!(invoke(
        "get_session_usage_summary",
        json!({"app_type":"claude","session_id":"session-1"})
    )
    .is_err());

    let channels = invoke("list_usage_quota_channels", json!({})).unwrap();
    assert!(channels.as_array().is_some_and(|items| !items.is_empty()));
    let unavailable = invoke(
        "get_usage_quota_channel",
        json!({"channel":{
            "kind":"codingPlan","appType":"claude","providerId":"missing-fixture"
        }}),
    )
    .unwrap();
    assert_eq!(unavailable["availability"], "unavailable");
    assert_eq!(unavailable["channel"]["providerId"], "missing-fixture");
    assert_eq!(unavailable["items"], json!([]));
}
