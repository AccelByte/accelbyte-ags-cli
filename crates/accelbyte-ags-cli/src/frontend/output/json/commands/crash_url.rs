//! JSON renderer for `ags crash-reporting crash-url set` and
//! `ags crash-reporting crash-url get` output.

use crate::errors::CliError;
use crate::frontend::output::json::format_json;
use crate::frontend::{RenderOptions, RenderedOutput};
use ags_protocol::output::CrashUrlOutput;

/// Render either subcommand's outcome as its own JSON object on stdout.
pub(crate) fn render_crash_url_output(
    output: &CrashUrlOutput,
    _options: &RenderOptions,
) -> Result<RenderedOutput, CliError> {
    let value = serde_json::to_value(output).map_err(|e| {
        CliError::Internal(anyhow::anyhow!("failed to serialize crash URL output: {e}"))
    })?;
    Ok(RenderedOutput {
        stdout: Some(format_json(&value)?),
        stderr: None,
        is_stdout_first: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ags_protocol::output::{
        CrashUrlGetOutput, CrashUrlKind, CrashUrlSetOutput, CrashUrlStatus,
    };

    /// Parse the rendered stdout back into JSON.
    fn rendered_json(output: &CrashUrlOutput) -> serde_json::Value {
        let rendered = render_crash_url_output(output, &RenderOptions::default()).unwrap();
        assert!(
            rendered.stderr.is_none(),
            "JSON mode must not write to stderr"
        );
        serde_json::from_str(rendered.stdout.as_deref().unwrap()).unwrap()
    }

    #[test]
    fn test_set_json_carries_exactly_file_previous_url_status() {
        let output = CrashUrlOutput::Set(CrashUrlSetOutput {
            file: "/p/Config/DefaultEngine.ini".to_string(),
            previous: None,
            url: "https://x.io/adt-core/v1/public/namespaces/ns/crashreport/c".to_string(),
            status: CrashUrlStatus::Declined,
        });
        assert_eq!(
            rendered_json(&output),
            serde_json::json!({
                "file": "/p/Config/DefaultEngine.ini",
                "previous": null,
                "url": "https://x.io/adt-core/v1/public/namespaces/ns/crashreport/c",
                "status": "declined",
            })
        );
    }

    #[test]
    fn test_get_json_carries_exactly_file_value_kind() {
        let output = CrashUrlOutput::Get(CrashUrlGetOutput {
            file: "/p/Config/DefaultEngine.ini".to_string(),
            value: None,
            kind: CrashUrlKind::None,
        });
        assert_eq!(
            rendered_json(&output),
            serde_json::json!({
                "file": "/p/Config/DefaultEngine.ini",
                "value": null,
                "kind": "none",
            })
        );
    }
}
