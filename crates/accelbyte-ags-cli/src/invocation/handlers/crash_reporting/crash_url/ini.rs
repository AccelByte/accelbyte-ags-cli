//! Read and edit the crash URL in an Unreal `DefaultEngine.ini`, and read
//! the lines of a named section for the project's other settings.
//!
//! An edit changes or adds one line and keeps every other byte: the other
//! lines, their line endings, the UTF-8 byte order mark and the final newline.

use std::path::Path;

use crate::errors::{CliError, ErrorMetadata};

/// The section the Crash Report Client reads its settings from.
const SECTION_HEADER: &str = "[CrashReportClient]";
/// The key that holds the URL crashes are sent to.
const URL_KEY: &str = "DataRouterUrl";
/// The UTF-8 byte order mark, as the first character of decoded text.
const UTF8_BOM: &str = "\u{feff}";
/// Byte order marks of UTF-16 text, little-endian and big-endian.
const UTF16_BOMS: [[u8; 2]; 2] = [[0xFF, 0xFE], [0xFE, 0xFF]];

/// The result of putting the crash URL into a file's text.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Upsert {
    /// The text already holds the URL, so nothing needs writing.
    Unchanged,
    /// The text with the URL in place.
    Edited(String),
}

/// One line of the file and the line ending after it (empty for a last line
/// with no newline).
#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    text: &'a str,
    ending: &'a str,
}

/// Decode a file's bytes as UTF-8. UTF-16 and other encodings are refused,
/// because the edit could not keep their bytes as they were.
pub(super) fn decode(bytes: Vec<u8>, file: &Path) -> Result<String, CliError> {
    if UTF16_BOMS.iter().any(|bom| bytes.starts_with(bom)) {
        return Err(encoding_error(format!(
            "'{}' is UTF-16; only UTF-8 files can be edited",
            file.display()
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| encoding_error(format!("'{}' is not valid UTF-8", file.display())))
}

/// The crash URL in `text`: the value of the first `DataRouterUrl` in the
/// first `[CrashReportClient]` section, without its quotes. An empty value
/// counts as no URL.
pub(super) fn crash_url_value(text: &str) -> Option<String> {
    let lines = split_lines(strip_bom(text).1);
    let (_, key) = locate(&lines);
    key.and_then(|index| value_of(lines[index].text))
        .map(str::to_string)
}

/// Put `DataRouterUrl="<url>"` into `text`, the line the ADT SDK writes.
///
/// An existing key is replaced in place. Without one, the line goes directly
/// after the section header; without the section, a blank line (unless the
/// last line is blank), the header and the line are appended. New lines take
/// the file's line ending: CRLF if the file has any, otherwise LF.
pub(super) fn upsert_crash_url(text: &str, url: &str) -> Upsert {
    let (bom, body) = strip_bom(text);
    let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let url_line = format!("{URL_KEY}=\"{url}\"");
    let mut lines = split_lines(body);

    match locate(&lines) {
        (_, Some(key)) => {
            if value_of(lines[key].text) == Some(url) {
                return Upsert::Unchanged;
            }
            lines[key].text = &url_line;
        }
        (Some(header), None) => {
            let ending = make_room_after(&mut lines[header], eol);
            lines.insert(
                header + 1,
                Line {
                    text: &url_line,
                    ending,
                },
            );
        }
        (None, None) => {
            let ending = match lines.last_mut() {
                Some(last) => make_room_after(last, eol),
                None => eol,
            };
            if lines
                .last()
                .is_some_and(|last| !last.text.trim().is_empty())
            {
                lines.push(Line {
                    text: "",
                    ending: eol,
                });
            }
            lines.push(Line {
                text: SECTION_HEADER,
                ending: eol,
            });
            lines.push(Line {
                text: &url_line,
                ending,
            });
        }
    }

    let mut edited = String::with_capacity(text.len() + url_line.len() + SECTION_HEADER.len() + 8);
    edited.push_str(bom);
    for line in &lines {
        edited.push_str(line.text);
        edited.push_str(line.ending);
    }
    Upsert::Edited(edited)
}

// ── Line model ──

/// Split the text after the byte order mark into lines, keeping each line's ending.
fn split_lines(body: &str) -> Vec<Line<'_>> {
    body.split_inclusive('\n')
        .map(|piece| {
            if let Some(text) = piece.strip_suffix("\r\n") {
                Line {
                    text,
                    ending: "\r\n",
                }
            } else if let Some(text) = piece.strip_suffix('\n') {
                Line { text, ending: "\n" }
            } else {
                Line {
                    text: piece,
                    ending: "",
                }
            }
        })
        .collect()
}

/// The byte order mark (or `""`) and the text after it.
fn strip_bom(text: &str) -> (&'static str, &str) {
    text.strip_prefix(UTF8_BOM)
        .map_or(("", text), |body| (UTF8_BOM, body))
}

/// Let a new line follow `line`, and return the ending the new line takes.
///
/// When `line` was the file's last line with no newline, it gets one and the
/// new line takes none, so the file still ends without a newline.
fn make_room_after<'a>(line: &mut Line<'a>, eol: &'a str) -> &'a str {
    if line.ending.is_empty() {
        line.ending = eol;
        ""
    } else {
        eol
    }
}

// ── Section and key lookup ──

/// The text of every line inside every section whose header is `header`, in
/// file order. The header is matched exactly, case included, after trimming
/// the line's spaces; a line that starts with `[` ends the section.
pub(super) fn section_lines<'a>(text: &'a str, header: &str) -> Vec<&'a str> {
    let mut inside = false;
    let mut found = Vec::new();
    for line in split_lines(strip_bom(text).1) {
        if line.text.trim_start().starts_with('[') {
            inside = line.text.trim() == header;
        } else if inside {
            found.push(line.text);
        }
    }
    found
}

