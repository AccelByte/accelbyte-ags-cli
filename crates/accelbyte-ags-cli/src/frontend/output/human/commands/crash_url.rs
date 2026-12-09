//! Human-readable renderer for `ags crash-reporting crash-url set` and
//! `ags crash-reporting crash-url get` output.

use crate::errors::CliError;
use crate::frontend::output::human::templates::render_inspect_text;
use crate::frontend::style;
use crate::frontend::{RenderOptions, RenderedOutput};
use ags_protocol::output::{
    CrashUrlGetOutput, CrashUrlKind, CrashUrlOutput, CrashUrlSetOutput, CrashUrlStatus, FieldEntry,
};

/// What `get` says, on stderr, when the project has no crash URL.
const NOT_SET: &str = "No crash upload URL set in this project";

/// Render either subcommand's outcome.
pub(crate) fn render_crash_url_output(
    output: &CrashUrlOutput,
    options: &RenderOptions,
) -> Result<RenderedOutput, CliError> {
    match output {
        CrashUrlOutput::Set(set) => Ok(render_set(set, options)),
        CrashUrlOutput::Get(get) => Ok(render_get(get, options)),
    }
}

/// Render `set` as an action result on stderr; quiet mode prints nothing.
fn render_set(output: &CrashUrlSetOutput, options: &RenderOptions) -> RenderedOutput {
    if options.verbosity.is_quiet() {
        return RenderedOutput::default();
    }
    RenderedOutput {
        stdout: None,
        stderr: Some(set_text(output, style::is_stderr_enabled())),
        is_stdout_first: false,
    }
}

/// The headline for the outcome, then the URL lines in ragged `Label: value` form.
fn set_text(output: &CrashUrlSetOutput, color: bool) -> String {
    let mut lines = Vec::new();
    match output.status {
        CrashUrlStatus::Written => {
            lines.push(style::success(
                &format!("Set the crash URL in {}", output.file),
                color,
            ));
            lines.push(format!("    URL: {}", output.url));
            if let Some(previous) = &output.previous {
                lines.push(format!("    Previous: {previous}"));
            }
        }
        CrashUrlStatus::Unchanged => {
            lines.push(style::info(
                &format!("The crash URL in {} is already set", output.file),
                color,
            ));
            lines.push(format!("    URL: {}", output.url));
        }
        CrashUrlStatus::Declined => {
            lines.push(style::warning(
                &format!("Kept the crash URL in {}", output.file),
                color,
            ));
            if let Some(previous) = &output.previous {
                lines.push(format!("    URL: {previous}"));
            }
        }
    }
    lines.join("\n")
}

/// Render `get` as an inspect view on stdout, where a script can read it.
///
/// A project with no crash URL gets two lines on stderr instead, the reason
/// the command exits with code 1; they are printed in quiet mode too.
fn render_get(output: &CrashUrlGetOutput, options: &RenderOptions) -> RenderedOutput {
    let Some(value) = &output.value else {
        return RenderedOutput {
            stdout: None,
            stderr: Some(not_set_text(&output.file)),
            is_stdout_first: false,
        };
    };
    RenderedOutput {
        stdout: Some(get_text(
            output,
            value,
            options.verbosity.is_quiet(),
            style::is_stdout_enabled(),
        )),
        stderr: None,
        is_stdout_first: true,
    }
}

/// The two lines `get` prints when the project has no crash URL.
fn not_set_text(file: &str) -> String {
    format!("{NOT_SET}\n    File: {file}")
}

/// The `Crash URL` heading (dropped when quiet), then the file, value and kind.
fn get_text(output: &CrashUrlGetOutput, value: &str, quiet: bool, color: bool) -> String {
    let fields = [
        FieldEntry {
            label: "File".to_string(),
            value: output.file.clone(),
        },
        FieldEntry {
            label: "Value".to_string(),
            value: value.to_string(),
        },
        FieldEntry {
            label: "Kind".to_string(),
            value: kind_label(output.kind).to_string(),
        },
    ];
    render_inspect_text("Crash URL", &fields, &[], quiet, color)
}

