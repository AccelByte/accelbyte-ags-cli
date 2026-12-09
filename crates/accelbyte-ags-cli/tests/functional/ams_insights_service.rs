//! Functional coverage for the bundled `ams-insights` service (spec service
//! `amsinsights`, backed by ams-insight-service).
//!
//! Every command here is generated from the bundled spec, so these tests pin
//! the surface a customer sees: which commands `ags describe` exposes, which
//! routes stay hidden, and how the generated commands behave against a
//! wiremock backend (path and query construction, JSON body forwarding, the
//! `next_offset` paging of the list commands, the list rows, and the
//! messages for the `status` and `settings` resources).

use serde_json::Value;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::cli_helpers::{ags_isolated, ags_with_base_url};

const SERVICE: &str = "ams-insights";
const ADMIN_PREFIX: &str = "/ams-insights/v1/admin/namespaces/test-ns";
const READ: &str = "ADMIN:NAMESPACE:{namespace}:AMS:INSIGHTS [READ]";
const UPDATE: &str = "ADMIN:NAMESPACE:{namespace}:AMS:INSIGHTS [UPDATE]";

/// Run `ags describe <args...>` and return the parsed envelope, failing with
/// stderr when the command does not succeed.
fn describe(args: &[&str]) -> Value {
    let mut full = vec!["describe"];
    full.extend_from_slice(args);
    let output = ags_isolated().args(&full).output().unwrap();
    assert!(
        output.status.success(),
        "`ags {}` failed: {}",
        full.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "describe output is not JSON ({e}):\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

/// Names of the children of a describe catalogue node.
fn child_names(envelope: &Value) -> Vec<String> {
    envelope["data"]["children"]
        .as_array()
        .expect("catalogue children array")
        .iter()
        .map(|c| c["name"].as_str().expect("child name").to_string())
        .collect()
}

/// Command builder pointed at a wiremock backend with a fake access token,
/// so no real auth is attempted.
fn cli(server: &MockServer) -> assert_cmd::Command {
    let mut cmd = ags_with_base_url(&server.uri());
    cmd.env("AGS_ACCESS_TOKEN", "fake-token");
    cmd
}

/// The customer-facing commands are listed, each with the admin route and the
/// permission the spec declares for it. A subset check: other commands may be
/// added without breaking this test.
#[test]
fn test_describe_lists_ams_insights_commands() {
    let expected: &[(&str, &str, &str, &str, &str)] = &[
        ("status", "get", "GET", "/status", READ),
        ("settings", "get", "GET", "/settings", READ),
        ("settings", "update", "PUT", "/settings", UPDATE),
        (
            "capture-guidance",
            "get",
            "GET",
            "/settings/capture-guidance",
            READ,
        ),
        ("captures", "list", "GET", "/captures", READ),
        ("captures", "get", "GET", "/captures/{captureId}", READ),
        (
            "captures",
            "get-overview",
            "GET",
            "/captures/{captureId}/overview",
            READ,
        ),
        (
            "captures",
            "query-memory",
            "GET",
            "/captures/{captureId}/memory",
            READ,
        ),
        (
            "captures",
            "query-cpu",
            "GET",
            "/captures/{captureId}/cpu",
            READ,
        ),
        (
            "captures",
            "query-assets",
            "GET",
            "/captures/{captureId}/assets",
            READ,
        ),
        ("images", "list", "GET", "/images", READ),
        ("images", "get", "GET", "/images/{imageId}", READ),
        (
            "images",
            "get-overview",
            "GET",
            "/images/{imageId}/overview",
            READ,
        ),
        (
            "images",
            "query-assets",
            "GET",
            "/images/{imageId}/assets",
            READ,
        ),
    ];

    let service = describe(&[SERVICE]);
    assert_eq!(service["kind"], "catalogue");
    assert_eq!(service["data"]["node_type"], "service");
    assert_eq!(service["data"]["name"], SERVICE);
    let resources = child_names(&service);

    for (resource, method_name, http_method, suffix, permission) in expected {
        assert!(
            resources.iter().any(|r| r == resource),
            "resource `{resource}` missing from `ags describe {SERVICE}`: {resources:?}"
        );
        let methods = child_names(&describe(&[SERVICE, resource]));
        assert!(
            methods.iter().any(|m| m == method_name),
            "method `{resource} {method_name}` missing: {methods:?}"
        );

        let command = describe(&[SERVICE, resource, method_name]);
        assert_eq!(command["kind"], "command");
        assert_eq!(command["data"]["default_scope"], "admin");
        let contract = &command["data"]["scopes"]["admin"]["contracts"]["v1"];
        assert_eq!(
            contract["http_method"], *http_method,
            "{resource} {method_name}"
        );
        assert_eq!(
            contract["path_template"],
            format!("/ams-insights/v1/admin/namespaces/{{namespace}}{suffix}"),
            "{resource} {method_name}"
        );
        assert_eq!(
            contract["permissions"],
            serde_json::json!([permission]),
            "{resource} {method_name} must carry its permission"
        );
    }
}

/// The capture report redirect and the health and readiness probes are
/// marked `internal` in the spec and must not become commands: the report
/// route answers only with a 302 the CLI does not follow, and the probes are
/// for the deployment, not for customers.
#[test]
fn test_describe_hides_report_and_health_operations() {
    let service = describe(&[SERVICE]);
    let resources = child_names(&service);
    assert!(
        !resources.iter().any(|r| r == "internal"),
        "the `internal` resource must not be exposed: {resources:?}"
    );

    let mut contracts_checked = 0;
    for resource in &resources {
        for method_name in child_names(&describe(&[SERVICE, resource])) {
            let command = describe(&[SERVICE, resource, &method_name]);
            let scopes = command["data"]["scopes"]
                .as_object()
                .expect("scopes object");
            for (scope, scope_body) in scopes {
                let contracts = scope_body["contracts"]
                    .as_object()
                    .expect("contracts object");
                for (version, contract) in contracts {
                    let template = contract["path_template"].as_str().expect("path_template");
                    for hidden in ["/reports/{reportName}", "/healthz", "/readyz"] {
                        assert!(
                            !template.ends_with(hidden),
                            "{resource} {method_name} ({scope} {version}) maps to a hidden route: {template}"
                        );
                    }
                    contracts_checked += 1;
                }
            }
        }
    }
    assert!(
        contracts_checked > 0,
        "no command contracts were walked; the hidden-route guard would silently pass"
    );
}

/// `status get` substitutes the namespace into the admin status path and
/// prints the response body.
#[tokio::test]
async fn test_status_get_sends_namespace_path() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/status")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "enabled": true,
            "captures": {"total": 7, "ready": 5, "processing": 1, "partial": 0, "failed": 1, "not_found": 0},
            "images": {"total": 2, "ready": 2, "processing": 0, "partial": 0, "failed": 0, "not_found": 0},
            "limits": null
        })))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "status",
            "get",
            "--namespace",
            "test-ns",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(requests.len(), 1, "exactly one request: {requests:?}");
    assert_eq!(requests[0].method.as_str(), "GET");
    assert_eq!(requests[0].url.path(), format!("{ADMIN_PREFIX}/status"));

    let body: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}):\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(body["captures"]["total"], 7);
}

