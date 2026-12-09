//! Functional coverage for the bundled `crash-reporting` service (spec
//! service `crashreporting`, backed by adt-core-service).
//!
//! Every command here is generated from the bundled spec, so these tests pin
//! the surface a customer sees: which commands `ags describe` exposes, which
//! routes stay hidden, and how the generated commands behave against a
//! wiremock backend (text log download, JSON body forwarding, 429 rendering).

use serde_json::Value;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common::cli_helpers::{ags_isolated, ags_with_base_url};

const SERVICE: &str = "crash-reporting";
const ADMIN_PREFIX: &str = "/adt-core/v1/admin/namespaces/test-ns";
const LOG_BODY: &str = "Fatal error: access violation\n  at Game::Tick() line 42\n";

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

async fn start_log_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/crashes/crash-1/log")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/plain; charset=utf-8")
                .set_body_string(LOG_BODY),
        )
        .expect(1)
        .mount(&server)
        .await;
    server
}

fn download_log_args() -> Vec<&'static str> {
    vec![
        SERVICE,
        "crashes",
        "download-log",
        "--namespace",
        "test-ns",
        "--crash-id",
        "crash-1",
    ]
}

/// The customer-facing commands are listed, each with the admin route and the
/// permission the spec declares for it. A subset check: other commands may be
/// added without breaking this test.
#[test]
fn describe_lists_customer_crash_reporting_commands() {
    let expected: &[(&str, &str, &str, &str, &str)] = &[
        (
            "crash-groups",
            "list",
            "GET",
            "/crash-groups",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "crashes",
            "get",
            "GET",
            "/crashes/{crashId}",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "crashes",
            "download-log",
            "GET",
            "/crashes/{crashId}/log",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "settings",
            "get",
            "GET",
            "/settings",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "settings",
            "update",
            "PUT",
            "/settings",
            "ADMIN:NAMESPACE:{namespace}:ADT [UPDATE]",
        ),
        (
            "crash-usage",
            "get",
            "GET",
            "/crash-usage",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "sessions",
            "search",
            "GET",
            "/sessions",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "fps-drops",
            "list",
            "GET",
            "/fps-drops",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "fps-drops",
            "get",
            "GET",
            "/fps-drops/{fpsDropId}",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "fps-drop-usage",
            "get",
            "GET",
            "/fps-drop-usage",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
        ),
        (
            "sessions",
            "list-fps-drops",
            "GET",
            "/sessions/{sessionId}/fps-drops",
            "ADMIN:NAMESPACE:{namespace}:ADT [READ]",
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
            format!("/adt-core/v1/admin/namespaces/{{namespace}}{suffix}"),
            "{resource} {method_name}"
        );
        assert_eq!(
            contract["permissions"],
            serde_json::json!([permission]),
            "{resource} {method_name} must carry its permission"
        );
    }
}

/// The SDK upload routes under /v1/public/ (crash, profiler and FPS drop
/// uploads) and the crash-limit routes are marked `internal` in the spec and
/// must not become commands.
#[test]
fn describe_hides_public_and_limit_operations() {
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
                    assert!(
                        !template.contains("/v1/public/"),
                        "{resource} {method_name} ({scope} {version}) maps to a public route: {template}"
                    );
                    assert!(
                        !template.contains("/crash-limit"),
                        "{resource} {method_name} ({scope} {version}) maps to a crash-limit route: {template}"
                    );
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

/// Without `--output`, a text/plain log body is printed to stdout followed by
/// the line terminator every human text rendering ends with.
#[tokio::test]
async fn download_log_prints_body_without_output_flag() {
    let server = start_log_server().await;

    let output = cli(&server).args(download_log_args()).output().unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{LOG_BODY}\n")
    );
}

/// With `--output <file>`, the file holds exactly the bytes the server sent
/// and nothing is printed to stdout.
#[tokio::test]
async fn download_log_writes_exact_bytes_with_output_flag() {
    let server = start_log_server().await;
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("crash-1.log");

    let mut args = download_log_args();
    args.extend(["--output", out.to_str().unwrap()]);
    let output = cli(&server).args(args).output().unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&out).unwrap(), LOG_BODY.as_bytes());
    assert!(
        output.stdout.is_empty(),
        "stdout must stay empty when --output names a file: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// `settings update --json` sends the given body with PUT, byte for byte.
#[tokio::test]
async fn settings_update_sends_json_body_unchanged() {
    const BODY: &str = r#"{"crash_reporting_enabled":false}"#;
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(format!("{ADMIN_PREFIX}/settings")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"crash_reporting_enabled": false})),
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
    assert_eq!(String::from_utf8_lossy(&request.body), BODY);
}

