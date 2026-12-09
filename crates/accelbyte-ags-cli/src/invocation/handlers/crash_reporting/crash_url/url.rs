//! The AGS crash reporting URL: how it is built, and how a value is told
//! apart from another crash backend's URL.

use ags_protocol::output::CrashUrlKind;

use crate::errors::{CliError, ErrorMetadata};
use crate::invocation::handlers::extend::app_ui::upload::validate_safe_component;

/// Path that marks an ADT v2 crash URL; the URL this command builds carries it.
const ADT_V2_PATH: &str = "/adt-core/v1/public/namespaces/";
/// Path that marks an ADT v1 (BlackBox) crash URL, together with [`ADT_V1_ROUTE`].
const ADT_V1_PATH: &str = "/data/public/namespaces/";
/// Route that marks an ADT v1 (BlackBox) crash URL, together with [`ADT_V1_PATH`].
const ADT_V1_ROUTE: &str = "/crashreport";
/// Settings key the namespace is read from.
const NAMESPACE_KEY: &str = "Namespace";
/// Settings key the client ID is read from when `--client-id` is not given.
const CLIENT_ID_KEY: &str = "ClientId";

/// Where the client ID given to [`build_crash_url`] came from, which decides
/// what an error about it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientIdSource {
    /// `--client-id`.
    Flag,
    /// `ClientId` in the project's AGS SDK settings.
    Settings,
}

/// Build the URL the Unreal Crash Report Client posts crashes to, in the
/// format the ADT SDK writes.
///
/// The namespace and client ID are written inside quotes on one INI line, so
/// both are limited to letters, digits, `.`, `_` and `-`. A value from the
/// settings is reported against its settings line; a client ID from
/// `--client-id` is reported against the flag.
pub(super) fn build_crash_url(
    base_url: &str,
    namespace: &str,
    client_id: &str,
    client_id_source: ClientIdSource,
) -> Result<String, CliError> {
    match client_id_source {
        ClientIdSource::Flag => validate_safe_component(client_id, "client-id")?,
        ClientIdSource::Settings => check_setting_value(CLIENT_ID_KEY, client_id)?,
    }
    check_setting_value(NAMESPACE_KEY, namespace)?;
    let base_url = checked_base_url(base_url)?;
    Ok(format!(
        "{base_url}{ADT_V2_PATH}{namespace}/crashreport/{client_id}"
    ))
}

/// Whether `value` points at AGS crash reporting, by the same rule the ADT SDK
/// uses to decide which values it may replace: the v2 path, or the v1 path with its
/// crash-report route.
pub(super) fn url_kind(value: &str) -> CrashUrlKind {
    let is_v2 = value.contains(ADT_V2_PATH);
    let is_v1 = value.contains(ADT_V1_PATH) && value.contains(ADT_V1_ROUTE);
    if is_v2 || is_v1 {
        CrashUrlKind::Ags
    } else {
        CrashUrlKind::Other
    }
}

/// Refuse a settings value that holds `..` or a character other than letters,
/// digits, `.`, `_` and `-`, naming `key` as the settings spell it. The
/// settings reader counts an empty value as missing, so `value` is not empty.
fn check_setting_value(key: &str, value: &str) -> Result<(), CliError> {
    let message = if value.contains("..") {
        format!("{key} under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains '..': '{value}'")
    } else if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
    {
        format!(
            "{key} under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains invalid \
             characters: '{value}' (only letters, digits, '.', '-', and '_' are allowed)"
        )
    } else {
        return Ok(());
    };
    Err(CliError::Usage {
        message,
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(format!(
            "Fix the {key} line under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
             Config/DefaultEngine.ini"
        )))),
    })
}

