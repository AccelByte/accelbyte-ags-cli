//! JSON renderer for `ags extend codegen` output.

use crate::errors::CliError;
use crate::frontend::output::json::format_json;
use crate::frontend::{RenderOptions, RenderedOutput};
use ags_protocol::output::CodegenOutput;

pub(crate) fn render_codegen_output(
    output: &CodegenOutput,
    _options: &RenderOptions,
) -> Result<RenderedOutput, CliError> {
    let value = serde_json::json!({
        "pack_dir": output.pack_dir,
        "sdk_path": output.sdk_path,
        "spec_dir": output.spec_dir,
        "image_version": output.image_version,
        "targets": output.targets,
        "services": output.services,
        "command": output.command,
    });
    Ok(RenderedOutput {
        stdout: Some(format_json(&value)?),
        stderr: None,
        is_stdout_first: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_json_envelope_contains_expected_keys() {
        let output = CodegenOutput {
            pack_dir: "/p".to_string(),
            sdk_path: "/sdk".to_string(),
            spec_dir: "/sdk/spec".to_string(),
            image_version: Some("2026.3.0".to_string()),
            targets: vec!["all".to_string()],
            services: vec!["guild".to_string()],
            command: "make all".to_string(),
        };
        let rendered = render_codegen_output(&output, &RenderOptions::default()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&rendered.stdout.unwrap()).unwrap();
        for key in [
            "pack_dir",
            "sdk_path",
            "spec_dir",
            "image_version",
            "targets",
            "services",
            "command",
        ] {
            assert!(value.get(key).is_some(), "missing key {key}");
        }
        assert_eq!(value["services"][0], "guild");
    }
}
