use super::*;
use serde_json::json;

const LOCAL: &str = "http://127.0.0.1:23456/workbuddy/v1";
const MARKER: &str = "fixture-local-key";
const OLD: &str = "fixture-original-key";

fn projected_model() -> Value {
    json!({"id":"demo","url":LOCAL,"apiKey":MARKER,"supportsImages":true})
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

fn restore(before: &Value, projected: &Value, current: &Value) -> Value {
    let result =
        restore_projection(Some(&bytes(before)), &bytes(projected), &bytes(current)).unwrap();
    serde_json::from_slice(&result.unwrap()).unwrap()
}

fn assert_conflict(before: Option<&[u8]>, projected: &[u8], current: &[u8]) {
    let error = restore_projection(before, projected, current)
        .err()
        .expect("must stop before writing");
    assert!(
        matches!(error, AppError::Conflict(ref code) if code == "workbuddy_subscription_drift")
    );
    let message = format!("{error:?} {error}");
    for secret in [MARKER, OLD, LOCAL, "private-detail"] {
        assert!(!message.contains(secret));
    }
}

#[test]
fn restores_exact_original_bytes_or_original_absence() {
    let original = b"{\n  \"unknown\" : 42\n}\n";
    let projected = bytes(&json!({"unknown":42,"models":[projected_model()]}));
    for current in [original.as_slice(), projected.as_slice()] {
        assert!(
            restore_projection(Some(original), &projected, current)
                .unwrap()
                .as_deref()
                == Some(original.as_slice())
        );
    }
    let projected = bytes(&json!({"models":[projected_model()]}));
    assert!(restore_projection(None, &projected, &projected)
        .unwrap()
        .is_none());
    let current = bytes(&json!({"models":[projected_model(),{"id":"later"}],"newFlag":7}));
    let actual = restore_projection(None, &projected, &current)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&actual).unwrap(),
        json!({"models":[{"id":"later"}],"newFlag":7})
    );
}

#[test]
fn object_removes_only_new_model_and_new_availability_member() {
    let before = json!({"models":[{"id":"ordinary"}],"availableModels":["ordinary"],"theme":"old"});
    let projected = json!({"models":[{"id":"ordinary"},projected_model()],"availableModels":["ordinary","demo"],"theme":"old"});
    let current = json!({"models":[{"id":"later","future":1},projected_model(),{"id":"ordinary","edited":true}],
        "availableModels":["later","demo","ordinary"],"theme":"new","flags":{"keep":1}});
    let expected = json!({"models":[{"id":"later","future":1},{"id":"ordinary","edited":true}],
        "availableModels":["later","ordinary"],"theme":"new","flags":{"keep":1}});
    assert_eq!(restore(&before, &projected, &current), expected);
}

#[test]
fn root_without_models_stays_absent_and_preexisting_availability_is_kept() {
    for available in [json!([]), json!(["demo"])] {
        let before = json!({"availableModels":available});
        let projected = json!({"models":[projected_model()],"availableModels":available});
        let current = json!({"models":[projected_model()],"availableModels":available,"future":42});
        assert_eq!(
            restore(&before, &projected, &current),
            json!({"availableModels":available,"future":42})
        );
    }
}

#[test]
fn array_restores_prior_fields_without_replacing_user_edits() {
    for key in [Value::Null, json!(""), json!(OLD)] {
        let before = json!([{"id":"demo","apiKey":key,"supportsImages":true}]);
        let projected = json!([projected_model()]);
        let current = json!([{"id":"new"},{"id":"demo","url":LOCAL,"apiKey":MARKER,"supportsImages":false,"future":7}]);
        let expected =
            json!([{"id":"new"},{"id":"demo","apiKey":key,"supportsImages":false,"future":7}]);
        assert!(restore(&before, &projected, &current) == expected);
    }
}

#[test]
fn a_key_is_never_restored_to_an_edited_destination() {
    let before = json!([{"id":"demo","url":LOCAL,"apiKey":OLD}]);
    let projected = json!([{"id":"demo","url":LOCAL,"apiKey":MARKER}]);
    let current = json!([{"id":"demo","url":"https://later.test","apiKey":MARKER}]);
    assert_conflict(Some(&bytes(&before)), &bytes(&projected), &bytes(&current));
}

#[test]
fn restores_historical_duplicates_without_confusing_user_reordering() {
    let before = json!([{"id":" demo ","url":"first"},{"id":"demo","url":"second"}]);
    let projected = json!([{"id":" demo ","url":LOCAL,"apiKey":MARKER},{"id":"demo","url":LOCAL,"apiKey":MARKER}]);
    let current = json!([projected[0],{"id":"later"},projected[1]]);
    assert_eq!(
        restore(&before, &projected, &current),
        json!([before[0],{"id":"later"},before[1]])
    );
    assert_conflict(
        Some(&bytes(&before)),
        &bytes(&projected),
        &bytes(&json!([projected[1], projected[0]])),
    );
}

