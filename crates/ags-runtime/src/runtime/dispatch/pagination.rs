//! Automatic pagination: fetch multiple pages and merge results.

use serde_json::{json, Value};

use crate::runtime::dispatch::http::{HttpBody, HttpClient, HttpRequest, HttpResponse};
use crate::support::strings::pluralize;
use ags_protocol::catalogue::{HttpMethod, OperationSchema, ParameterLocation};
use ags_protocol::error::{RuntimeError, RuntimeErrorKind};
use ags_protocol::event::{ProgressEvent, ProgressSink};

/// Hard cap on pages to prevent runaway requests
const HARD_PAGE_CAP: u64 = 100;

/// Assumed page size when a request carries no explicit `limit` query param.
const DEFAULT_PAGE_SIZE: u64 = 100;

// ── Public entry point ──

/// Fetch all pages of a paginated response and merge results.
///
/// Takes the already-fetched first page. If it has a next cursor and the operation
/// supports pagination, fetches subsequent pages and merges all data arrays.
/// Returns the original response unchanged if not paginated.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_all_pages(
    client: &dyn HttpClient,
    resolved_url: &str,
    token: &str,
    operation: &OperationSchema,
    initial_response: Value,
    initial_query_params: &[(String, String)],
    page_limit: u64,
    sink: &mut dyn ProgressSink,
) -> Result<Value, RuntimeError> {
    let next_cursor = match extract_next_cursor(&initial_response) {
        Some(cursor) => cursor,
        None => {
            return match next_offset_envelope(&initial_response, operation) {
                Some((items_key, next_offset)) => {
                    follow_next_offset(
                        client,
                        resolved_url,
                        token,
                        initial_response,
                        initial_query_params,
                        page_limit,
                        sink,
                        &items_key,
                        next_offset,
                    )
                    .await
                }
                None => Ok(initial_response),
            };
        }
    };

    let strategy = match detect_strategy(operation) {
        Some(s) => s,
        None => return Ok(initial_response),
    };

    let first_page_items = extract_data_array(&initial_response)
        .cloned()
        .unwrap_or_default();
    let first_page_paging = initial_response.get("paging").cloned().unwrap_or(json!({}));
    let page_size = page_size_from_query(operation, initial_query_params);

    paginate_loop(
        client,
        resolved_url,
        token,
        &strategy,
        initial_query_params,
        page_size,
        page_limit,
        sink,
        next_cursor,
        first_page_items,
        first_page_paging,
    )
    .await
}

/// Like `fetch_all_pages`, but merges the array found at a single-segment
/// `items_path` (`$.<key>`) instead of the hardcoded `data` key, and writes the
/// merged array back into the response envelope so sibling keys (`paging`, etc.)
/// survive. Used by the dynamic-enum option resolver whose list endpoints use
/// arrays like `$.images` / `$.availableInstanceTypes`. A non-single-segment
/// `items_path` (or an un-paginated / un-cursored response) returns the first
/// page unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_all_pages_at_path(
    client: &dyn HttpClient,
    resolved_url: &str,
    token: &str,
    operation: &OperationSchema,
    initial_response: Value,
    initial_query_params: &[(String, String)],
    page_limit: u64,
    items_path: &str,
    // `+ Send`: this fn is awaited inside an off-thread `Handle::spawn` task by
    // the dynamic-enum option resolver, so the held sink must be `Send`. Callers
    // pass `Send` sinks (`NullProgressSink`/test sinks); the shared
    // `fetch_all_pages`/`paginate_loop` path keeps the plain non-`Send` sink.
    sink: &mut (dyn ProgressSink + Send),
) -> Result<Value, RuntimeError> {
    // Only a single-segment `$.<key>` path can be merged generically.
    let Some(key) = items_path
        .strip_prefix("$.")
        .filter(|k| !k.is_empty() && !k.contains(['.', '[']))
    else {
        return Ok(initial_response);
    };

    let next_cursor = match extract_next_cursor(&initial_response) {
        Some(cursor) => cursor,
        None => return Ok(initial_response),
    };
    let strategy = match detect_strategy(operation) {
        Some(s) => s,
        None => return Ok(initial_response),
    };

    let mut all_items: Vec<Value> = initial_response
        .get(key)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let page_size = options_page_size(operation, initial_query_params);
    let effective_limit = effective_page_limit(page_limit);
    let mut current_cursor = next_cursor;
    let mut pages_fetched: u64 = 1;
    let mut last_response = initial_response;

    loop {
        if pages_fetched >= effective_limit {
            sink.on_event(ProgressEvent::Message {
                text: limit_message_text(page_limit, pages_fetched, all_items.len()),
            });
            break;
        }
        let next_page_number = pages_fetched + 1;
        sink.on_event(ProgressEvent::Page {
            current: next_page_number as usize,
            total: None,
        });
        let next_query = build_next_query(
            initial_query_params,
            &strategy,
            &current_cursor,
            pages_fetched,
            page_size,
        );
        let page_response =
            fetch_next_page(client, resolved_url, token, &next_query, next_page_number).await?;

        match page_response.get(key).and_then(|v| v.as_array()) {
            Some(items) if !items.is_empty() => all_items.extend(items.clone()),
            _ => break,
        }
        last_response = page_response;
        pages_fetched += 1;

        match extract_next_cursor(&last_response) {
            Some(cursor) => current_cursor = cursor,
            None => break,
        }
    }

    if let Some(obj) = last_response.as_object_mut() {
        obj.insert(key.to_string(), Value::Array(all_items));
    }
    Ok(last_response)
}