/// The `status` and `minPeakMb` query parameters of `captures list` are
/// exposed as flags, and the values given on them are sent as query
/// parameters under their wire names. The flag names are read from
/// `ags describe` before use, so a renamed flag fails here first.
#[tokio::test]
async fn test_captures_list_passes_filters_as_query() {
    let command = describe(&[SERVICE, "captures", "list"]);
    let query_flags: Vec<&str> = command["data"]["scopes"]["admin"]["contracts"]["v1"]
        ["parameters"]
        .as_array()
        .expect("parameters array")
        .iter()
        .filter(|p| p["location"] == "query")
        .map(|p| p["name"].as_str().expect("parameter name"))
        .collect();
    for flag in ["status", "min-peak-mb"] {
        assert!(
            query_flags.contains(&flag),
            "`captures list` must expose the query flag `--{flag}`: {query_flags:?}"
        );
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/captures")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "captures": [],
            "limit": 20,
            "offset": 0,
            "untrusted": []
        })))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "captures",
            "list",
            "--namespace",
            "test-ns",
            "--status",
            "failed",
            "--min-peak-mb",
            "512.5",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(requests.len(), 1, "exactly one request: {requests:?}");
    let request = &requests[0];
    assert_eq!(request.url.path(), format!("{ADMIN_PREFIX}/captures"));
    let query: Vec<(String, String)> = request
        .url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(
        query.contains(&("status".to_string(), "failed".to_string())),
        "`status` must be sent as a query parameter: {query:?}"
    );
    assert!(
        query.contains(&("minPeakMb".to_string(), "512.5".to_string())),
        "`minPeakMb` must be sent as a query parameter: {query:?}"
    );
}

