//! Bespoke columns for `ags ams-insights captures list` and
//! `ags ams-insights images list`.
//!
//! Both responses keep their rows in a named array (`captures`, `images`)
//! next to the paging scalars (`limit`, `offset`, `next_offset`) and the
//! `untrusted` path list. The generic shaper reads that as one object and
//! prints only "Captures: N items", so the rows and their ids would be lost.

use ags_protocol::result::{CommandResult, FieldValue, PageInfo};
use serde_json::{Map, Value};

use crate::support::time::format_rfc3339_human;

pub(super) const CAPTURES_OPERATION_ID: &str = "ams-insights/admin/captures/v1/list";
pub(super) const IMAGES_OPERATION_ID: &str = "ams-insights/admin/images/v1/list";

pub(super) fn shape_captures(body: &Value) -> Option<CommandResult> {
    let result = super::fixed_columns_from_array(
        body,
        "captures",
        "captures",
        &[
            ("ID", |c| super::text_field(c.get("capture_id"))),
            ("Captured At", |c| time_field(c.get("captured_at"))),
            ("Status", |c| super::text_field(c.get("status"))),
            ("Peak MB", |c| super::text_field(c.get("peak_mb"))),
            ("Trigger", |c| {
                super::text_field(c.get("trigger").and_then(|t| t.get("reason")))
            }),
            ("Image ID", |c| super::text_field(c.get("image_id"))),
        ],
    )?;
    Some(with_next_page_hint(result, body))
}

pub(super) fn shape_images(body: &Value) -> Option<CommandResult> {
    let result = super::fixed_columns_from_array(
        body,
        "images",
        "images",
        &[
            ("ID", |i| super::text_field(i.get("image_id"))),
            ("Engine", |i| super::text_field(i.get("engine"))),
            ("Status", |i| super::text_field(i.get("status"))),
            ("Can Capture", can_capture),
            ("Total MB", |i| super::text_field(i.get("total_mb"))),
        ],
    )?;
    Some(with_next_page_hint(result, body))
}

/// Mark the collection as having more pages when the body carries a
/// `next_offset`, so the list footer offers `--page-all`.
fn with_next_page_hint(result: CommandResult, body: &Value) -> CommandResult {
    match result {
        CommandResult::Collection(mut collection) => {
            collection.page_info = Some(PageInfo {
                current_page: 1,
                total_pages: None,
                total_items: None,
                has_next: body.get("next_offset").is_some_and(Value::is_u64),
            });
            CommandResult::Collection(collection)
        }
        other => other,
    }
}

/// An RFC 3339 time in the CLI's human form, `—` when missing or null.
fn time_field(value: Option<&Value>) -> FieldValue {
    match value.and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(raw) => FieldValue::Text(format_rfc3339_human(raw)),
        None => super::text_field(None),
    }
}

/// `can_capture` is true, false, or null when the readiness checks have not
/// run; show yes, no or `—`.
fn can_capture(image: &Map<String, Value>) -> FieldValue {
    match image.get("can_capture").and_then(Value::as_bool) {
        Some(true) => FieldValue::Text("yes".to_string()),
        Some(false) => FieldValue::Text("no".to_string()),
        None => super::text_field(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collection(result: Option<CommandResult>) -> ags_protocol::result::CollectionResult {
        match result.expect("body matches shape") {
            CommandResult::Collection(collection) => collection,
            other => panic!("expected Collection, got {other:?}"),
        }
    }

    fn text(s: &str) -> FieldValue {
        FieldValue::Text(s.to_string())
    }

    #[test]
    fn test_captures_list_shows_one_row_per_capture_with_its_id() {
        let body = json!({
            "captures": [{
                "capture_id": "cap_1",
                "captured_at": "2026-12-01T10:00:00Z",
                "status": "ready",
                "peak_mb": 812.5,
                "trigger": {"reason": "budget_exceeded", "metric_mb": 812.5, "budget_mb": 512},
                "image_id": "img-1"
            }, {
                "capture_id": "cap_2",
                "captured_at": null,
                "status": "processing",
                "peak_mb": null,
                "trigger": null,
                "image_id": null
            }],
            "limit": 20,
            "offset": 0,
            "untrusted": ["captures[].trigger.reason"]
        });
        let collection = collection(shape_captures(&body));
        let labels: Vec<&str> = collection
            .columns
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "ID",
                "Captured At",
                "Status",
                "Peak MB",
                "Trigger",
                "Image ID"
            ]
        );
        assert_eq!(
            collection.rows[0].cells,
            vec![
                text("cap_1"),
                text("Dec 1, 2026, 10:00:00 UTC"),
                text("ready"),
                text("812.5"),
                text("budget_exceeded"),
                text("img-1"),
            ]
        );
        assert_eq!(
            collection.rows[1].cells,
            vec![
                text("cap_2"),
                text("—"),
                text("processing"),
                text("—"),
                text("—"),
                text("—"),
            ]
        );
        assert_eq!(collection.page_info.map(|p| p.has_next), Some(false));
    }

    #[test]
    fn test_images_list_shows_one_row_per_image_with_its_id() {
        let body = json!({
            "images": [
                {"image_id": "img-1", "engine": "unreal", "status": "ready", "can_capture": true, "total_mb": 2048.5},
                {"image_id": "img-2", "engine": "unity", "status": "failed", "can_capture": false, "total_mb": 10},
                {"image_id": "img-3", "engine": null, "status": "processing", "can_capture": null, "total_mb": null}
            ],
            "limit": 20,
            "offset": 0,
            "next_offset": 20,
            "untrusted": []
        });
        let collection = collection(shape_images(&body));
        let labels: Vec<&str> = collection
            .columns
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(
            labels,
            ["ID", "Engine", "Status", "Can Capture", "Total MB"]
        );
        assert_eq!(
            collection.rows[0].cells,
            vec![
                text("img-1"),
                text("unreal"),
                text("ready"),
                text("yes"),
                text("2048.5")
            ]
        );
        assert_eq!(collection.rows[1].cells[3], text("no"));
        assert_eq!(
            collection.rows[2].cells,
            vec![
                text("img-3"),
                text("—"),
                text("processing"),
                text("—"),
                text("—")
            ]
        );
        assert_eq!(collection.page_info.map(|p| p.has_next), Some(true));
    }

    #[test]
    fn test_body_without_the_rows_array_falls_back_to_the_generic_shaper() {
        assert!(shape_captures(&json!({"unexpected": true})).is_none());
        assert!(shape_images(&json!({"captures": []})).is_none());
    }
}
