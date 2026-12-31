#![cfg(test)]
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};

fn large_image_data_url() -> String {
    format!(
        "data:image/png;base64,{}",
        "iVBORw0KGgoAAAANSUhEUgAAAAE".repeat(400)
    )
}

#[test]
fn maps_input_image_and_merges_top_level_detail() {
    let part = json!({
        "type": "input_image",
        "image_url": "https://example.com/image.png",
        "detail": "high"
    });

    let mapped = chat_media_part_from_tool_part(&part, ToolMediaScope::AllSupported).unwrap();

    assert_eq!(mapped["type"], "image_url");
    assert_eq!(mapped["image_url"]["url"], "https://example.com/image.png");
    assert_eq!(mapped["image_url"]["detail"], "high");
}

#[test]
fn downgrades_original_image_detail_for_chat_upstreams() {
    let part = json!({
        "type": "input_image",
        "image_url": "https://example.com/image.png",
        "detail": "original"
    });

    let mapped = chat_media_part_from_tool_part(&part, ToolMediaScope::AllSupported).unwrap();

    assert_eq!(mapped["image_url"]["detail"], "auto");
}

#[test]
fn maps_already_chat_shaped_image_url() {
    let part = json!({
        "type": "image_url",
        "image_url": {
            "url": "https://example.com/image.png",
            "detail": "low"
        },
        "cache_control": {"type": "ephemeral"},
        "prompt_cache_breakpoint": true
    });

    let mapped = chat_media_part_from_tool_part(&part, ToolMediaScope::AllSupported).unwrap();

    assert_eq!(
        mapped,
        json!({
            "type": "image_url",
            "image_url": {
                "url": "https://example.com/image.png",
                "detail": "low"
            }
        })
    );
}

#[test]
fn maps_anthropic_and_mcp_image_shapes() {
    let anthropic = json!({
        "type": "image",
        "source": {
            "type": "base64",
            "media_type": "image/jpeg",
            "data": "YWJj"
        }
    });
    let mcp = json!({
        "type": "image",
        "mimeType": "image/webp",
        "data": "ZGVm"
    });
    let anthropic_url = json!({
        "type": "image",
        "source": {
            "url": "https://example.com/anthropic.png"
        }
    });

    let anthropic =
        chat_media_part_from_tool_part(&anthropic, ToolMediaScope::AllSupported).unwrap();
    let mcp = chat_media_part_from_tool_part(&mcp, ToolMediaScope::AllSupported).unwrap();
    let anthropic_url =
        chat_media_part_from_tool_part(&anthropic_url, ToolMediaScope::AllSupported).unwrap();

    assert_eq!(anthropic["image_url"]["url"], "data:image/jpeg;base64,YWJj");
    assert_eq!(mcp["image_url"]["url"], "data:image/webp;base64,ZGVm");
    assert_eq!(
        anthropic_url["image_url"]["url"],
        "https://example.com/anthropic.png"
    );
}

#[test]
fn maps_anthropic_source_data_when_optional_url_is_empty() {
    let part = json!({
        "type": "image",
        "source": {
            "url": "",
            "media_type": "image/png",
            "data": "YWJj"
        }
    });

    let mapped = chat_media_part_from_tool_part(&part, ToolMediaScope::AllSupported).unwrap();

    assert_eq!(mapped["image_url"]["url"], "data:image/png;base64,YWJj");
}

#[test]
fn rejects_image_metadata_and_non_image_mcp_payloads() {
    let metadata = json!({"type": "image", "name": "cover"});
    let non_image = json!({
        "type": "image",
        "mimeType": "text/plain",
        "data": "aGVsbG8="
    });

    assert!(chat_media_part_from_tool_part(&metadata, ToolMediaScope::AllSupported).is_none());
    assert!(chat_media_part_from_tool_part(&non_image, ToolMediaScope::AllSupported).is_none());
}

#[test]
fn loose_data_image_url_is_media_but_loose_remote_url_is_not() {
    let data = json!({
        "image_url": {
            "url": "data:application/octet-stream;base64,YWJj"
        }
    });
    let remote = json!({
        "image_url": {
            "url": "https://example.com/search-thumbnail.png"
        }
    });

    assert!(tool_output_contains_media(
        &data,
        ToolMediaScope::ImagesOnly
    ));
    assert!(!tool_output_contains_media(
        &remote,
        ToolMediaScope::ImagesOnly
    ));
}

#[test]
fn inline_image_scope_rejects_remote_and_malformed_data_urls() {
    let inline = json!({
        "type": "image_url",
        "image_url": {"url": "data:image/png;base64,YWJj"}
    });
    let remote = json!({
        "type": "image_url",
        "image_url": {"url": "https://example.com/image.png"}
    });
    let missing_base64 = json!({
        "type": "image_url",
        "image_url": {"url": "data:image/png,YWJj"}
    });
    let empty_data = json!({
        "type": "image_url",
        "image_url": {"url": "data:image/png;base64,"}
    });

    assert!(tool_output_contains_media(
        &inline,
        ToolMediaScope::InlineImagesOnly
    ));
    assert!(!tool_output_contains_media(
        &remote,
        ToolMediaScope::InlineImagesOnly
    ));
    assert!(!tool_output_contains_media(
        &missing_base64,
        ToolMediaScope::InlineImagesOnly
    ));
    assert!(!tool_output_contains_media(
        &empty_data,
        ToolMediaScope::InlineImagesOnly
    ));
}

