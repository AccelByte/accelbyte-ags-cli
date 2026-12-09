//! The project's AGS SDK settings: the namespace, client ID and base URL that
//! `set` builds the crash URL from.
//!
//! The ADT SDK reads `Namespace`, `ClientId` and `BaseUrl` from
//! `[/Script/AccelByteUe4Sdk.AccelByteSettings]` in the engine settings, and
//! only from that default section, so this reader does the same. The AGS SDK's
//! environment sections (`AccelByteSettingsDev` and the others) are not read.

use std::path::Path;

use super::ini;
use crate::errors::{CliError, ErrorMetadata};

/// The section the AGS SDK's default settings live in.
const SDK_SECTION: &str = "[/Script/AccelByteUe4Sdk.AccelByteSettings]";
/// The settings file as the user sees it in the project, for fix lines.
const PROJECT_INI: &str = "Config/DefaultEngine.ini";
/// The keys `set` needs, in the order a missing-settings error names them.
const KEYS: [&str; 3] = ["Namespace", "ClientId", "BaseUrl"];
/// Index of `ClientId` in [`KEYS`].
const CLIENT_ID: usize = 1;
/// Index of `BaseUrl` in [`KEYS`].
const BASE_URL: usize = 2;

/// The values `set` builds the crash URL from.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SdkSettings {
    pub(super) namespace: String,
    pub(super) client_id: String,
    pub(super) base_url: String,
}

/// Read the settings from the text of `file`; `client_id_flag` (`--client-id`)
/// overrides `ClientId`.
///
/// Each value has its spaces trimmed, one pair of surrounding double quotes
/// removed, and its spaces trimmed again; the base URL also loses one
/// trailing `/`. An empty value counts as missing. Keys match without regard
/// to case, as the engine's keys do. A key set more than once in the section
/// (across every copy of it) is refused, because the command cannot know which
/// value the engine uses. `ClientId` is the exception when `--client-id` is
/// given: the flag's value replaces every `ClientId` line, so repeats are not
/// an error. Every missing key is named in one error.
pub(super) fn read_sdk_settings(
    text: &str,
    file: &Path,
    client_id_flag: Option<&str>,
) -> Result<SdkSettings, CliError> {
    let mut values: [Option<String>; 3] = Default::default();
    let mut seen = [false; 3];
    for line in ini::section_lines(text, SDK_SECTION) {
        let Some(index) = ini::key_of(line)
            .and_then(|key| KEYS.iter().position(|name| name.eq_ignore_ascii_case(key)))
        else {
            continue;
        };
        // The flag replaces `ClientId`, so its lines are not read at all.
        if index == CLIENT_ID && client_id_flag.is_some() {
            continue;
        }
        if seen[index] {
            return Err(duplicate_key(KEYS[index], file));
        }
        seen[index] = true;
        values[index] = clean_value(line, index == BASE_URL);
    }
    if let Some(client_id) = client_id_flag {
        values[CLIENT_ID] = Some(client_id.to_string());
    }

    match values {
        [Some(namespace), Some(client_id), Some(base_url)] => Ok(SdkSettings {
            namespace,
            client_id,
            base_url,
        }),
        values => {
            let missing: Vec<&str> = KEYS
                .iter()
                .zip(&values)
                .filter(|(_, value)| value.is_none())
                .map(|(key, _)| *key)
                .collect();
            Err(missing_keys(&missing, file))
        }
    }
}

/// The value of a `key=value` line, cleaned; `None` when it is empty.
fn clean_value(line: &str, is_base_url: bool) -> Option<String> {
    let value = ini::value_of(line)?.trim();
    let value = if is_base_url {
        value.strip_suffix('/').unwrap_or(value)
    } else {
        value
    };
    (!value.is_empty()).then(|| value.to_string())
}

/// Refuse settings that lack `missing`, naming each key and the file.
fn missing_keys(missing: &[&str], file: &Path) -> CliError {
    let mut suggestion = format!("Set them under {SDK_SECTION} in {PROJECT_INI}");
    if missing.contains(&KEYS[CLIENT_ID]) {
        suggestion.push_str(", or pass --client-id");
    }
    CliError::Usage {
        message: format!(
            "Missing {} under {SDK_SECTION} in {}",
            missing.join(", "),
            file.display()
        ),
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(suggestion))),
    }
}