// ── `next_offset` envelopes ──

/// Operations whose list responses page with a top-level `next_offset`, each
/// with the key of the array that holds its rows. Only these take the
/// `next_offset` path: it is opted into per operation, like `shape_overrides`,
/// so a new service whose response happens to have the same shape is not paged
/// this way by accident, and the rows key is stated, not guessed.
const NEXT_OFFSET_OPERATIONS: &[(&str, &str)] = &[
    ("ams-insights/admin/captures/v1/list", "captures"),
    ("ams-insights/admin/images/v1/list", "images"),
];

/// Recognize a response that pages with a top-level `next_offset` instead of
/// `paging.next`, and keeps its rows in one named array, for example
/// `{"captures": [...], "offset": 0, "limit": 20, "next_offset": 20,
/// "untrusted": [...]}` (ams-insights `captures list` and `images list`).
///
/// Returns the key of the rows array and the next offset, or `None` when the
/// response is not such a page: an operation not in [`NEXT_OFFSET_OPERATIONS`],
/// no integer `next_offset`, an operation without an `offset` query parameter,
/// or no array under the operation's rows key. The rows array may be empty: a
/// filtered page can come back with no rows and still point at the next one.
fn next_offset_envelope(response: &Value, operation: &OperationSchema) -> Option<(String, u64)> {
    let (_, items_key) = NEXT_OFFSET_OPERATIONS
        .iter()
        .find(|(operation_id, _)| *operation_id == operation.id.as_str())?;
    let next_offset = extract_next_offset(response)?;
    let is_offset_supported = operation
        .parameters
        .iter()
        .any(|p| p.name == "offset" && p.location == ParameterLocation::Query);
    if !is_offset_supported {
        return None;
    }
    response.get(*items_key)?.as_array()?;
    Some((items_key.to_string(), next_offset))
}

/// The top-level `next_offset` of a response, when it is a whole number.
fn extract_next_offset(response: &Value) -> Option<u64> {
    response.get("next_offset").and_then(Value::as_u64)
}

