//! Domain-specific error types for the auth module.

/// Storage backend resource being acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthResource {
    ClientSecret,
    Token,
}

/// Storage backend operation being attempted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageOperation {
    Read,
    Write,
    Delete,
}

/// Prefix string for a keychain operation failure (does not include the trailing ": {source}").
fn keychain_operation_message(resource: AuthResource, operation: StorageOperation) -> &'static str {
    match (resource, operation) {
        (AuthResource::ClientSecret, StorageOperation::Write) => {
            "Failed to store client secret in OS keychain"
        }
        (AuthResource::ClientSecret, StorageOperation::Read) => {
            "Failed to read client secret from OS keychain"
        }
        (AuthResource::ClientSecret, StorageOperation::Delete) => {
            "Failed to delete client secret from OS keychain"
        }
        (AuthResource::Token, StorageOperation::Write) => "Failed to store tokens in OS keychain",
        (AuthResource::Token, StorageOperation::Read) => "Failed to read tokens from OS keychain",
        (AuthResource::Token, StorageOperation::Delete) => {
            "Failed to delete tokens from OS keychain"
        }
    }
}

/// Prefix string for a file storage operation failure (does not include the trailing ": {source}").
fn file_operation_message(resource: AuthResource, operation: StorageOperation) -> &'static str {
    match (resource, operation) {
        (AuthResource::ClientSecret, StorageOperation::Write) => "Failed to write secret file",
        (AuthResource::ClientSecret, StorageOperation::Read) => "Failed to read secret file",
        (AuthResource::ClientSecret, StorageOperation::Delete) => "Failed to delete secret file",
        (AuthResource::Token, StorageOperation::Write) => "Failed to write token file",
        (AuthResource::Token, StorageOperation::Read) => "Failed to read token file",
        (AuthResource::Token, StorageOperation::Delete) => "Failed to delete token file",
    }
}

/// Headline for a missing-directory error.
fn dir_message(resource: AuthResource) -> &'static str {
    match resource {
        AuthResource::ClientSecret => "Cannot determine secret file directory",
        AuthResource::Token => "Cannot determine token file directory",
    }
}

/// Suggestion text shown when a keychain operation fails. Read/Write share the
/// fallback hint; Delete suggests retrying logout.
fn keychain_runtime_suggestion(operation: StorageOperation) -> &'static str {
    match operation {
        StorageOperation::Read | StorageOperation::Write => {
            "Check OS keychain access or set AGS_NO_KEYCHAIN=1 to use file storage."
        }
        StorageOperation::Delete => "Check OS keychain access and retry 'ags auth logout'.",
    }
}

