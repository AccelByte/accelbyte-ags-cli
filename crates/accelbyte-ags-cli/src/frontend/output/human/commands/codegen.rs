//! Human-readable renderer for `ags extend codegen` output.

use crate::errors::CliError;
use crate::frontend::style;
use crate::frontend::{RenderOptions, RenderedOutput};
use ags_protocol::output::CodegenOutput;

pub(crate) fn render_codegen_output(
    output: &CodegenOutput,
    options: &RenderOptions,
) -> Result<RenderedOutput, CliError> {
    if options.verbosity.is_quiet() {
        return Ok(RenderedOutput::default());
    }
    let color = style::is_stderr_enabled();
    let lines = [
        style::success(
            &format!(
                "Generated {} service(s) into {}",
                output.services.len(),
                output.sdk_path
            ),
            color,
        ),
        format!("  Services: {}", output.services.join(", ")),
        format!("  Targets:  {}", output.targets.join(" ")),
        format!(
            "{} Next: review the changes with git status in {}",
            style::fix_prefix(),
            output.sdk_path
        ),
    ];
    Ok(RenderedOutput {
        stdout: None,
        stderr: Some(lines.join("\n")),
        is_stdout_first: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CodegenOutput {
        CodegenOutput {
            pack_dir: "/p".to_string(),
            sdk_path: "/sdk".to_string(),
            spec_dir: "/sdk/spec".to_string(),
            image_version: Some("2026.3.0".to_string()),
            targets: vec!["all".to_string()],
            services: vec!["guild".to_string(), "lootbox".to_string()],
            command: "make all".to_string(),
        }
    }

    #[test]
    fn test_render_contains_service_count_services_and_sdk_path() {
        let rendered = render_codegen_output(&sample(), &RenderOptions::default()).unwrap();
        let stderr = rendered.stderr.unwrap();
        assert!(
            stderr.contains("Generated 2 service(s) into /sdk"),
            "{stderr}"
        );
        assert!(stderr.contains("guild, lootbox"), "{stderr}");
        assert!(stderr.contains("Next:"), "{stderr}");
        assert!(rendered.stdout.is_none());
    }

    #[test]
    fn test_quiet_returns_empty() {
        let options = RenderOptions {
            verbosity: ags_protocol::request::Verbosity::Quiet,
            ..RenderOptions::default()
        };
        let rendered = render_codegen_output(&sample(), &options).unwrap();
        assert!(rendered.stdout.is_none());
        assert!(rendered.stderr.is_none());
    }
}