/// The key of a `key=value` line: the text up to `=`, without surrounding spaces.
pub(super) fn key_of(text: &str) -> Option<&str> {
    text.split_once('=').map(|(key, _)| key.trim())
}

/// The index of the first `[CrashReportClient]` header (matched without
/// regard to case), and of the first `DataRouterUrl` line in that section.
fn locate(lines: &[Line<'_>]) -> (Option<usize>, Option<usize>) {
    let Some(header) = lines
        .iter()
        .position(|line| line.text.trim().eq_ignore_ascii_case(SECTION_HEADER))
    else {
        return (None, None);
    };
    let key = lines[header + 1..]
        .iter()
        .take_while(|line| !line.text.trim_start().starts_with('['))
        .position(|line| is_url_key(line.text))
        .map(|offset| header + 1 + offset);
    (Some(header), key)
}

/// Whether the line's key, up to `=`, is `DataRouterUrl` without regard to case.
fn is_url_key(text: &str) -> bool {
    key_of(text).is_some_and(|key| key.eq_ignore_ascii_case(URL_KEY))
}

/// The value after `=`, without surrounding quotes; `None` when it is empty.
pub(super) fn value_of(text: &str) -> Option<&str> {
    let (_, raw) = text.split_once('=')?;
    let raw = raw.trim();
    let value = raw
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(raw);
    (!value.is_empty()).then_some(value)
}

/// A usage error for a file the command cannot edit byte for byte.
fn encoding_error(message: String) -> CliError {
    CliError::Usage {
        message,
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(
            "Save the file as UTF-8 and run the command again",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";

    /// The edited text, failing the test when the upsert reports no change.
    fn edited(text: &str) -> String {
        match upsert_crash_url(text, URL) {
            Upsert::Edited(edited) => edited,
            Upsert::Unchanged => panic!("expected an edit for {text:?}"),
        }
    }

    /// The `Usage` message and suggestion of a refused file.
    fn refusal(result: Result<String, CliError>) -> (String, Option<String>) {
        match result {
            Err(CliError::Usage { message, metadata }) => {
                (message, metadata.and_then(|m| m.suggestion))
            }
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    #[test]
    fn upsert_appends_section_when_missing() {
        assert_eq!(
            edited("[/Script/Engine.RendererSettings]\nr.DefaultFeature.Bloom=True\n"),
            format!(
                "[/Script/Engine.RendererSettings]\nr.DefaultFeature.Bloom=True\n\n\
                 [CrashReportClient]\nDataRouterUrl=\"{URL}\"\n"
            )
        );
        // A blank last line is not doubled.
        assert_eq!(
            edited("A=1\n\n"),
            format!("A=1\n\n[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n")
        );
        // A file without a final newline still ends without one.
        assert_eq!(
            edited("A=1"),
            format!("A=1\n\n[CrashReportClient]\nDataRouterUrl=\"{URL}\"")
        );
        // An empty or new file gets the section alone.
        assert_eq!(
            edited(""),
            format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n")
        );
    }

    #[test]
    fn upsert_inserts_key_after_existing_section_header() {
        assert_eq!(
            edited("[CrashReportClient]\nbAgreeToCrashUpload=true\n[Other]\nA=1\n"),
            format!(
                "[CrashReportClient]\nDataRouterUrl=\"{URL}\"\nbAgreeToCrashUpload=true\n[Other]\nA=1\n"
            )
        );
        // A header on the last line with no newline: the file still ends without one.
        assert_eq!(
            edited("A=1\n[CrashReportClient]"),
            format!("A=1\n[CrashReportClient]\nDataRouterUrl=\"{URL}\"")
        );
    }

    #[test]
    fn upsert_replaces_existing_key_case_insensitively() {
        assert_eq!(
            edited("[crashreportclient]\nOther=1\n  datarouterurl = \"https://old.example/x\"\nLast=2\n"),
            format!("[crashreportclient]\nOther=1\nDataRouterUrl=\"{URL}\"\nLast=2\n")
        );
        // Only the first key in the section is replaced.
        assert_eq!(
            edited("[CrashReportClient]\nDataRouterUrl=a\nDataRouterUrl=b\n"),
            format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\nDataRouterUrl=b\n")
        );
    }

    #[test]
    fn upsert_keeps_crlf_line_endings() {
        // Appended lines take CRLF.
        assert_eq!(
            edited("[/Script/A]\r\nB=1\r\n"),
            format!("[/Script/A]\r\nB=1\r\n\r\n[CrashReportClient]\r\nDataRouterUrl=\"{URL}\"\r\n")
        );
        // An inserted line takes CRLF.
        assert_eq!(
            edited("[CrashReportClient]\r\nB=1\r\n"),
            format!("[CrashReportClient]\r\nDataRouterUrl=\"{URL}\"\r\nB=1\r\n")
        );
        // A replaced line keeps its own ending.
        assert_eq!(
            edited("[CrashReportClient]\r\nDataRouterUrl=\"old\"\r\nB=1\r\n"),
            format!("[CrashReportClient]\r\nDataRouterUrl=\"{URL}\"\r\nB=1\r\n")
        );
    }

    #[test]
    fn upsert_keeps_utf8_bom() {
        assert_eq!(
            edited("\u{feff}[CrashReportClient]\r\nDataRouterUrl=\"old\"\r\n"),
            format!("\u{feff}[CrashReportClient]\r\nDataRouterUrl=\"{URL}\"\r\n")
        );
        // The mark stays first when a section is appended.
        assert_eq!(
            edited("\u{feff}[A]\nB=1\n"),
            format!("\u{feff}[A]\nB=1\n\n[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n")
        );
        // No mark is added to a file without one.
        assert!(!edited("[A]\n").starts_with('\u{feff}'));
    }

    #[test]
    fn upsert_leaves_other_sections_byte_identical() {
        let before = "; Engine settings\r\n\
                      [/Script/EngineSettings.GameMapsSettings]\r\n\
                      GameDefaultMap=/Game/Maps/Main.Main\r\n\
                      \r\n\
                      [Other]\r\n\
                      DataRouterUrl=\"https://not-this-section.example\"\r\n\
                      \r\n\
                      [CrashReportClient]\r\n\
                      bAgreeToCrashUpload=true\r\n\
                      DataRouterUrl=\"https://old.example/x\"\r\n\
                      \r\n\
                      [Next]\r\n\
                      +Paths=%GAMEDIR%Content\r\n\
                      DataRouterUrl=after-the-section\r\n";
        let after = edited(before);
        let expected = before.replace(
            "DataRouterUrl=\"https://old.example/x\"",
            &format!("DataRouterUrl=\"{URL}\""),
        );
        assert_eq!(after, expected);
    }

    #[test]
    fn upsert_writes_value_quoted_like_the_sdk() {
        // The line the ADT SDK writes for this base URL, namespace and client ID.
        let sdk_line = "DataRouterUrl=\"https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d\"";
        assert_eq!(
            edited("[CrashReportClient]\n"),
            format!("[CrashReportClient]\n{sdk_line}\n")
        );
    }

    #[test]
    fn upsert_reports_unchanged_when_value_matches() {
        assert_eq!(
            upsert_crash_url(
                &format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n"),
                URL
            ),
            Upsert::Unchanged
        );
        // The same value written without quotes is the same value.
        assert_eq!(
            upsert_crash_url(&format!("[CrashReportClient]\nDataRouterUrl={URL}\n"), URL),
            Upsert::Unchanged
        );
    }

    #[test]
    fn utf16_file_is_refused() {
        let file = Path::new("Config").join("DefaultEngine.ini");
        for bytes in [
            vec![0xFF, 0xFE, b'[', 0x00, b'A', 0x00, b']', 0x00],
            vec![0xFE, 0xFF, 0x00, b'[', 0x00, b'A', 0x00, b']'],
        ] {
            assert_eq!(
                refusal(decode(bytes, &file)),
                (
                    format!(
                        "'{}' is UTF-16; only UTF-8 files can be edited",
                        file.display()
                    ),
                    Some("Save the file as UTF-8 and run the command again".to_string())
                )
            );
        }
    }

    #[test]
    fn test_non_utf8_file_is_refused() {
        let file = Path::new("Config").join("DefaultEngine.ini");
        assert_eq!(
            refusal(decode(vec![b'A', b'=', 0xC3, 0x28, b'\n'], &file)),
            (
                format!("'{}' is not valid UTF-8", file.display()),
                Some("Save the file as UTF-8 and run the command again".to_string())
            )
        );
    }

    #[test]
    fn test_utf8_with_bom_decodes_with_the_mark_kept() {
        let file = Path::new("DefaultEngine.ini");
        assert_eq!(
            decode(b"\xEF\xBB\xBF[A]\n".to_vec(), file).unwrap(),
            "\u{feff}[A]\n"
        );
    }

    #[test]
    fn test_crash_url_value_reads_first_key_of_first_section_without_quotes() {
        let text = "\u{feff}[Other]\r\nDataRouterUrl=\"https://other-section.example\"\r\n\
                    [crashreportclient]\r\nDATAROUTERURL = \"https://first.example\"\r\n\
                    DataRouterUrl=\"https://second.example\"\r\n";
        assert_eq!(
            crash_url_value(text).as_deref(),
            Some("https://first.example")
        );
    }

    #[test]
    fn test_crash_url_value_treats_missing_or_empty_value_as_none() {
        assert_eq!(crash_url_value(""), None);
        assert_eq!(crash_url_value("[CrashReportClient]\nA=1\n"), None);
        assert_eq!(
            crash_url_value("[CrashReportClient]\nDataRouterUrl=\n"),
            None
        );
        assert_eq!(
            crash_url_value("[CrashReportClient]\nDataRouterUrl=\"\"\n"),
            None
        );
    }
}