/// Fetch the pages after a `next_offset` first page and merge their rows.
///
/// Each request repeats the caller's query with `offset` set to the
/// `next_offset` the previous page returned, so the server decides where the
/// next page starts. The result is the last page fetched, with:
/// - `items_key` holding the rows of every page, in order;
/// - `offset` set back to the first page's value;
/// - `untrusted` holding the paths of every page, without repeats;
/// - `next_offset` only when the page limit stopped the loop with pages left.
///
/// A page with no rows does not end the loop: only a missing `next_offset`
/// does. A `next_offset` that does not move past the page it came from stops
/// the loop with a message instead of requesting the same page again, and is
/// not kept, so the output does not offer a next page that cannot be fetched.
#[allow(clippy::too_many_arguments)]
async fn follow_next_offset(
    client: &dyn HttpClient,
    resolved_url: &str,
    token: &str,
    initial_response: Value,
    base_query: &[(String, String)],
    page_limit: u64,
    sink: &mut dyn ProgressSink,
    items_key: &str,
    first_next_offset: u64,
) -> Result<Value, RuntimeError> {
    let effective_limit = effective_page_limit(page_limit);
    let first_offset = initial_response.get("offset").cloned();
    let mut last_offset = initial_response
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut all_items: Vec<Value> = initial_response
        .get(items_key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut untrusted: Vec<Value> = Vec::new();
    merge_untrusted(&mut untrusted, &initial_response);
    let mut next_offset = Some(first_next_offset);
    let mut pages_fetched: u64 = 1;
    let mut last_response = initial_response;
    let mut is_stopped_by_page_limit = false;

    while let Some(offset) = next_offset {
        if offset <= last_offset {
            sink.on_event(ProgressEvent::Message {
                text: format!(
                    "Stopped paging: the server's next_offset ({offset}) does not move past offset {last_offset}"
                ),
            });
            break;
        }
        if pages_fetched >= effective_limit {
            sink.on_event(ProgressEvent::Message {
                text: limit_message_text(page_limit, pages_fetched, all_items.len()),
            });
            is_stopped_by_page_limit = true;
            break;
        }
        let next_page_number = pages_fetched + 1;
        sink.on_event(ProgressEvent::Page {
            current: next_page_number as usize,
            total: None,
        });

        let mut query: Vec<(String, String)> = base_query
            .iter()
            .filter(|(k, _)| k != "offset")
            .cloned()
            .collect();
        query.push(("offset".to_string(), offset.to_string()));
        let page_response =
            fetch_next_page(client, resolved_url, token, &query, next_page_number).await?;

        let page_items = page_response
            .get(items_key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        merge_untrusted(&mut untrusted, &page_response);
        next_offset = extract_next_offset(&page_response);
        last_offset = offset;
        last_response = page_response;
        pages_fetched += 1;
        all_items.extend(page_items);
    }

    if let Some(object) = last_response.as_object_mut() {
        object.insert(items_key.to_string(), Value::Array(all_items));
        if !is_stopped_by_page_limit {
            object.remove("next_offset");
        }
        if let Some(offset) = first_offset {
            object.insert("offset".to_string(), offset);
        }
        // Written whenever any page had paths, even if the last page left the
        // key out, so no customer-text marker from an earlier page is lost.
        if !untrusted.is_empty() || object.get("untrusted").is_some_and(Value::is_array) {
            object.insert("untrusted".to_string(), Value::Array(untrusted));
        }
    }
    Ok(last_response)
}

/// Add the `untrusted` paths of one page that `merged` does not hold yet.
fn merge_untrusted(merged: &mut Vec<Value>, page: &Value) {
    for path in page
        .get("untrusted")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !merged.contains(path) {
            merged.push(path.clone());
        }
    }
}

/// Page size for an options fetch: prefer an explicit `count` query param (AMS
/// list endpoints page by `offset` + `count`), else delegate to the shared
/// `limit`-based detection. Without this a bound small `count` (e.g. `count: 5`)
/// would still advance the offset by the `limit` default and skip rows.
fn options_page_size(operation: &OperationSchema, query: &[(String, String)]) -> u64 {
    if let Some(count) = query
        .iter()
        .find(|(k, _)| k == "count")
        .and_then(|(_, v)| v.parse::<u64>().ok())
    {
        return count;
    }
    page_size_from_query(operation, query)
}

// ── Core loop ──

/// Fetch subsequent pages and accumulate data items.
/// Called after the first page has already been fetched and validated.
#[allow(clippy::too_many_arguments)]
async fn paginate_loop(
    client: &dyn HttpClient,
    resolved_url: &str,
    token: &str,
    strategy: &PaginationStrategy,
    base_query: &[(String, String)],
    page_size: u64,
    page_limit: u64,
    sink: &mut dyn ProgressSink,
    first_cursor: String,
    first_page_items: Vec<Value>,
    first_page_paging: Value,
) -> Result<Value, RuntimeError> {
    let effective_limit = effective_page_limit(page_limit);
    let mut all_items = first_page_items;
    let mut last_paging = first_page_paging;
    let mut current_cursor = first_cursor;
    let mut pages_fetched: u64 = 1;

    loop {
        if pages_fetched >= effective_limit {
            sink.on_event(ProgressEvent::Message {
                text: limit_message_text(page_limit, pages_fetched, all_items.len()),
            });
            break;
        }

        let next_page_number = pages_fetched + 1;
        sink.on_event(ProgressEvent::Page {
            current: next_page_number as usize,
            total: None,
        });

        let next_query = build_next_query(
            base_query,
            strategy,
            &current_cursor,
            pages_fetched,
            page_size,
        );

        let page_response =
            fetch_next_page(client, resolved_url, token, &next_query, next_page_number).await?;

        match extract_data_array(&page_response) {
            Some(data) if !data.is_empty() => all_items.extend(data.clone()),
            _ => break,
        }

        last_paging = page_response.get("paging").cloned().unwrap_or(json!({}));
        pages_fetched += 1;

        match extract_next_cursor(&page_response) {
            Some(cursor) => current_cursor = cursor,
            None => break,
        }
    }

    Ok(build_merged_response(all_items, last_paging))
}

// ── HTTP ──

/// Fetch one page from the API and parse the JSON response
async fn fetch_next_page(
    client: &dyn HttpClient,
    resolved_url: &str,
    token: &str,
    query_params: &[(String, String)],
    page_number: u64,
) -> Result<Value, RuntimeError> {
    let request = HttpRequest {
        method: HttpMethod::Get,
        url: resolved_url.to_string(),
        headers: vec![("Authorization".to_string(), format!("Bearer {token}"))],
        query: query_params.to_vec(),
        body: None,
    };
    let HttpResponse { status, body } = client.send(request).await?;
    let body_text = match body {
        HttpBody::Text(s) => s,
        HttpBody::Binary {
            content_type,
            bytes,
        } => {
            return Err(RuntimeError {
                kind: RuntimeErrorKind::Upstream { status, code: None },
                message: format!(
                    "Paginated endpoint returned binary body ({content_type}, {} bytes) — unsupported.",
                    bytes.len()
                ),
                details: None,
                hint: None,
                trace: None,
            });
        }
    };

    if !(200..300).contains(&status) {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Upstream { status, code: None },
            message: format!("HTTP {status} error on page {page_number}"),
            details: None,
            hint: None,
            trace: None,
        });
    }

    serde_json::from_str(&body_text).map_err(|e| RuntimeError {
        kind: RuntimeErrorKind::Internal,
        message: format!("Failed to parse page {page_number} response: {e}"),
        details: None,
        hint: None,
        trace: None,
    })
}