/// A 429 from a visible route ends with the API-error exit code (3, per the
/// exit code table in cli-reference.md) and a message whose reason is the
/// server's own. The CLI does not read `Retry-After` today: the generic 429
/// suggestion is printed and the header value does not appear. (The spec
/// documents the monthly-limit 429 only on the hidden upload routes; the mock
/// reuses that message to pin how any 429 body is rendered.)
#[tokio::test]
async fn crash_usage_429_renders_generic_retry_hint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/crash-usage")))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("content-type", "application/json")
                .insert_header("Retry-After", "3600")
                .set_body_string(
                    r#"{"errorCode":1200302405,"errorMessage":"monthly crash limit reached"}"#,
                ),
        )
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([SERVICE, "crash-usage", "get", "--namespace", "test-ns"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "\u{2715} Too many requests\n    \
         Reason: monthly crash limit reached\n    \
         Detail: Error code 1200302405\n\
         \u{2192} Fix: Wait a moment and retry.\n"
    );
}

/// `data-deletions create` queues an irreversible bulk delete with no cancel
/// route, so it asks for confirmation although its name is just `create`.
/// Without `--yes` and with `--no-input` it must send nothing.
#[tokio::test]
async fn data_deletions_create_without_yes_sends_no_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ADMIN_PREFIX}/data-deletions")))
        .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({"id": "job-1"})))
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "data-deletions",
            "create",
            "--namespace",
            "test-ns",
            "--json",
            r#"{"from":"2026-01-01T00:00:00Z","to":"2026-02-01T00:00:00Z"}"#,
            "--no-input",
        ])
        .output()
        .unwrap();

    assert!(!output.status.success(), "must refuse without --yes");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("confirmation is required"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let requests = server.received_requests().await.expect("request recording");
    assert!(requests.is_empty(), "no request may be sent: {requests:?}");
}

/// The same command with `--yes` sends exactly one POST.
#[tokio::test]
async fn data_deletions_create_with_yes_sends_one_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{ADMIN_PREFIX}/data-deletions")))
        .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({"id": "job-1"})))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "data-deletions",
            "create",
            "--namespace",
            "test-ns",
            "--json",
            r#"{"from":"2026-01-01T00:00:00Z","to":"2026-02-01T00:00:00Z"}"#,
            "--no-input",
            "--yes",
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
}

/// The spec says `limit` defaults to 20, so `--page-all` must step the offset
/// by 20 and collect all 45 rows, not stop after the first page.
#[tokio::test]
async fn sessions_search_page_all_steps_by_the_documented_default() {
    let server = MockServer::start().await;
    for (offset, rows, next) in [(0, 20, "n"), (20, 20, "n"), (40, 5, "")] {
        let data: Vec<Value> = (offset..offset + rows)
            .map(|i| serde_json::json!({"id": format!("s-{i}")}))
            .collect();
        Mock::given(method("GET"))
            .and(path(format!("{ADMIN_PREFIX}/sessions")))
            .and(query_param("offset", offset.to_string()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": data, "paging": {"next": next}})),
            )
            .mount(&server)
            .await;
    }

    let output = cli(&server)
        .args([
            SERVICE,
            "sessions",
            "search",
            "--namespace",
            "test-ns",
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
    let text = String::from_utf8(output.stdout).unwrap();
    for i in [0, 19, 20, 39, 40, 44] {
        assert!(
            text.contains(&format!("s-{i}\"")),
            "row s-{i} missing: {text}"
        );
    }
}

/// `fps-drops list` documents the same default `limit` of 20, so `--page-all`
/// steps the offset by 20, and a filter flag is sent on every page.
#[tokio::test]
async fn fps_drops_list_page_all_steps_by_the_documented_default_and_keeps_filters() {
    let server = MockServer::start().await;
    for (offset, rows, next) in [(0, 20, "n"), (20, 7, "")] {
        let data: Vec<Value> = (offset..offset + rows)
            .map(|i| serde_json::json!({"id": format!("fd-{i}")}))
            .collect();
        Mock::given(method("GET"))
            .and(path(format!("{ADMIN_PREFIX}/fps-drops")))
            .and(query_param("offset", offset.to_string()))
            .and(query_param("platform", "Windows"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"data": data, "paging": {"next": next}, "total": 27}),
            ))
            .expect(1)
            .mount(&server)
            .await;
    }

    let output = cli(&server)
        .args([
            SERVICE,
            "fps-drops",
            "list",
            "--namespace",
            "test-ns",
            "--platform",
            "Windows",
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
    let text = String::from_utf8(output.stdout).unwrap();
    for i in [0, 19, 20, 26] {
        assert!(
            text.contains(&format!("fd-{i}\"")),
            "row fd-{i} missing: {text}"
        );
    }
}

/// `fps-drops get` puts the ID into the path and prints the drop as returned.
#[tokio::test]
async fn fps_drops_get_requests_the_drop_by_id() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{ADMIN_PREFIX}/fps-drops/fd-1")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "fd-1",
            "cause_kind": "function",
            "likely_cause": "UWorld::Tick"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let output = cli(&server)
        .args([
            SERVICE,
            "fps-drops",
            "get",
            "--namespace",
            "test-ns",
            "--fps-drop-id",
            "fd-1",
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
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("UWorld::Tick"), "drop body missing: {text}");
}