/// `base_url` without its trailing slash, refused when it is not an http or
/// https URL or holds a character that would break the quoted INI line.
fn checked_base_url(base_url: &str) -> Result<&str, CliError> {
    let breaks_line = base_url
        .chars()
        .any(|c| c == '"' || c.is_whitespace() || c.is_control());
    if breaks_line || !ags_runtime::runtime::config::is_valid_base_url(base_url) {
        return Err(CliError::Usage {
            message: format!("Base URL '{base_url}' is not a valid http or https URL"),
            metadata: Some(Box::new(ErrorMetadata::with_suggestion(
                "Set BaseUrl under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
                 Config/DefaultEngine.ini",
            ))),
        });
    }
    Ok(base_url.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE_URL: &str = "https://demo.accelbyte.io";
    const CLIENT_ID: &str = "0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";
    const URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";

    /// The `Usage` message and suggestion of a refused input, failing the test
    /// on any other outcome.
    fn usage_error(result: Result<String, CliError>) -> (String, Option<String>) {
        match result {
            Err(CliError::Usage { message, metadata }) => {
                (message, metadata.and_then(|m| m.suggestion))
            }
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn crash_url_joins_base_namespace_and_client_id() {
        assert_eq!(
            build_crash_url(BASE_URL, "mygame", CLIENT_ID, ClientIdSource::Settings).unwrap(),
            URL
        );
    }

    #[test]
    fn crash_url_trims_trailing_slash_from_base_url() {
        assert_eq!(
            build_crash_url(
                "https://demo.accelbyte.io//",
                "mygame",
                CLIENT_ID,
                ClientIdSource::Settings
            )
            .unwrap(),
            URL
        );
    }

    #[test]
    fn namespace_from_settings_with_slash_names_the_settings_line() {
        assert_eq!(
            usage_error(build_crash_url(
                BASE_URL,
                "my/game",
                CLIENT_ID,
                ClientIdSource::Settings
            )),
            (
                "Namespace under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains invalid \
                 characters: 'my/game' (only letters, digits, '.', '-', and '_' are allowed)"
                    .to_string(),
                Some(
                    "Fix the Namespace line under [/Script/AccelByteUe4Sdk.AccelByteSettings] \
                     in Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn namespace_from_settings_with_dot_dot_names_the_settings_line() {
        assert_eq!(
            usage_error(build_crash_url(
                BASE_URL,
                "my..game",
                CLIENT_ID,
                ClientIdSource::Settings
            )),
            (
                "Namespace under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains '..': \
                 'my..game'"
                    .to_string(),
                Some(
                    "Fix the Namespace line under [/Script/AccelByteUe4Sdk.AccelByteSettings] \
                     in Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn client_id_from_settings_with_space_names_the_settings_line() {
        assert_eq!(
            usage_error(build_crash_url(
                BASE_URL,
                "mygame",
                "abc def",
                ClientIdSource::Settings
            )),
            (
                "ClientId under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains invalid \
                 characters: 'abc def' (only letters, digits, '.', '-', and '_' are allowed)"
                    .to_string(),
                Some(
                    "Fix the ClientId line under [/Script/AccelByteUe4Sdk.AccelByteSettings] \
                     in Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn client_id_flag_with_quote_names_the_flag() {
        // The flag's value keeps the flag check shared with `extend`, which has
        // no fix line.
        assert_eq!(
            usage_error(build_crash_url(
                BASE_URL,
                "mygame",
                "abc\"def",
                ClientIdSource::Flag
            )),
            (
                "--client-id contains invalid characters: 'abc\"def' \
                 (only letters, digits, '.', '-', and '_' are allowed)"
                    .to_string(),
                None
            )
        );
    }

    #[test]
    fn test_base_url_that_would_break_the_ini_line_is_refused() {
        for base_url in [
            "https://demo.accelbyte.io\"",
            "https://demo.accelbyte.io/a b",
            "https://demo.accelbyte.io/\n",
            "demo.accelbyte.io",
        ] {
            assert_eq!(
                usage_error(build_crash_url(
                    base_url,
                    "mygame",
                    CLIENT_ID,
                    ClientIdSource::Settings
                )),
                (
                    format!("Base URL '{base_url}' is not a valid http or https URL"),
                    Some(
                        "Set BaseUrl under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
                         Config/DefaultEngine.ini"
                            .to_string()
                    )
                ),
                "base URL {base_url:?}"
            );
        }
    }

    #[test]
    fn classify_v2_ags_url_as_ags() {
        assert_eq!(url_kind(URL), CrashUrlKind::Ags);
    }

    #[test]
    fn classify_v1_blackbox_url_as_ags() {
        assert_eq!(
            url_kind(
                "https://blackbox.accelbyte.io/data/public/namespaces/mygame/crashreport/apikey"
            ),
            CrashUrlKind::Ags
        );
    }

    #[test]
    fn classify_other_url_as_other() {
        assert_eq!(
            url_kind("https://crash.studio.example/submit"),
            CrashUrlKind::Other
        );
        // The v1 path alone, without its crash-report route, is another backend's.
        assert_eq!(
            url_kind("https://files.studio.example/data/public/namespaces/mygame/upload"),
            CrashUrlKind::Other
        );
    }
}