/// Refuse a key the section sets more than once.
fn duplicate_key(key: &str, file: &Path) -> CliError {
    CliError::Usage {
        message: format!(
            "{key} is set more than once under {SDK_SECTION} in {}",
            file.display()
        ),
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(format!(
            "Keep one {key} line under {SDK_SECTION} in {PROJECT_INI}"
        )))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/work/MyGame/Config/DefaultEngine.ini";

    /// The settings read from `text` with no `--client-id`.
    fn read(text: &str) -> Result<SdkSettings, CliError> {
        read_sdk_settings(text, Path::new(FILE), None)
    }

    /// The `Usage` message and suggestion of a refused file.
    fn refusal(result: Result<SdkSettings, CliError>) -> (String, Option<String>) {
        match result {
            Err(CliError::Usage { message, metadata }) => {
                (message, metadata.and_then(|m| m.suggestion))
            }
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    /// The settings `set` builds the demo URL from.
    fn demo() -> SdkSettings {
        SdkSettings {
            namespace: "mygame".to_string(),
            client_id: "0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d".to_string(),
            base_url: "https://demo.accelbyte.io".to_string(),
        }
    }

    #[test]
    fn sdk_settings_reads_namespace_client_id_and_base_url() {
        let text = "[/Script/EngineSettings.GameMapsSettings]\r\n\
                    Namespace=not-this-section\r\n\
                    \r\n\
                    [/Script/AccelByteUe4Sdk.AccelByteSettings]\r\n\
                    ; the game's AGS settings\r\n\
                    ClientId=0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d\r\n\
                    clientsecret=\r\n\
                    namespace=mygame\r\n\
                    BaseUrl=https://demo.accelbyte.io\r\n\
                    \r\n\
                    [CrashReportClient]\r\n\
                    BaseUrl=https://not-this-section.example\r\n";
        assert_eq!(read(text).unwrap(), demo());
        // A UTF-8 byte order mark before the section does not hide it.
        assert_eq!(read(&format!("\u{feff}{text}")).unwrap(), demo());
    }

    #[test]
    fn sdk_settings_strips_spaces_quotes_and_trailing_slash() {
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    Namespace =  mygame  \n\
                    ClientId=\" 0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d \"\n\
                    BaseUrl = \"https://demo.accelbyte.io/\"\n";
        assert_eq!(read(text).unwrap(), demo());
        // Only one trailing slash goes; the URL builder trims the rest.
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    Namespace=mygame\nClientId=c\nBaseUrl=https://demo.accelbyte.io//\n";
        assert_eq!(read(text).unwrap().base_url, "https://demo.accelbyte.io/");
    }

    #[test]
    fn sdk_settings_ignores_environment_sections() {
        let mut text = String::new();
        for environment in ["Dev", "Cert", "Prod", "Sandbox", "Integration", "QA"] {
            text.push_str(&format!(
                "[/Script/AccelByteUe4Sdk.AccelByteSettings{environment}]\n\
                 Namespace=game-{environment}\nClientId=client-{environment}\n\
                 BaseUrl=https://{environment}.example\n"
            ));
        }
        // The name is matched with its case, so another spelling is another section.
        text.push_str(
            "[/script/accelbyteue4sdk.accelbytesettings]\n\
             Namespace=lower\nClientId=lower\nBaseUrl=https://lower.example\n",
        );
        text.push_str(
            "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
             Namespace=mygame\nClientId=0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d\n\
             BaseUrl=https://demo.accelbyte.io\n",
        );
        assert_eq!(read(&text).unwrap(), demo());
    }

    #[test]
    fn sdk_settings_refuses_a_key_set_twice() {
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    Namespace=mygame\nClientId=first\n\
                    [/Script/Engine.RendererSettings]\nA=1\n\
                    [/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    clientid=second\nBaseUrl=https://demo.accelbyte.io\n";
        assert_eq!(
            refusal(read(text)),
            (
                format!(
                    "ClientId is set more than once under \
                     [/Script/AccelByteUe4Sdk.AccelByteSettings] in {FILE}"
                ),
                Some(
                    "Keep one ClientId line under [/Script/AccelByteUe4Sdk.AccelByteSettings] \
                     in Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn sdk_settings_client_id_flag_skips_a_duplicate_client_id() {
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    Namespace=mygame\n\
                    ClientId=first\n\
                    BaseUrl=https://demo.accelbyte.io\n\
                    ClientId=second\n";
        let settings = read_sdk_settings(text, Path::new(FILE), Some("flag-id")).unwrap();
        assert_eq!(settings.client_id, "flag-id");
        assert_eq!(settings.namespace, "mygame");
        assert_eq!(settings.base_url, "https://demo.accelbyte.io");
    }

    #[test]
    fn sdk_settings_refuses_a_duplicate_namespace_with_client_id_flag() {
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                    Namespace=mygame\n\
                    BaseUrl=https://demo.accelbyte.io\n\
                    namespace=other\n";
        assert_eq!(
            refusal(read_sdk_settings(text, Path::new(FILE), Some("flag-id"))),
            (
                format!(
                    "Namespace is set more than once under \
                     [/Script/AccelByteUe4Sdk.AccelByteSettings] in {FILE}"
                ),
                Some(
                    "Keep one Namespace line under [/Script/AccelByteUe4Sdk.AccelByteSettings] \
                     in Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }

    #[test]
    fn sdk_settings_reports_every_missing_key_in_order() {
        // No section, and a section whose values are all empty: every key is missing.
        for text in [
            "",
            "[/Script/AccelByteUe4Sdk.AccelByteSettings]\nBaseUrl=/\nClientId=\"\"\nNamespace= \n",
        ] {
            assert_eq!(
                refusal(read(text)),
                (
                    format!(
                        "Missing Namespace, ClientId, BaseUrl under \
                         [/Script/AccelByteUe4Sdk.AccelByteSettings] in {FILE}"
                    ),
                    Some(
                        "Set them under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
                         Config/DefaultEngine.ini, or pass --client-id"
                            .to_string()
                    )
                ),
                "text {text:?}"
            );
        }

        // With --client-id, ClientId is never missing, and the fix does not suggest it.
        let text = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\nNamespace=mygame\n";
        assert_eq!(
            refusal(read_sdk_settings(text, Path::new(FILE), Some("c"))),
            (
                format!(
                    "Missing BaseUrl under [/Script/AccelByteUe4Sdk.AccelByteSettings] in {FILE}"
                ),
                Some(
                    "Set them under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
                     Config/DefaultEngine.ini"
                        .to_string()
                )
            )
        );
    }
}