/// Authentication and credential errors surfaced from OAuth flows, token storage, and session management.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    // --- Credential resolution ---
    #[error("Not authenticated")]
    BaseUrlMissing,
    #[error("Invalid base URL: '{0}'")]
    InvalidBaseUrl(String),
    #[error("Not authenticated")]
    ClientIdMissing,
    #[error("Not authenticated")]
    ClientSecretMissing,

    // --- Session expiry (probe path: the access token really was stale) ---
    #[error("Session expired and token refresh failed")]
    SessionExpiredRefreshFailed(String),
    #[error("Session expired — refresh token expired")]
    SessionExpiredRefreshTokenExpired,
    #[error("Session expired — no refresh token")]
    SessionExpiredNoRefreshToken,
    /// The stored token for this profile was minted by a different IAM client
    /// than the one currently configured. Not silently re-mintable (no secret).
    #[error("Stored session for profile '{profile}' was created with a different client")]
    StoredSessionClientMismatch {
        profile: String,
        stored_client_id: String,
        current_client_id: String,
    },

    // --- Forced refresh (`ags auth refresh`: the access token may still be
    // valid, so "session expired" would misdiagnose an IdP-side rejection) ---
    #[error("Token refresh was rejected by the server")]
    RefreshRejected(String),
    #[error("No refresh token stored for this profile")]
    RefreshNoRefreshToken,
    #[error("The stored refresh token has expired")]
    RefreshTokenExpired,

    // --- Token requests ---
    #[error("Token request failed")]
    TokenRequestFailed { status: u16, body: String },
    #[error("Token refresh failed")]
    TokenRefreshFailed { status: u16, body: String },
    #[error("Token exchange failed")]
    TokenExchangeFailed {
        status: u16,
        /// IAM's body, truncated for display.
        body: String,
        /// The OAuth `error` code, read from the whole body before it was
        /// truncated.
        oauth_error: Option<String>,
    },
    #[error("Failed to parse token response: {0}")]
    TokenParseFailed(String),

    // --- OAuth/PKCE callback ---
    #[error("Failed to accept callback connection: {0}")]
    CallbackAcceptFailed(String),
    #[error("Failed to read callback request: {0}")]
    CallbackReadFailed(String),
    #[error("Empty callback request")]
    CallbackEmpty,
    #[error("Malformed callback request")]
    CallbackMalformed,
    #[error("Callback URL missing query parameters")]
    CallbackMissingQuery,
    #[error("Callback URL missing 'code' parameter")]
    CallbackMissingCode,
    #[error("Callback URL missing 'state' parameter")]
    CallbackMissingState,
    #[error("Authorization failed: {error}")]
    AuthorizationFailed { error: String, description: String },
    #[error("Callback server error: {0}")]
    CallbackServerError(String),
    #[error("State mismatch in OAuth callback")]
    OAuthStateMismatch,
    #[error("Port {0} is already in use")]
    PortInUse(u16),

    // --- OAuth callback timeout ---
    #[error("Authentication error")]
    CallbackTimeout(u64), // timeout_secs

    // --- Storage matrix ---
    #[error("{}: {source}", keychain_operation_message(*resource, *operation))]
    KeychainOperationFailed {
        resource: AuthResource,
        operation: StorageOperation,
        #[source]
        source: keyring::Error,
    },
    #[error("Stored credentials in the OS keychain are corrupted")]
    KeychainTokenParseFailed(#[source] serde_json::Error),
    #[error("{}: {source}", file_operation_message(*resource, *operation))]
    FileOperationFailed {
        resource: AuthResource,
        operation: StorageOperation,
        #[source]
        source: std::io::Error,
    },
    #[error("Failed to serialize token data: {0}")]
    TokenSerializeFailed(#[source] serde_json::Error),
    #[error("Failed to parse token file: {0}")]
    TokenFileParseFailed(#[source] serde_json::Error),
    #[error("{}", dir_message(*_0))]
    CannotDetermineDir(AuthResource),
}

/// Suggestion on a token exchange that IAM refuses with HTTP 400
/// `invalid_grant` after a browser sign-in that succeeded.
const INVALID_GRANT_NAMESPACE_SUGGESTION: &str = "IAM looks for your account in the namespace of the IAM client you signed in with, and this error usually means your account is in a different namespace. Sign in with a public IAM client from your account's namespace: ags auth login --client-id <id>.";

/// The OAuth `error` code in a token endpoint's JSON body, or `None` when the
/// body is not JSON or has no string `error`. Read it from the whole body: a
/// truncated body is no longer valid JSON.
pub(crate) fn oauth_error_code(body: &str) -> Option<String> {
    let payload: serde_json::Value = serde_json::from_str(body).ok()?;
    payload
        .get("error")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// The suggestion for a failed token exchange: the namespace cause when IAM
/// answers HTTP 400 with the OAuth error `invalid_grant`, and none for any
/// other status or error.
fn token_exchange_suggestion(status: u16, oauth_error: Option<&str>) -> Option<String> {
    (status == 400 && oauth_error == Some("invalid_grant"))
        .then(|| INVALID_GRANT_NAMESPACE_SUGGESTION.to_string())
}

/// Suggestion on the same `invalid_grant` failure when the Base URL has a
/// built-in login client and the user signed in with a client ID they set
/// themselves. The CLI keeps using their ID; the advice is to drop it.
const INVALID_GRANT_BUILTIN_CLIENT_SUGGESTION: &str = "IAM looks for your account in the namespace of the IAM client you signed in with, and this error usually means your account is in a different namespace. This Base URL has a built-in client for browser login: remove the client ID wherever you set it (drop --client-id, unset AGS_CLIENT_ID, and run ags config unset client-id), then run ags auth login again.";

/// Point an `invalid_grant` namespace hint at the built-in client when the
/// Base URL has one (`builtin_client_id`) and the login used another client
/// (`used_client_id`). Any other error is returned unchanged.
pub(crate) fn point_invalid_grant_to_builtin_client(
    mut error: ags_protocol::error::RuntimeError,
    builtin_client_id: Option<&str>,
    used_client_id: &str,
) -> ags_protocol::error::RuntimeError {
    let has_namespace_hint = error.hint.as_deref() == Some(INVALID_GRANT_NAMESPACE_SUGGESTION);
    let used_another_client = builtin_client_id
        .is_some_and(|builtin| !crate::runtime::config::client_ids_match(builtin, used_client_id));
    if has_namespace_hint && used_another_client {
        error.hint = Some(INVALID_GRANT_BUILTIN_CLIENT_SUGGESTION.to_string());
    }
    error
}

/// Build a `NotAuthenticated` `RuntimeError` from labelled parts, packing reason/detail/tip into structured `ErrorDetails`.
fn build_auth_runtime_error(
    message: String,
    reason: Option<String>,
    suggestion: Option<String>,
    detail: Option<String>,
    tip: Option<String>,
) -> ags_protocol::error::RuntimeError {
    use ags_protocol::error::{ErrorDetails, RuntimeError, RuntimeErrorKind};

    let has_details = reason.is_some() || detail.is_some() || tip.is_some();
    RuntimeError {
        kind: RuntimeErrorKind::NotAuthenticated,
        message,
        details: if has_details {
            Some(Box::new(ErrorDetails {
                code: None,
                reason,
                detail,
                suggestion_kind: suggestion
                    .as_ref()
                    .map(|_| ags_protocol::error::SuggestionKind::Fix),
                tip,
            }))
        } else {
            None
        },
        hint: suggestion,
        trace: None,
    }
}

impl From<AuthError> for ags_protocol::error::RuntimeError {
    fn from(e: AuthError) -> Self {
        // The user-facing `message` is the variant's Display string (defined
        // by the `#[error(...)]` attributes on `AuthError`). The match below
        // only contributes the structured `details` (reason / suggestion /
        // detail / tip) — the message is computed once here.
        let message = e.to_string();
        match e {
            AuthError::BaseUrlMissing => build_auth_runtime_error(
                message,
                Some("No base_url configured.".into()),
                Some("Run 'ags auth login' or set AGS_BASE_URL.".into()),
                None,
                None,
            ),
            AuthError::InvalidBaseUrl(_) => build_auth_runtime_error(
                message,
                Some("Base URL must be an absolute http(s) URL.".into()),
                Some("Provide a URL like https://development.accelbyte.io.".into()),
                None,
                None,
            ),
            AuthError::ClientIdMissing => build_auth_runtime_error(
                message,
                Some("No client_id configured.".into()),
                Some("Run 'ags auth login' or set AGS_CLIENT_ID.".into()),
                None,
                None,
            ),
            AuthError::ClientSecretMissing => build_auth_runtime_error(
                message,
                Some("No client_secret configured.".into()),
                Some("Run 'ags auth login' or set AGS_CLIENT_SECRET.".into()),
                None,
                None,
            ),
            AuthError::SessionExpiredRefreshFailed(reason) => build_auth_runtime_error(
                message,
                Some(reason),
                Some("Run 'ags auth login' to re-authenticate.".into()),
                None,
                None,
            ),
            AuthError::SessionExpiredRefreshTokenExpired
            | AuthError::SessionExpiredNoRefreshToken => build_auth_runtime_error(
                message,
                None,
                Some("Run 'ags auth login' to re-authenticate.".into()),
                None,
                None,
            ),
            AuthError::StoredSessionClientMismatch {
                stored_client_id,
                current_client_id,
                ..
            } => build_auth_runtime_error(
                message,
                Some(format!(
                    "The cached token belongs to client '{stored_client_id}', but '{current_client_id}' is configured now."
                )),
                Some(
                    "Run 'ags auth login' for this client, or select the matching profile with --profile/AGS_PROFILE."
                        .into(),
                ),
                None,
                None,
            ),
            AuthError::RefreshRejected(reason) => build_auth_runtime_error(
                message,
                Some(reason),
                Some("Run 'ags auth login' to re-authenticate.".into()),
                None,
                None,
            ),
            AuthError::RefreshNoRefreshToken | AuthError::RefreshTokenExpired => {
                build_auth_runtime_error(
                    message,
                    None,
                    Some("Run 'ags auth login' to re-authenticate.".into()),
                    None,
                    None,
                )
            }

            AuthError::TokenRequestFailed { status, body } => build_auth_runtime_error(
                message,
                Some(body),
                None,
                Some(format!("HTTP {status}")),
                None,
            ),
            AuthError::TokenRefreshFailed { status, body } => build_auth_runtime_error(
                message,
                Some(body),
                Some("Run 'ags auth login' to re-authenticate.".into()),
                Some(format!("HTTP {status}")),
                None,
            ),
            AuthError::TokenExchangeFailed {
                status,
                body,
                oauth_error,
            } => {
                let suggestion = token_exchange_suggestion(status, oauth_error.as_deref());
                build_auth_runtime_error(
                    message,
                    Some(body),
                    suggestion,
                    Some(format!("HTTP {status}")),
                    None,
                )
            }
            AuthError::TokenParseFailed(_)
            | AuthError::CallbackAcceptFailed(_)
            | AuthError::CallbackReadFailed(_)
            | AuthError::CallbackEmpty
            | AuthError::CallbackMalformed
            | AuthError::CallbackMissingQuery
            | AuthError::CallbackMissingCode
            | AuthError::CallbackMissingState
            | AuthError::CallbackServerError(_) => {
                build_auth_runtime_error(message, None, None, None, None)
            }
            AuthError::AuthorizationFailed { description, .. } => build_auth_runtime_error(
                message,
                Some(description),
                // Structured suggestion line so the
                // user has a concrete next step after an IdP rejection.
                Some(
                    "Run `ags auth login` again, or contact your administrator if this persists."
                        .into(),
                ),
                None,
                None,
            ),
            AuthError::OAuthStateMismatch => build_auth_runtime_error(
                message,
                Some("Possible CSRF attack.".into()),
                // Same structured next-step shape as
                // `AuthorizationFailed` — both surface to the same place.
                Some(
                    "Run `ags auth login` again, or contact your administrator if this persists."
                        .into(),
                ),
                None,
                None,
            ),
            AuthError::PortInUse(_) => build_auth_runtime_error(
                message,
                None,
                Some("Use --port to specify a different port, and update the redirect URI in the AccelByte Admin Portal to match.".into()),
                None,
                None,
            ),
            AuthError::CallbackTimeout(timeout_secs) => build_auth_runtime_error(
                message,
                Some(format!(
                    "Timed out waiting for browser callback ({timeout_secs}s)."
                )),
                Some("Run 'ags auth login' again.".into()),
                None,
                Some(
                    "Set AGS_AUTH_TIMEOUT to change the timeout duration (default: 120s).".into(),
                ),
            ),

            AuthError::KeychainOperationFailed { operation, .. } => build_auth_runtime_error(
                message,
                None,
                Some(keychain_runtime_suggestion(operation).to_string()),
                None,
                None,
            ),
            AuthError::KeychainTokenParseFailed(source) => build_auth_runtime_error(
                message,
                Some(format!("Token data could not be parsed: {source}")),
                Some("Run 'ags auth logout' and 'ags auth login' to restore valid credentials.".into()),
                None,
                None,
            ),
            AuthError::FileOperationFailed { .. }
            | AuthError::TokenSerializeFailed(_)
            | AuthError::TokenFileParseFailed(_)
            | AuthError::CannotDetermineDir(_) => {
                build_auth_runtime_error(message, None, None, None, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AuthError now implements Display via thiserror. Spot-check that
    /// representative variants render the same message strings the
    /// `From<AuthError> for RuntimeError` impl uses for the message field.
    #[test]
    fn test_display_matches_runtime_error_message_for_representative_variants() {
        assert_eq!(AuthError::BaseUrlMissing.to_string(), "Not authenticated");
        assert_eq!(
            AuthError::PortInUse(8080).to_string(),
            "Port 8080 is already in use"
        );
        assert_eq!(
            AuthError::InvalidBaseUrl("not-a-url".into()).to_string(),
            "Invalid base URL: 'not-a-url'",
        );
        assert_eq!(
            AuthError::TokenParseFailed("expected token".into()).to_string(),
            "Failed to parse token response: expected token",
        );
    }

    #[test]
    fn test_keychain_operation_message_matrix() {
        use AuthResource::*;
        use StorageOperation::*;
        assert_eq!(
            keychain_operation_message(ClientSecret, Write),
            "Failed to store client secret in OS keychain"
        );
        assert_eq!(
            keychain_operation_message(ClientSecret, Read),
            "Failed to read client secret from OS keychain"
        );
        assert_eq!(
            keychain_operation_message(ClientSecret, Delete),
            "Failed to delete client secret from OS keychain"
        );
        assert_eq!(
            keychain_operation_message(Token, Write),
            "Failed to store tokens in OS keychain"
        );
        assert_eq!(
            keychain_operation_message(Token, Read),
            "Failed to read tokens from OS keychain"
        );
        assert_eq!(
            keychain_operation_message(Token, Delete),
            "Failed to delete tokens from OS keychain"
        );
    }

    #[test]
    fn test_file_operation_message_matrix() {
        use AuthResource::*;
        use StorageOperation::*;
        assert_eq!(
            file_operation_message(ClientSecret, Write),
            "Failed to write secret file"
        );
        assert_eq!(
            file_operation_message(ClientSecret, Read),
            "Failed to read secret file"
        );
        assert_eq!(
            file_operation_message(ClientSecret, Delete),
            "Failed to delete secret file"
        );
        assert_eq!(
            file_operation_message(Token, Write),
            "Failed to write token file"
        );
        assert_eq!(
            file_operation_message(Token, Read),
            "Failed to read token file"
        );
        assert_eq!(
            file_operation_message(Token, Delete),
            "Failed to delete token file"
        );
    }

    #[test]
    fn test_dir_message_matrix() {
        assert_eq!(
            dir_message(AuthResource::ClientSecret),
            "Cannot determine secret file directory"
        );
        assert_eq!(
            dir_message(AuthResource::Token),
            "Cannot determine token file directory"
        );
    }

    #[test]
    fn test_keychain_runtime_suggestion_matrix() {
        use StorageOperation::*;
        assert_eq!(
            keychain_runtime_suggestion(Read),
            "Check OS keychain access or set AGS_NO_KEYCHAIN=1 to use file storage."
        );
        assert_eq!(
            keychain_runtime_suggestion(Write),
            "Check OS keychain access or set AGS_NO_KEYCHAIN=1 to use file storage."
        );
        assert_eq!(
            keychain_runtime_suggestion(Delete),
            "Check OS keychain access and retry 'ags auth logout'."
        );
    }

    #[test]
    fn test_keychain_operation_failed_runtime_message_matrix() {
        use AuthResource::*;
        use StorageOperation::*;
        let cases = [
            (
                ClientSecret,
                Write,
                "Failed to store client secret in OS keychain",
            ),
            (
                ClientSecret,
                Read,
                "Failed to read client secret from OS keychain",
            ),
            (
                ClientSecret,
                Delete,
                "Failed to delete client secret from OS keychain",
            ),
            (Token, Write, "Failed to store tokens in OS keychain"),
            (Token, Read, "Failed to read tokens from OS keychain"),
            (Token, Delete, "Failed to delete tokens from OS keychain"),
        ];
        for (resource, operation, prefix) in cases {
            let auth_err = AuthError::KeychainOperationFailed {
                resource,
                operation,
                source: keyring::Error::NoEntry,
            };
            let runtime_err = ags_protocol::error::RuntimeError::from(auth_err);
            let expected = format!("{prefix}: {}", keyring::Error::NoEntry);
            assert_eq!(
                runtime_err.message, expected,
                "({resource:?}, {operation:?}) message mismatch"
            );
        }
    }

    #[test]
    fn test_file_operation_failed_runtime_message_matrix() {
        use AuthResource::*;
        use StorageOperation::*;
        let io_err = || std::io::Error::other("boom");
        let cases = [
            (ClientSecret, Write, "Failed to write secret file"),
            (ClientSecret, Read, "Failed to read secret file"),
            (ClientSecret, Delete, "Failed to delete secret file"),
            (Token, Write, "Failed to write token file"),
            (Token, Read, "Failed to read token file"),
            (Token, Delete, "Failed to delete token file"),
        ];
        for (resource, operation, prefix) in cases {
            let auth_err = AuthError::FileOperationFailed {
                resource,
                operation,
                source: io_err(),
            };
            let runtime_err = ags_protocol::error::RuntimeError::from(auth_err);
            assert_eq!(
                runtime_err.message,
                format!("{prefix}: boom"),
                "({resource:?}, {operation:?}) message mismatch"
            );
        }
    }

    #[test]
    fn test_cannot_determine_dir_runtime_messages() {
        let secret_err = ags_protocol::error::RuntimeError::from(AuthError::CannotDetermineDir(
            AuthResource::ClientSecret,
        ));
        assert_eq!(secret_err.message, "Cannot determine secret file directory");

        let token_err = ags_protocol::error::RuntimeError::from(AuthError::CannotDetermineDir(
            AuthResource::Token,
        ));
        assert_eq!(token_err.message, "Cannot determine token file directory");
    }

    /// A browser sign-in that succeeds and then gets HTTP 400 `invalid_grant`
    /// from the token exchange names the namespace cause, while the reason
    /// still carries IAM's own body.
    #[test]
    fn test_token_exchange_invalid_grant_names_the_namespace_cause() {
        let body =
            r#"{"error":"invalid_grant","error_description":"invalid token or code verifier"}"#;
        let error = ags_protocol::error::RuntimeError::from(AuthError::TokenExchangeFailed {
            status: 400,
            body: body.to_string(),
            oauth_error: oauth_error_code(body),
        });
        assert_eq!(
            error.hint.as_deref(),
            Some("IAM looks for your account in the namespace of the IAM client you signed in with, and this error usually means your account is in a different namespace. Sign in with a public IAM client from your account's namespace: ags auth login --client-id <id>.")
        );
        assert_eq!(error.message, "Token exchange failed");
        let details = error.details.expect("details carry the body");
        assert_eq!(details.reason.as_deref(), Some(body));
        assert_eq!(details.detail.as_deref(), Some("HTTP 400"));
        assert_eq!(
            details.suggestion_kind,
            Some(ags_protocol::error::SuggestionKind::Fix)
        );
    }

    /// Any other status, any other OAuth error, or a body that is not JSON
    /// keeps the token exchange error it had before: reason and status, no
    /// suggestion.
    #[test]
    fn test_token_exchange_other_errors_get_no_namespace_hint() {
        use ags_protocol::error::{ErrorDetails, RuntimeError, RuntimeErrorKind};

        for (status, body) in [
            (400, r#"{"error":"invalid_request"}"#),
            (401, r#"{"error":"invalid_grant"}"#),
            (500, r#"{"error":"invalid_grant"}"#),
            (500, "Internal Server Error"),
            (400, "invalid_grant"),
        ] {
            let error = RuntimeError::from(AuthError::TokenExchangeFailed {
                status,
                body: body.to_string(),
                oauth_error: oauth_error_code(body),
            });
            let expected = RuntimeError {
                kind: RuntimeErrorKind::NotAuthenticated,
                message: "Token exchange failed".to_string(),
                details: Some(Box::new(ErrorDetails {
                    code: None,
                    reason: Some(body.to_string()),
                    detail: Some(format!("HTTP {status}")),
                    suggestion_kind: None,
                    tip: None,
                })),
                hint: None,
                trace: None,
            };
            assert_eq!(error, expected, "HTTP {status} with body {body}");
        }
    }

    fn invalid_grant_error() -> ags_protocol::error::RuntimeError {
        let body =
            r#"{"error":"invalid_grant","error_description":"invalid token or code verifier"}"#;
        ags_protocol::error::RuntimeError::from(AuthError::TokenExchangeFailed {
            status: 400,
            body: body.to_string(),
            oauth_error: oauth_error_code(body),
        })
    }

    /// On a Base URL with a built-in client, a login with a client ID the
    /// user set gets the advice to drop that ID; the rest of the error stays.
    #[test]
    fn test_invalid_grant_with_own_client_points_to_the_builtin_client() {
        let original = invalid_grant_error();
        let error =
            point_invalid_grant_to_builtin_client(original.clone(), Some("builtin-id"), "own-id");
        assert_eq!(
            error.hint.as_deref(),
            Some("IAM looks for your account in the namespace of the IAM client you signed in with, and this error usually means your account is in a different namespace. This Base URL has a built-in client for browser login: remove the client ID wherever you set it (drop --client-id, unset AGS_CLIENT_ID, and run ags config unset client-id), then run ags auth login again.")
        );
        assert_eq!(error.message, original.message);
        assert_eq!(error.details, original.details);
    }

    /// The namespace hint stays when the login already used the built-in
    /// client, or when the Base URL has none; other errors never change.
    #[test]
    fn test_builtin_client_advice_only_for_a_namespace_hint_with_another_client() {
        let namespace_hint = invalid_grant_error();
        for (builtin, used) in [(Some("builtin-id"), "builtin-id"), (None, "own-id")] {
            assert_eq!(
                point_invalid_grant_to_builtin_client(namespace_hint.clone(), builtin, used),
                namespace_hint,
                "builtin {builtin:?}, used {used}"
            );
        }
        // The built-in ID typed with hyphens or capitals is the same client.
        assert_eq!(
            point_invalid_grant_to_builtin_client(
                namespace_hint.clone(),
                Some("ba70ca015fa24d7782340756ccbca1a3"),
                "BA70CA01-5FA2-4D77-8234-0756CCBCA1A3",
            ),
            namespace_hint,
            "the built-in client written another way"
        );
        let other = ags_protocol::error::RuntimeError::from(AuthError::TokenExchangeFailed {
            status: 500,
            body: r#"{"error":"invalid_grant"}"#.to_string(),
            oauth_error: Some("invalid_grant".to_string()),
        });
        assert_eq!(
            point_invalid_grant_to_builtin_client(other.clone(), Some("builtin-id"), "own-id"),
            other
        );
    }

    #[test]
    fn test_keychain_token_parse_failed_runtime_message() {
        let serde_err = serde_json::from_str::<u32>("not a number").unwrap_err();
        let auth_err = AuthError::KeychainTokenParseFailed(serde_err);
        let runtime_err = ags_protocol::error::RuntimeError::from(auth_err);
        assert_eq!(
            runtime_err.message,
            "Stored credentials in the OS keychain are corrupted"
        );
    }
}