#[test]
fn does_not_scan_embedded_data_urls_inside_plain_text() {
    let data_url = large_image_data_url();
    let mut value = json!(format!("<html><img src=\"{data_url}\"></html>"));
    let original = value.clone();
    let replacement = json!({"type": "text", "text": "moved"});
    let mut media = Vec::new();

    assert!(!tool_output_contains_media(
        &value,
        ToolMediaScope::AllSupported
    ));
    assert_eq!(
        strip_media_from_tool_value(
            &mut value,
            &mut media,
            ToolMediaScope::AllSupported,
            &replacement,
            "moved",
        ),
        0
    );
    assert!(media.is_empty());
    assert_eq!(value, original);
}

#[test]
fn whole_string_data_url_respects_threshold() {
    let large = large_image_data_url();
    let small = "data:image/png;base64,YWJj";

    assert!(whole_string_image_data_url(&large).is_some());
    assert!(whole_string_image_data_url(small).is_none());
}

#[test]
fn strips_media_from_json_string_and_nested_content() {
    let data_url = large_image_data_url();
    let mut value = Value::String(
        json!({
            "content": [
                {"type": "input_text", "text": "caption"},
                {"type": "input_image", "image_url": data_url}
            ]
        })
        .to_string(),
    );
    let replacement = json!({
        "type": "text",
        "text": "moved"
    });
    let mut media = Vec::new();

    let replaced = strip_media_from_tool_value(
        &mut value,
        &mut media,
        ToolMediaScope::AllSupported,
        &replacement,
        "moved",
    );

    assert_eq!(replaced, 1);
    assert_eq!(media.len(), 1);
    let serialized = value.as_str().unwrap();
    assert!(serialized.contains("\"text\":\"moved\""));
    assert!(!serialized.contains("iVBORw0KGgo"));
}

#[test]
fn chat_plan_keeps_scalar_tool_strings_unquoted() {
    let raw_data_url = large_image_data_url();
    let raw_plan = plan_chat_tool_output_media(Value::String(raw_data_url.clone())).unwrap();
    assert_eq!(raw_plan.tool_content, TOOL_RESULT_MEDIA_MOVED_MARKER);
    assert_eq!(raw_plan.media_parts[0]["image_url"]["url"], raw_data_url);

    let encoded = json!({
        "content": [{
            "type": "input_image",
            "image_url": raw_data_url
        }]
    })
    .to_string();
    let encoded_plan = plan_chat_tool_output_media(Value::String(encoded)).unwrap();
    assert!(encoded_plan.tool_content.starts_with('{'));
    assert!(encoded_plan
        .tool_content
        .contains(TOOL_RESULT_MEDIA_MOVED_MARKER));
    assert!(!encoded_plan.tool_content.starts_with('"'));
}

#[test]
fn chat_plan_clamps_residual_base64_inside_json_string_before_serializing() {
    let residual_base64 = "A".repeat(20_000);
    let encoded = json!({
        "content": [
            {
                "type": "input_image",
                "image_url": "data:image/png;base64,IMAGE_SENTINEL"
            },
            {
                "type": "video",
                "data": residual_base64
            }
        ]
    })
    .to_string();

    let plan = plan_chat_tool_output_media(Value::String(encoded)).unwrap();

    assert!(plan.tool_content.contains("[fyagent: omitted 20000 bytes]"));
    assert!(!plan.tool_content.contains(&"A".repeat(64)));
    assert!(!plan.tool_content.contains("IMAGE_SENTINEL"));
    assert_eq!(plan.media_parts.len(), 1);
}

#[test]
fn image_only_scope_ignores_file_and_audio() {
    let file = json!({"type": "input_file", "file_id": "file_1"});
    let audio = json!({
        "type": "input_audio",
        "input_audio": {"data": "YWJj", "format": "wav"}
    });

    assert!(!tool_output_contains_media(
        &file,
        ToolMediaScope::ImagesOnly
    ));
    assert!(!tool_output_contains_media(
        &audio,
        ToolMediaScope::ImagesOnly
    ));
    assert!(tool_output_contains_media(
        &file,
        ToolMediaScope::AllSupported
    ));
    assert!(tool_output_contains_media(
        &audio,
        ToolMediaScope::AllSupported
    ));
}

#[test]
fn clamp_preserves_long_text_but_removes_data_and_base64_payloads() {
    let long_text = format!(
        "{} with spaces and punctuation!",
        "ordinary text ".repeat(9000)
    );
    let data_url = large_image_data_url();
    let bytes = (0_u8..=255).cycle().take(18_000).collect::<Vec<_>>();
    let base64 = STANDARD.encode(bytes);
    let mut value = json!({
        "text": long_text,
        "data_url": data_url,
        "raw": base64
    });

    clamp_base64ish_strings(&mut value);

    assert_eq!(value["text"], long_text);
    assert!(value["data_url"]
        .as_str()
        .unwrap()
        .starts_with("[fyagent: omitted "));
    assert!(value["raw"]
        .as_str()
        .unwrap()
        .starts_with("[fyagent: omitted "));
}

#[test]
fn no_media_strip_is_byte_stable() {
    let mut value = json!({
        "content": [
            {"type": "text", "text": "hello"},
            {"type": "image", "name": "business metadata"}
        ]
    });
    let before = canonical_json_string(&value);
    let replacement = json!({"type": "text", "text": "moved"});
    let mut media = Vec::new();

    let replaced = strip_media_from_tool_value(
        &mut value,
        &mut media,
        ToolMediaScope::AllSupported,
        &replacement,
        "moved",
    );

    assert_eq!(replaced, 0);
    assert!(media.is_empty());
    assert_eq!(canonical_json_string(&value), before);
}