/// `captures query-assets` substitutes the capture id into the assets path,
/// sends the required `mode` as a query parameter, and prints the response
/// body. The flag names are read from `ags describe` before use, so a renamed
/// flag fails here first.
#[tokio::test]
async fn test_captures_query_assets_sends_capture_path_and_mode() {
    const CAPTURE_ID: &str = "cap_0b9f6c1e-2d4a-4c8e-9f3a-5e7d1c2b3a40";
    let command = describe(&[SERVICE, "captures", "query-assets"]);
    let parameters = command["data"]["scopes"]["admin"]["contracts"]["v1"]["parameters"]
        .as_array()
        .expect("parameters array");
    let flag = |name: &str| {
        parameters
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("`captures query-assets` must expose `--{name}`"))
    };
    assert_eq!(flag("capture-id")["location"], "path");
    assert_eq!(flag("mode")["location"], "query");
    assert_eq!(flag("mode")["required"], true);

    let assets_path = format!("{ADMIN_PREFIX}/captures/{CAPTURE_ID}/assets");
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(assets_path.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "ready",
            "subject": {"type": "trace", "id": CAPTURE_ID, "parser_version": "uetools-0.2.0"},
            "warnings": [],
            "truncated": false,
            "untrusted": [],
            "data": {"assets": [{"name": "/Game/Maps/Arena", "serialized_mb": 12.5}]}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "captures",
            "query-assets",
            "--namespace",
            "test-ns",
            "--capture-id",
            CAPTURE_ID,
            "--mode",
            "asset_loading",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(requests.len(), 1, "exactly one request: {requests:?}");
    let request = &requests[0];
    assert_eq!(request.method.as_str(), "GET");
    assert_eq!(request.url.path(), assets_path);
    let query: Vec<(String, String)> = request
        .url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(
        query.contains(&("mode".to_string(), "asset_loading".to_string())),
        "`mode` must be sent as a query parameter: {query:?}"
    );

    let body: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}):\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    assert_eq!(body["data"]["assets"][0]["name"], "/Game/Maps/Arena");
}

/// `settings update --json` sends the given body with PUT: the request body
/// parses to the same JSON value as the `--json` argument. The argument is
/// pretty-printed on purpose, so the check compares values, not bytes.
#[tokio::test]
async fn test_settings_update_sends_json_body() {
    const BODY: &str = "{\n  \"enabled\": false\n}";
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!("{ADMIN_PREFIX}/settings")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"enabled": false})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "settings",
            "update",
            "--namespace",
            "test-ns",
            "--json",
            BODY,
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(requests.len(), 1, "exactly one request: {requests:?}");
    let request = &requests[0];
    assert_eq!(request.method.as_str(), "PUT");
    assert_eq!(request.url.path(), format!("{ADMIN_PREFIX}/settings"));
    let sent: Value = serde_json::from_slice(&request.body).unwrap_or_else(|e| {
        panic!(
            "request body is not JSON ({e}): {}",
            String::from_utf8_lossy(&request.body)
        )
    });
    let given: Value = serde_json::from_str(BODY).expect("BODY is JSON");
    assert_eq!(sent, given);
}

/// `settings update` reports "Updated settings": `settings` is one object,
/// so the success line must not singularize it to "setting".
#[tokio::test]
async fn test_settings_update_reports_updated_settings() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!("{ADMIN_PREFIX}/settings")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"enabled": true})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "settings",
            "update",
            "--namespace",
            "test-ns",
            "--json",
            r#"{"enabled":true}"#,
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let all_output = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        all_output.lines().any(|l| l.ends_with("Updated settings")),
        "expected an \"Updated settings\" line:\n{all_output}"
    );
}

/// A 404 on `status get` ends with the API-error exit code (3, per the exit
/// code table in cli-reference.md) and a headline that names the whole word
/// "Status": the not-found headline singularizes the resource name, and
/// `status` is not a plural. The spec lists no 404 for this route; a 404 can
/// still come from the gateway, for example on a deployment without it. Only
/// the headline and the exit code are checked, so the generic hint lines can
/// change without breaking this service's test.
#[tokio::test]
async fn test_status_not_found_headline_names_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/status")))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([SERVICE, "status", "get", "--namespace", "test-ns"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        stderr.lines().next(),
        Some("\u{2715} Status not found"),
        "stderr: {stderr}"
    );
}

/// One capture in the shape the spec's `api.CaptureItem` requires.
fn capture_item(capture_id: &str) -> Value {
    serde_json::json!({
        "capture_id": capture_id,
        "captured_at": "2026-12-01T10:00:00Z",
        "ds_id": "ds-1",
        "duration_s": 42.5,
        "error_code": null,
        "finished_at": "2026-12-01T10:05:00Z",
        "fleet_id": "fleet-1",
        "headline": null,
        "image_id": "img-1",
        "peak_mb": 812.5,
        "size_mb": 12.0,
        "started_at": "2026-12-01T10:01:00Z",
        "status": "ready",
        "trigger": {"reason": "budget_exceeded", "metric_mb": 812.5, "budget_mb": 512}
    })
}