#[test]
fn changed_credential_or_endpoint_and_ambiguous_identity_are_conflicts() {
    let before = bytes(&json!([{"id":"demo","url":"old","apiKey":OLD,"supportsImages":true}]));
    let projected = bytes(&json!([projected_model()]));
    for current in [
        json!([]),
        json!({"models":[projected_model()]}),
        json!([projected_model(), projected_model()]),
        json!([{"id":"demo","apiKey":"private-detail","url":LOCAL}]),
        json!([{"id":"demo","apiKey":MARKER,"url":"https://later.test"}]),
    ] {
        assert_conflict(Some(&before), &projected, &bytes(&current));
    }
}

#[test]
fn edited_new_row_or_ambiguous_availability_must_not_be_deleted() {
    let before = bytes(&json!({"models":[],"availableModels":["other"]}));
    let projected =
        bytes(&json!({"models":[projected_model()],"availableModels":["other","demo"]}));
    for available in [json!(["other"]), json!(["demo", "demo"]), json!(null)] {
        let current = bytes(&json!({"models":[projected_model()],"availableModels":available}));
        assert_conflict(Some(&before), &projected, &current);
    }
    let mut current: Value = serde_json::from_slice(&projected).unwrap();
    current["models"][0]["note"] = json!("private-detail");
    assert_conflict(Some(&before), &projected, &bytes(&current));
}

#[test]
fn invalid_or_unrelated_changes_are_never_restored_as_a_subscription() {
    let before = bytes(&json!({"models":[]}));
    let projected = bytes(&json!({"models":[projected_model()]}));
    let oversized = vec![b' '; MAX_CONFIG_BYTES as usize + 1];
    for input in [b"{".as_slice(), b"null", br#"{"models":[{}]}"#, &oversized] {
        assert_conflict(Some(input), &projected, &projected);
        assert_conflict(Some(&before), input, &projected);
        assert_conflict(Some(&before), &projected, input);
    }
    let unrelated = bytes(&json!({"models":[projected_model()],"changedBySomeoneElse":1}));
    assert_conflict(Some(&before), &unrelated, &unrelated);
}

#[test]
fn ambiguous_members_must_not_discard_an_external_edit() {
    let before = bytes(&json!({"models":[]}));
    let projected = bytes(&json!({"models":[projected_model()]}));
    let current=br#"{"models":[{"id":"private-detail"}], "m\u006fdels":[{"id":"demo","url":"http://127.0.0.1:23456/workbuddy/v1","apiKey":"fixture-local-key","supportsImages":true}]}"#;
    assert_conflict(Some(&before), &projected, current);
}

#[test]
fn real_writer_trajectory_preserves_later_model_and_unrelated_metadata() {
    use crate::services::workbuddy::{
        config::{project_subscription_file, LoadedConfig},
        SaveWorkBuddyModelsRequest,
    };
    let before =
        json!({"models":[{"id":"demo","apiKey":OLD,"priority":3}], "availableModels":["ordinary"]});
    let loaded = LoadedConfig {
        exists: true,
        original_bytes: bytes(&before),
        revision: None,
        document: WorkBuddyDocument::parse(before.clone()).unwrap(),
    };
    let request = SaveWorkBuddyModelsRequest {
        base_url: LOCAL.into(),
        api_key: MARKER.into(),
        allow_no_api_key: false,
        selected_model_ids: vec!["demo".into()],
        manual_model_ids: vec![],
        removed_model_ids: vec![],
        clear_existing_api_keys: false,
        expected_revision: None,
        overwrite_token: None,
    };
    let written = project_subscription_file(&loaded, &request).unwrap();
    let mut current: Value = serde_json::from_slice(&written).unwrap();
    current["models"][0]["priority"] = json!(9);
    current["models"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"later","custom":true}));
    current["availableModels"]
        .as_array_mut()
        .unwrap()
        .push(json!("later"));
    let result = restore_projection(Some(&loaded.original_bytes), &written, &bytes(&current))
        .unwrap()
        .unwrap();
    let result: Value = serde_json::from_slice(&result).unwrap();
    assert!(
        result
            == json!({"models":[{"id":"demo","apiKey":OLD,"priority":9},{"id":"later","custom":true}],"availableModels":["ordinary","later"]})
    );
}