/// The word `get` prints for a kind, the same word the JSON output carries.
fn kind_label(kind: CrashUrlKind) -> &'static str {
    match kind {
        CrashUrlKind::Ags => "ags",
        CrashUrlKind::Other => "other",
        CrashUrlKind::None => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "/work/MyGame/Config/DefaultEngine.ini";
    const URL: &str =
        "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/abc";
    const STUDIO_URL: &str = "https://crash.studio.example/submit";

    /// A `set` outcome with the given status and previous value.
    fn set_output(status: CrashUrlStatus, previous: Option<&str>) -> CrashUrlSetOutput {
        CrashUrlSetOutput {
            file: FILE.to_string(),
            previous: previous.map(str::to_string),
            url: URL.to_string(),
            status,
        }
    }

    /// A `get` outcome with the given value and kind.
    fn get_output(value: Option<&str>, kind: CrashUrlKind) -> CrashUrlGetOutput {
        CrashUrlGetOutput {
            file: FILE.to_string(),
            value: value.map(str::to_string),
            kind,
        }
    }

    #[test]
    fn test_written_renders_headline_url_and_previous() {
        assert_eq!(
            set_text(
                &set_output(CrashUrlStatus::Written, Some(STUDIO_URL)),
                false
            ),
            format!(
                "\u{2714} Set the crash URL in {FILE}\n    URL: {URL}\n    Previous: {STUDIO_URL}"
            )
        );
    }

    #[test]
    fn test_written_without_previous_omits_previous_line() {
        assert_eq!(
            set_text(&set_output(CrashUrlStatus::Written, None), false),
            format!("\u{2714} Set the crash URL in {FILE}\n    URL: {URL}")
        );
    }

    #[test]
    fn test_unchanged_renders_info_headline() {
        assert_eq!(
            set_text(&set_output(CrashUrlStatus::Unchanged, Some(URL)), false),
            format!("\u{203a} The crash URL in {FILE} is already set\n    URL: {URL}")
        );
    }

    #[test]
    fn test_declined_renders_warning_with_kept_url() {
        assert_eq!(
            set_text(
                &set_output(CrashUrlStatus::Declined, Some(STUDIO_URL)),
                false
            ),
            format!("! Kept the crash URL in {FILE}\n    URL: {STUDIO_URL}")
        );
    }

    #[test]
    fn test_set_renders_on_stderr_only() {
        let output = CrashUrlOutput::Set(set_output(CrashUrlStatus::Written, None));
        let rendered = render_crash_url_output(&output, &RenderOptions::default()).unwrap();
        assert!(rendered.stdout.is_none(), "set must not write to stdout");
        assert!(rendered.stderr.is_some(), "set must report on stderr");
    }

    #[test]
    fn test_set_quiet_renders_nothing() {
        let options = RenderOptions {
            verbosity: ags_protocol::request::Verbosity::Quiet,
            ..RenderOptions::default()
        };
        let output = CrashUrlOutput::Set(set_output(CrashUrlStatus::Written, None));
        let rendered = render_crash_url_output(&output, &options).unwrap();
        assert!(rendered.stdout.is_none());
        assert!(rendered.stderr.is_none());
    }

    #[test]
    fn test_get_renders_on_stdout_only() {
        let output = CrashUrlOutput::Get(get_output(Some(STUDIO_URL), CrashUrlKind::Other));
        let rendered = render_crash_url_output(&output, &RenderOptions::default()).unwrap();
        assert!(rendered.stderr.is_none(), "get must not write to stderr");
        assert!(
            rendered.stdout.is_some(),
            "get must print its result on stdout"
        );
    }

    #[test]
    fn test_get_renders_inspect_view() {
        assert_eq!(
            get_text(
                &get_output(Some(STUDIO_URL), CrashUrlKind::Other),
                STUDIO_URL,
                false,
                false
            ),
            format!(
                "\u{203a} Crash URL\n    File:   {FILE}\n    Value:  {STUDIO_URL}\n    Kind:   other"
            )
        );
    }

    #[test]
    fn test_get_without_value_says_not_set_on_stderr() {
        let quiet = RenderOptions {
            verbosity: ags_protocol::request::Verbosity::Quiet,
            ..RenderOptions::default()
        };
        for options in [RenderOptions::default(), quiet] {
            let output = CrashUrlOutput::Get(get_output(None, CrashUrlKind::None));
            let rendered = render_crash_url_output(&output, &options).unwrap();
            assert_eq!(rendered.stdout, None);
            assert_eq!(
                rendered.stderr.as_deref(),
                Some(format!("No crash upload URL set in this project\n    File: {FILE}").as_str())
            );
        }
    }

    #[test]
    fn test_get_quiet_keeps_fields_and_drops_heading() {
        assert_eq!(
            get_text(&get_output(Some(URL), CrashUrlKind::Ags), URL, true, false),
            format!("    File:   {FILE}\n    Value:  {URL}\n    Kind:   ags")
        );
    }

    #[test]
    fn test_kind_label_matches_json_words() {
        for kind in [CrashUrlKind::Ags, CrashUrlKind::Other, CrashUrlKind::None] {
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                serde_json::json!(kind_label(kind))
            );
        }
    }
}