/// One image in the shape the spec's `api.ImageItem` requires.
fn image_item(image_id: &str) -> Value {
    serde_json::json!({
        "image_id": image_id,
        "build_config": "development",
        "can_capture": true,
        "capture_sdk_version": "1.2.0",
        "container_count": 1,
        "engine": "unreal",
        "error_code": null,
        "finished_at": "2026-12-01T09:05:00Z",
        "package_count": 120,
        "parser_version": "uetools-0.2.0",
        "readiness": [],
        "readiness_note": null,
        "started_at": "2026-12-01T09:00:00Z",
        "status": "ready",
        "target_arch": "x86_64",
        "total_mb": 2048.5
    })
}

/// One list page in the shape of `api.CaptureListBody` / `api.ImageListBody`:
/// the rows under `array_key`, and `next_offset` only when there is a next page.
fn list_page(array_key: &str, items: Vec<Value>, offset: u64, next: Option<u64>) -> Value {
    let mut page = serde_json::json!({
        array_key: items,
        "limit": 1,
        "offset": offset,
        "untrusted": []
    });
    if let Some(next) = next {
        page["next_offset"] = serde_json::json!(next);
    }
    page
}

/// `<resource> list --page-all` follows `next_offset`: the second request
/// asks for `offset=<next_offset>` with the same `limit`, and the printed
/// body holds the rows of both pages under the same array key.
async fn assert_page_all_follows_next_offset(
    resource: &str,
    array_key: &str,
    id_key: &str,
    item: fn(&str) -> Value,
) {
    let list_path = format!("{ADMIN_PREFIX}/{resource}");
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(list_path.clone()))
        .and(query_param("offset", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list_page(
            array_key,
            vec![item("second")],
            1,
            None,
        )))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(list_path.clone()))
        .respond_with(ResponseTemplate::new(200).set_body_json(list_page(
            array_key,
            vec![item("first")],
            0,
            Some(1),
        )))
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            resource,
            "list",
            "--namespace",
            "test-ns",
            "--limit",
            "1",
            "--page-all",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(
        requests.len(),
        2,
        "`{resource} list --page-all` must fetch both pages: {requests:?}"
    );
    let second_query: Vec<(String, String)> = requests[1]
        .url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(
        second_query.contains(&("offset".to_string(), "1".to_string())),
        "the second request must ask for offset=1: {second_query:?}"
    );
    assert!(
        second_query.contains(&("limit".to_string(), "1".to_string())),
        "the second request must keep limit=1: {second_query:?}"
    );

    let body: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}):\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    });
    let ids: Vec<&str> = body[array_key]
        .as_array()
        .unwrap_or_else(|| panic!("`{array_key}` array in: {body}"))
        .iter()
        .map(|row| row[id_key].as_str().expect("row id"))
        .collect();
    assert_eq!(ids, ["first", "second"]);
    assert!(
        body.get("next_offset").is_none(),
        "the merged body must not point at a further page: {body}"
    );
}

#[tokio::test]
async fn test_captures_list_page_all_follows_next_offset() {
    assert_page_all_follows_next_offset("captures", "captures", "capture_id", capture_item).await;
}

#[tokio::test]
async fn test_images_list_page_all_follows_next_offset() {
    assert_page_all_follows_next_offset("images", "images", "image_id", image_item).await;
}

/// The default (human) output of `<resource> list` shows one row per item
/// with its id, not only an item count.
async fn assert_list_shows_ids(resource: &str, array_key: &str, item: fn(&str) -> Value) {
    const FIRST: &str = "row-id-0001";
    const SECOND: &str = "row-id-0002";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/{resource}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(list_page(
            array_key,
            vec![item(FIRST), item(SECOND)],
            0,
            Some(2),
        )))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([SERVICE, resource, "list", "--namespace", "test-ns"])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for id in [FIRST, SECOND] {
        assert!(
            stdout.contains(id),
            "`{resource} list` must print the id {id}:\n{stdout}"
        );
    }
    // The page carries `next_offset`, so the list offers the remaining pages.
    let all_output = format!("{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        all_output.contains("--page-all"),
        "`{resource} list` must offer --page-all when a next page exists:\n{all_output}"
    );
}

#[tokio::test]
async fn test_captures_list_shows_capture_ids() {
    assert_list_shows_ids("captures", "captures", capture_item).await;
}

#[tokio::test]
async fn test_images_list_shows_image_ids() {
    assert_list_shows_ids("images", "images", image_item).await;
}