// ── Strategy detection ──

/// Pagination strategy detected from the operation's parameter list
#[derive(Debug, Clone, PartialEq)]
enum PaginationStrategy {
    /// Increment offset by page size each request
    Offset,
    /// Pass paging.next cursor as the `after` parameter
    Cursor,
}

/// Detect which pagination strategy an operation supports.
fn detect_strategy(operation: &OperationSchema) -> Option<PaginationStrategy> {
    let is_after_supported = operation.parameters.iter().any(|parameter| {
        parameter.name == "after" && parameter.location == ParameterLocation::Query
    });
    let is_offset_supported = operation.parameters.iter().any(|parameter| {
        parameter.name == "offset" && parameter.location == ParameterLocation::Query
    });

    if is_after_supported {
        Some(PaginationStrategy::Cursor)
    } else if is_offset_supported {
        Some(PaginationStrategy::Offset)
    } else {
        None
    }
}

// ── Response parsing ──

/// Extract the next page cursor from a paginated response
fn extract_next_cursor(response: &Value) -> Option<String> {
    response
        .get("paging")
        .and_then(|p| p.get("next"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Extract the data array from a paginated response
fn extract_data_array(response: &Value) -> Option<&Vec<Value>> {
    response.get("data").and_then(|d| d.as_array())
}

/// Merge accumulated data items into a single response envelope
fn build_merged_response(all_items: Vec<Value>, last_paging: Value) -> Value {
    json!({
        "data": all_items,
        "paging": last_paging,
    })
}

// ── Query building ──

/// Build query params for the next page based on the pagination strategy
fn build_next_query(
    base_query: &[(String, String)],
    strategy: &PaginationStrategy,
    cursor: &str,
    pages_fetched: u64,
    page_size: u64,
) -> Vec<(String, String)> {
    let mut query: Vec<(String, String)> = base_query.to_vec();

    match strategy {
        PaginationStrategy::Cursor => {
            query.retain(|(k, _)| k != "after");
            query.push(("after".to_string(), cursor.to_string()));
        }
        PaginationStrategy::Offset => {
            let new_offset = pages_fetched * page_size;
            query.retain(|(k, _)| k != "offset");
            query.push(("offset".to_string(), new_offset.to_string()));
        }
    }

    query
}

/// Extract the per-page limit: the `limit` query param when the request
/// carries one, else the `default` the spec declares for the operation's
/// `limit` parameter (the page size the server uses when none is sent), else
/// 100.
fn page_size_from_query(operation: &OperationSchema, query_params: &[(String, String)]) -> u64 {
    query_params
        .iter()
        .find(|(k, _)| k == "limit")
        .and_then(|(_, v)| v.parse().ok())
        .or_else(|| {
            operation
                .parameters
                .iter()
                .find(|p| p.name == "limit" && p.location == ParameterLocation::Query)
                .and_then(|p| p.default.as_ref())
                .and_then(|d| d.as_u64())
                .filter(|size| *size > 0)
        })
        .unwrap_or(DEFAULT_PAGE_SIZE)
}

// ── Limits ──

/// Resolve the effective page limit: user value capped to hard cap
fn effective_page_limit(user_limit: u64) -> u64 {
    if user_limit == 0 {
        HARD_PAGE_CAP
    } else {
        user_limit.min(HARD_PAGE_CAP)
    }
}

/// Build the warning text shown when the page limit is reached.
///
/// Returned as a `String` so the caller can emit it through the sink as a
/// `ProgressEvent::Message`.
fn limit_message_text(page_limit: u64, pages_fetched: u64, item_count: usize) -> String {
    if page_limit == 0 {
        format!(
            "Stopped after {} {}. For larger datasets, use the API directly or process in batches",
            HARD_PAGE_CAP,
            pluralize("page", HARD_PAGE_CAP as usize),
        )
    } else {
        format!(
            "Stopped after {} {} ({} {}). Use --page-limit to increase",
            pages_fetched,
            pluralize("page", pages_fetched as usize),
            item_count,
            pluralize("item", item_count),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ags_protocol::catalogue::{
        ApiVersion, HttpMethod, MutationClass, OperationSchema, ParameterLocation, ParameterSchema,
        ValueType,
    };

    /// Build a minimal optional string parameter at the given location for use in test fixtures.
    fn make_param(name: &str, location: ParameterLocation) -> ParameterSchema {
        ParameterSchema {
            name: name.to_string(),
            location,
            required: false,
            value_type: ValueType::String,
            is_file: false,
            description: None,
            default: None,
        }
    }

    /// limit_message_text must pluralize "page" and "item" correctly when
    /// pages_fetched or item_count is 1 — otherwise users see "1 pages (1 items)".
    #[test]
    fn test_limit_message_text_pluralizes_page_and_item_at_one() {
        assert_eq!(
            limit_message_text(1, 1, 1),
            "Stopped after 1 page (1 item). Use --page-limit to increase"
        );
        assert_eq!(
            limit_message_text(2, 2, 50),
            "Stopped after 2 pages (50 items). Use --page-limit to increase"
        );
        assert_eq!(
            limit_message_text(5, 1, 42),
            "Stopped after 1 page (42 items). Use --page-limit to increase"
        );
        assert_eq!(
            limit_message_text(5, 3, 1),
            "Stopped after 3 pages (1 item). Use --page-limit to increase"
        );
    }

    /// Build a list-style GET `/items` operation carrying the supplied parameters for tests.
    fn make_operation(parameters: Vec<ParameterSchema>) -> OperationSchema {
        OperationSchema {
            id: ags_protocol::catalogue::OperationId::new("listItems"),
            name: "list".to_string(),
            summary: String::new(),
            description: None,
            mutation_class: MutationClass::ReadOnly,
            http_method: HttpMethod::Get,
            path_template: "/items".to_string(),
            parameters,
            request_body: None,
            response: None,
            permissions: vec![],
            scope: String::new(),
            api_version: ApiVersion(0),
            deprecated: false,
            response_content_type: None,
        }
    }

    /// `after` + `limit` query params imply cursor-based pagination
    #[test]
    fn test_detect_cursor_strategy() {
        let operation = make_operation(vec![
            make_param("after", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);
        assert_eq!(
            detect_strategy(&operation),
            Some(PaginationStrategy::Cursor)
        );
    }

    /// `offset` + `limit` query params imply offset-based pagination
    #[test]
    fn test_detect_offset_strategy() {
        let operation = make_operation(vec![
            make_param("offset", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);
        assert_eq!(
            detect_strategy(&operation),
            Some(PaginationStrategy::Offset)
        );
    }

    /// When both cursor and offset params are present, cursor wins
    #[test]
    fn test_cursor_preferred_over_offset() {
        let operation = make_operation(vec![
            make_param("after", ParameterLocation::Query),
            make_param("offset", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);
        assert_eq!(
            detect_strategy(&operation),
            Some(PaginationStrategy::Cursor)
        );
    }

    /// Without `after` or `offset`, the operation has no detectable pagination strategy
    #[test]
    fn test_no_strategy_without_params() {
        let operation = make_operation(vec![make_param("limit", ParameterLocation::Query)]);
        assert_eq!(detect_strategy(&operation), None);
    }

    /// Page size is the explicit `limit`, else the spec default of the `limit`
    /// parameter, else 100. Without the spec default a service whose server
    /// pages by 20 would have its second page requested at offset 100.
    #[test]
    fn test_page_size_uses_explicit_limit_then_spec_default_then_100() {
        let mut limit = make_param("limit", ParameterLocation::Query);
        let plain = make_operation(vec![limit.clone()]);
        limit.default = Some(json!(20));
        let with_default = make_operation(vec![limit]);
        let explicit = [("limit".to_string(), "7".to_string())];

        assert_eq!(page_size_from_query(&plain, &[]), 100);
        assert_eq!(page_size_from_query(&with_default, &[]), 20);
        assert_eq!(page_size_from_query(&with_default, &explicit), 7);
    }

    /// `extract_next_cursor` returns the `paging.next` value when it is non-empty
    #[test]
    fn test_extract_next_cursor_from_response() {
        let response = json!({
            "data": [],
            "paging": {"next": "abc123", "previous": ""}
        });
        assert_eq!(extract_next_cursor(&response), Some("abc123".to_string()));
    }

    /// An empty `paging.next` string means pagination is complete
    #[test]
    fn test_extract_next_cursor_empty_means_no_more() {
        let response = json!({
            "data": [],
            "paging": {"next": "", "previous": ""}
        });
        assert_eq!(extract_next_cursor(&response), None);
    }

    /// A missing `paging` field means pagination is complete (single-page response)
    #[test]
    fn test_extract_next_cursor_missing_means_no_more() {
        let response = json!({"data": []});
        assert_eq!(extract_next_cursor(&response), None);
    }

    /// `build_merged_response` concatenates per-page items and carries paging through
    #[test]
    fn test_merge_response_combines_data() {
        let items = vec![json!({"id": "a"}), json!({"id": "b"})];
        let paging = json!({"next": ""});
        let merged = build_merged_response(items, paging);
        assert_eq!(merged["data"].as_array().unwrap().len(), 2);
        assert_eq!(merged["paging"]["next"], "");
    }

    // ── Sink emission test ──

    use ags_protocol::event::{ProgressEvent, ProgressSink};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    /// Test sink that records every event into a Vec for assertion.
    #[derive(Default)]
    struct RecordingSink {
        events: Vec<ProgressEvent>,
    }

    impl ProgressSink for RecordingSink {
        fn on_event(&mut self, event: ProgressEvent) {
            self.events.push(event);
        }
    }

    /// A minimal fake `HttpClient` that returns canned responses keyed by call order.
    ///
    /// Each call pops the next response. Panics if called more times than responses
    /// are available — the test fixture is expected to size its responses exactly.
    struct FakePages {
        responses: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl HttpClient for FakePages {
        async fn send(
            &self,
            _request: HttpRequest,
        ) -> Result<HttpResponse, ags_protocol::error::RuntimeError> {
            let body = self
                .responses
                .lock()
                .unwrap()
                .pop()
                .expect("FakePages ran out of canned responses");
            Ok(HttpResponse {
                status: 200,
                body: HttpBody::Text(body),
            })
        }
    }

    #[tokio::test]
    async fn test_fetch_all_pages_at_path_merges_named_array() {
        let operation = make_operation(vec![
            make_param("after", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);

        let fake = FakePages {
            responses: Arc::new(Mutex::new(vec![
                r#"{"images":[{"id":"c"}],"paging":{"next":""}}"#.to_string(),
                r#"{"images":[{"id":"b"}],"paging":{"next":"cursor2"}}"#.to_string(),
            ])),
        };
        let initial: serde_json::Value =
            serde_json::from_str(r#"{"images":[{"id":"a"}],"paging":{"next":"cursor1"}}"#).unwrap();
        let mut sink = RecordingSink::default();

        let merged = fetch_all_pages_at_path(
            &fake,
            "https://example.com/images",
            "tok",
            &operation,
            initial,
            &[],
            0,
            "$.images",
            &mut sink,
        )
        .await
        .expect("ok");

        let imgs = merged["images"].as_array().expect("images array survives");
        let ids: Vec<&str> = imgs.iter().filter_map(|e| e["id"].as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
    }

    /// Pagination through 3 pages (initial + 2 follow-ups) emits two `Page`
    /// events in order. No `Message` event fires because the limit is not reached.
    #[tokio::test]
    async fn test_fetch_all_pages_emits_page_events_in_order() {
        // Canned pages are popped in reverse order — `Vec::pop` returns from the
        // end. So push them in reverse of the consumption order.
        //   page 2 (final): data has items, paging.next is empty → loop ends
        //   page 1 (middle): data has items, paging.next present → continue
        let pages = vec![
            r#"{"data": [{"id": "c"}], "paging": {"next": ""}}"#.to_string(),
            r#"{"data": [{"id": "b"}], "paging": {"next": "cursor2"}}"#.to_string(),
        ];
        let fake = FakePages {
            responses: Arc::new(Mutex::new(pages)),
        };

        let initial_response = serde_json::json!({
            "data": [{"id": "a"}],
            "paging": {"next": "cursor1"},
        });

        let operation = make_operation(vec![
            make_param("after", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);

        let mut sink = RecordingSink::default();
        let result = fetch_all_pages(
            &fake,
            "https://example.com/items",
            "fake-token",
            &operation,
            initial_response,
            &[],
            100,
            &mut sink,
        )
        .await
        .expect("fetch_all_pages should succeed");

        // Three pages of items were merged
        let merged_items = result["data"].as_array().expect("data is array");
        assert_eq!(merged_items.len(), 3);

        // Exactly two Page events were emitted, for pages 2 and 3
        let page_events: Vec<&ProgressEvent> = sink
            .events
            .iter()
            .filter(|event| matches!(event, ProgressEvent::Page { .. }))
            .collect();
        assert_eq!(page_events.len(), 2);
        assert!(matches!(
            page_events[0],
            ProgressEvent::Page {
                current: 2,
                total: None
            }
        ));
        assert!(matches!(
            page_events[1],
            ProgressEvent::Page {
                current: 3,
                total: None
            }
        ));

        // No Message events (limit not reached)
        assert!(!sink
            .events
            .iter()
            .any(|event| matches!(event, ProgressEvent::Message { .. })));
    }

    /// A fake `HttpClient` that answers with canned bodies in call order and
    /// records the query of every request.
    struct RecordingPages {
        responses: Mutex<Vec<String>>,
        queries: Mutex<Vec<Vec<(String, String)>>>,
    }

    impl RecordingPages {
        /// `bodies` are answered in the order given.
        fn new(bodies: &[&str]) -> Self {
            Self {
                responses: Mutex::new(bodies.iter().rev().map(|b| b.to_string()).collect()),
                queries: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl HttpClient for RecordingPages {
        async fn send(
            &self,
            request: HttpRequest,
        ) -> Result<HttpResponse, ags_protocol::error::RuntimeError> {
            self.queries.lock().unwrap().push(request.query.clone());
            let body = self
                .responses
                .lock()
                .unwrap()
                .pop()
                .expect("RecordingPages ran out of canned responses");
            Ok(HttpResponse {
                status: 200,
                body: HttpBody::Text(body),
            })
        }
    }

    /// The `captures list` operation shape: `offset` and `limit` query params.
    fn offset_operation() -> OperationSchema {
        let mut operation = make_operation(vec![
            make_param("offset", ParameterLocation::Query),
            make_param("limit", ParameterLocation::Query),
        ]);
        operation.id =
            ags_protocol::catalogue::OperationId::new("ams-insights/admin/captures/v1/list");
        operation
    }

    /// Run `fetch_all_pages` over `client` from `initial`, with `limit=2`.
    async fn fetch_offset_pages(
        client: &RecordingPages,
        initial: Value,
        page_limit: u64,
        sink: &mut RecordingSink,
    ) -> Value {
        fetch_all_pages(
            client,
            "https://example.com/captures",
            "tok",
            &offset_operation(),
            initial,
            &[("limit".to_string(), "2".to_string())],
            page_limit,
            sink,
        )
        .await
        .expect("fetch_all_pages should succeed")
    }

    /// A `next_offset` page is followed: each request asks for the offset the
    /// previous page returned and keeps the other query params, the rows of
    /// every page are merged under the same key, and the merged body keeps
    /// the first offset, all `untrusted` paths once, and no `next_offset`.
    #[tokio::test]
    async fn test_fetch_all_pages_follows_next_offset_envelope() {
        let client = RecordingPages::new(&[
            r#"{"captures":[{"capture_id":"c"},{"capture_id":"d"}],"limit":2,"offset":2,"next_offset":4,"untrusted":["captures[].headline.build","captures[].trigger.reason"]}"#,
            r#"{"captures":[{"capture_id":"e"}],"limit":2,"offset":4,"untrusted":["captures[].headline.build"]}"#,
        ]);
        let initial = json!({
            "captures": [{"capture_id": "a"}, {"capture_id": "b"}],
            "limit": 2,
            "offset": 0,
            "next_offset": 2,
            "untrusted": ["captures[].headline.build"]
        });
        let mut sink = RecordingSink::default();

        let merged = fetch_offset_pages(&client, initial, 0, &mut sink).await;

        let ids: Vec<&str> = merged["captures"]
            .as_array()
            .expect("captures array")
            .iter()
            .filter_map(|c| c["capture_id"].as_str())
            .collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e"]);
        assert_eq!(merged["offset"], 0);
        assert!(merged.get("next_offset").is_none(), "{merged}");
        assert_eq!(
            merged["untrusted"],
            json!(["captures[].headline.build", "captures[].trigger.reason"])
        );
        let queries = client.queries.lock().unwrap();
        let limit = ("limit".to_string(), "2".to_string());
        assert_eq!(
            *queries,
            vec![
                vec![limit.clone(), ("offset".to_string(), "2".to_string())],
                vec![limit, ("offset".to_string(), "4".to_string())],
            ]
        );
    }

    /// When the page limit stops the loop, the merged body keeps the
    /// `next_offset` of the last page fetched, so a script can tell rows
    /// remain, and the limit message is emitted.
    #[tokio::test]
    async fn test_next_offset_page_limit_keeps_next_offset() {
        let client = RecordingPages::new(&[
            r#"{"captures":[{"capture_id":"b"}],"limit":1,"offset":1,"next_offset":2,"untrusted":[]}"#,
        ]);
        let initial = json!({
            "captures": [{"capture_id": "a"}],
            "limit": 1,
            "offset": 0,
            "next_offset": 1,
            "untrusted": []
        });
        let mut sink = RecordingSink::default();

        let merged = fetch_offset_pages(&client, initial, 2, &mut sink).await;

        assert_eq!(merged["captures"].as_array().map(Vec::len), Some(2));
        assert_eq!(merged["next_offset"], 2);
        assert_eq!(client.queries.lock().unwrap().len(), 1);
        assert!(sink
            .events
            .iter()
            .any(|event| matches!(event, ProgressEvent::Message { .. })));
    }

    /// A `next_offset` that does not move past the current page stops the
    /// loop instead of asking for the same page again, says so, and is not
    /// kept in the merged body.
    #[tokio::test]
    async fn test_next_offset_that_does_not_advance_stops() {
        let client = RecordingPages::new(&[
            r#"{"captures":[{"capture_id":"b"}],"limit":1,"offset":1,"next_offset":1,"untrusted":[]}"#,
        ]);
        let initial = json!({
            "captures": [{"capture_id": "a"}],
            "limit": 1,
            "offset": 0,
            "next_offset": 1,
            "untrusted": []
        });
        let mut sink = RecordingSink::default();

        let merged = fetch_offset_pages(&client, initial, 0, &mut sink).await;

        assert_eq!(client.queries.lock().unwrap().len(), 1);
        assert_eq!(merged["captures"].as_array().map(Vec::len), Some(2));
        assert!(merged.get("next_offset").is_none(), "{merged}");
        assert!(sink
            .events
            .iter()
            .any(|event| matches!(event, ProgressEvent::Message { .. })));
    }

    /// The `untrusted` paths of earlier pages survive when the last page
    /// leaves the key out.
    #[tokio::test]
    async fn test_untrusted_paths_survive_a_last_page_without_them() {
        let client =
            RecordingPages::new(&[r#"{"captures":[{"capture_id":"b"}],"limit":1,"offset":1}"#]);
        let initial = json!({
            "captures": [{"capture_id": "a"}],
            "limit": 1,
            "offset": 0,
            "next_offset": 1,
            "untrusted": ["captures[].trigger.reason"]
        });
        let mut sink = RecordingSink::default();

        let merged = fetch_offset_pages(&client, initial, 0, &mut sink).await;

        assert_eq!(merged["untrusted"], json!(["captures[].trigger.reason"]));
    }

    /// A page with no rows does not end paging while it points at a next
    /// page, and a first page with no rows is still followed.
    #[tokio::test]
    async fn test_next_offset_pages_with_no_rows_are_followed() {
        let client = RecordingPages::new(&[
            r#"{"captures":[],"limit":2,"offset":2,"next_offset":4,"untrusted":[]}"#,
            r#"{"captures":[{"capture_id":"e"}],"limit":2,"offset":4,"untrusted":[]}"#,
        ]);
        let initial = json!({
            "captures": [],
            "limit": 2,
            "offset": 0,
            "next_offset": 2,
            "untrusted": []
        });
        let mut sink = RecordingSink::default();

        let merged = fetch_offset_pages(&client, initial, 0, &mut sink).await;

        assert_eq!(client.queries.lock().unwrap().len(), 2);
        assert_eq!(merged["captures"], json!([{"capture_id": "e"}]));
        assert!(merged.get("next_offset").is_none(), "{merged}");
    }

    /// Responses that are not `next_offset` pages come back unchanged with no
    /// further request: the last page (no `next_offset`), a body without an
    /// array under the operation's rows key, an operation without an `offset`
    /// param, and an operation not in `NEXT_OFFSET_OPERATIONS`. Other arrays,
    /// even empty ones, do not get in the way of the stated rows key.
    #[tokio::test]
    async fn test_non_next_offset_responses_are_returned_unchanged() {
        let last_page = json!({"captures": [{"capture_id": "a"}], "offset": 0, "untrusted": []});
        let rows_key_missing = json!({"images": [{"image_id": "i"}], "next_offset": 1});
        let rows_key_not_an_array = json!({"captures": null, "next_offset": 1});
        for body in [last_page, rows_key_missing, rows_key_not_an_array] {
            let client = RecordingPages::new(&[]);
            let mut sink = RecordingSink::default();
            let result = fetch_offset_pages(&client, body.clone(), 0, &mut sink).await;
            assert_eq!(result, body);
        }

        let paged = json!({"captures": [{"capture_id": "a"}], "next_offset": 1, "untrusted": []});
        let mut without_offset =
            make_operation(vec![make_param("limit", ParameterLocation::Query)]);
        without_offset.id = offset_operation().id;
        assert_eq!(next_offset_envelope(&paged, &without_offset), None);
        let mut not_opted_in = offset_operation();
        not_opted_in.id = ags_protocol::catalogue::OperationId::new("listItems");
        assert_eq!(next_offset_envelope(&paged, &not_opted_in), None);
        assert_eq!(
            next_offset_envelope(&paged, &offset_operation()),
            Some(("captures".to_string(), 1))
        );
        let other_empty_arrays = json!({
            "captures": [],
            "warnings": [],
            "limits": [],
            "next_offset": 2,
            "untrusted": []
        });
        assert_eq!(
            next_offset_envelope(&other_empty_arrays, &offset_operation()),
            Some(("captures".to_string(), 2))
        );
    }
}
