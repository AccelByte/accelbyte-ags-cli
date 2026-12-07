//! Handler for `ags extend codegen`.
//!
//! Runs the `Makefile` of an Extend codegen template pack to generate an SDK
//! module for a custom service. The generation itself stays in the pack and
//! in the `accelbyte/extend-codegen-cli` image; this command validates the
//! inputs, builds the `make` command line (through WSL on Windows), runs it
//! with a bounded timeout, and reports the result.

pub(crate) mod plan;

use std::path::PathBuf;
use std::time::Duration;

use clap::ArgMatches;

use crate::errors::{CliError, ErrorMetadata};
use crate::frontend::style;
use crate::frontend::{write_stderr, write_stderr_line};
use crate::invocation::confirm::{confirm_or_refuse, read_line_from_stdin, Confirmation};
use crate::invocation::context::FrontendContext;
use crate::invocation::flags::GlobalFlags;
use crate::invocation::InvocationOutcome;
use ags_protocol::output::{CodegenOutput, CommandOutput};
use ags_runtime::support::process::{wait_with_timeout, WaitError};
use ags_runtime::support::strings::{strip_terminal_control_sequences, truncate_display_text};

use plan::{build_plan, CodegenPlan, CodegenRequest, Host};

/// Maximum wall-clock time for one generation run.
///
/// A run renders every service in parallel and may pull helper images on
/// first use, so it is far slower than a git clone. One hour catches a hung
/// docker daemon without cutting off a large run.
const CODEGEN_TIMEOUT: Duration = Duration::from_secs(3600);

/// Cap on stderr bytes echoed back in an error message.
const STDERR_DISPLAY_LIMIT: usize = 512;

/// Execute the `codegen` command.
///
/// Args are pre-parsed by the `extend` dispatcher.
pub(crate) fn handle_codegen(
    matches: &ArgMatches,
    flags: &GlobalFlags,
    frontend: &mut dyn crate::frontend::Frontend,
    frontend_context: &FrontendContext,
) -> Result<InvocationOutcome, CliError> {
    let request = request_from_matches(matches);
    let plan = build_plan(&request, Host::detect())?;

    if flags.is_dry_run {
        return dry_run_preview(&request, &plan);
    }

    for warning in &plan.warnings {
        write_stderr_line(&style::warning(warning, style::is_stderr_enabled()));
    }
    confirm_run(&request, &plan, flags, frontend_context)?;
    if let Some(staged) = &plan.staged_spec {
        plan::stage_spec(staged)?;
    }
    run_make(&plan)?;

    let output = output_for(&request, &plan);
    frontend.render(&CommandOutput::Codegen(output))?;
    Ok(InvocationOutcome::Complete)
}

/// Read the parsed flags into a [`CodegenRequest`].
fn request_from_matches(matches: &ArgMatches) -> CodegenRequest {
    let sdk_path = path_flag(matches, "sdk-path");
    let spec_dir = matches
        .get_one::<String>("spec-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| sdk_path.join("spec"));
    CodegenRequest {
        pack_dir: path_flag(matches, "pack-dir"),
        sdk_path,
        spec_dir,
        spec_file: matches.get_one::<String>("spec").map(PathBuf::from),
        service: matches.get_one::<String>("service").cloned(),
        image_version: matches.get_one::<String>("image-version").cloned(),
        targets: matches
            .get_many::<String>("target")
            .map(|values| values.cloned().collect())
            .unwrap_or_default(),
        extra_vars: matches
            .get_many::<String>("var")
            .map(|values| values.cloned().collect())
            .unwrap_or_default(),
    }
}

/// A required path flag as a [`PathBuf`] (clap enforces presence).
fn path_flag(matches: &ArgMatches, name: &str) -> PathBuf {
    matches
        .get_one::<String>(name)
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Build the structured output for a finished run.
fn output_for(request: &CodegenRequest, plan: &CodegenPlan) -> CodegenOutput {
    CodegenOutput {
        pack_dir: request.pack_dir.display().to_string(),
        sdk_path: request.sdk_path.display().to_string(),
        spec_dir: request.spec_dir.display().to_string(),
        image_version: request.image_version.clone(),
        targets: effective_targets(request),
        services: plan.services.clone(),
        command: plan.command_line(),
    }
}

/// The targets that actually run: the explicit list, or the default.
fn effective_targets(request: &CodegenRequest) -> Vec<String> {
    if request.targets.is_empty() {
        vec![plan::DEFAULT_TARGET.to_string()]
    } else {
        request.targets.clone()
    }
}

/// Show what would run, without running it.
fn dry_run_preview(
    request: &CodegenRequest,
    plan: &CodegenPlan,
) -> Result<InvocationOutcome, CliError> {
    let color = style::is_stderr_enabled();
    write_stderr_line(&style::info("Dry run — nothing will be generated", color));
    write_stderr_line(&format!("  Pack:          {}", request.pack_dir.display()));
    write_stderr_line(&format!("  SDK path:      {}", request.sdk_path.display()));
    write_stderr_line(&format!("  Spec dir:      {}", request.spec_dir.display()));
    write_stderr_line(&format!(
        "  Image version: {}",
        request
            .image_version
            .as_deref()
            .unwrap_or("(none; CODEGEN_PATH from --var)")
    ));
    if let Some(staged) = &plan.staged_spec {
        write_stderr_line(&format!(
            "  Stage spec:    {} -> {}",
            staged.from.display(),
            staged.to.display()
        ));
    }
    write_stderr_line(&format!("  Services:      {}", plan.services.join(", ")));
    write_stderr_line(&format!(
        "  Targets:       {}",
        effective_targets(request).join(" ")
    ));
    write_stderr_line(&format!("  Command:       {}", plan.command_line()));
    for warning in &plan.warnings {
        write_stderr_line(&style::warning(warning, color));
    }
    Ok(InvocationOutcome::Complete)
}

/// Ask before writing into the SDK checkout.
fn confirm_run(
    request: &CodegenRequest,
    plan: &CodegenPlan,
    flags: &GlobalFlags,
    frontend_context: &FrontendContext,
) -> Result<(), CliError> {
    let prompt = format!(
        "Generate {} service(s) into {}? This adds and modifies files there. [y/N] ",
        plan.services.len(),
        request.sdk_path.display()
    );
    let confirmation = confirm_or_refuse(
        flags,
        frontend_context,
        &prompt,
        "This command writes into the SDK path and requires confirmation",
        &mut read_line_from_stdin,
    )?;
    match confirmation {
        Confirmation::Confirmed => Ok(()),
        Confirmation::Declined => Err(CliError::Usage {
            message: "Operation cancelled".to_string(),
            metadata: None,
        }),
    }
}

/// Run `make` and map every failure to a [`CliError`].
///
/// `make` output goes to this process's stderr so stdout stays free for the
/// structured result.
fn run_make(plan: &CodegenPlan) -> Result<(), CliError> {
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.args);
    if let Some(dir) = &plan.working_dir {
        cmd.current_dir(dir);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::from(std::io::stderr()));
    cmd.stderr(std::process::Stdio::inherit());

    write_stderr_line(&style::status(
        "Generating (first run pulls helper images and can take several minutes)...",
        style::is_stderr_enabled(),
    ));
    write_stderr("");

    let child = cmd
        .spawn()
        .map_err(|e| map_spawn_error(&plan.program, &e))?;
    let output = wait_with_timeout(child, CODEGEN_TIMEOUT).map_err(map_wait_error)?;

    if output.status.success() {
        return Ok(());
    }
    let detail = sanitize(&output.stderr);
    let code = output
        .status
        .code()
        .map_or_else(|| "a signal".to_string(), |c| c.to_string());
    Err(CliError::Usage {
        message: if detail.is_empty() {
            format!("Code generation failed (make exited with {code})")
        } else {
            format!("Code generation failed (make exited with {code}): {detail}")
        },
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(
            "Read the make output above; check that docker is running and the SDK path is a full SDK checkout",
        ))),
    })
}

/// Map a spawn failure to a usage error that names the missing tool.
fn map_spawn_error(program: &str, error: &std::io::Error) -> CliError {
    let (message, suggestion) = if error.kind() == std::io::ErrorKind::NotFound {
        if program == "wsl.exe" {
            (
                "WSL is not installed or wsl.exe is not on PATH".to_string(),
                "Install WSL with a Linux distribution that has make and docker",
            )
        } else {
            (
                "make is not installed or not found on PATH".to_string(),
                "Install make and docker, then run the command again",
            )
        }
    } else {
        (
            format!("Failed to start {program}: {error}"),
            "Check that the program is installed and executable",
        )
    };
    CliError::Usage {
        message,
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(suggestion))),
    }
}

/// Map a wait failure (timeout or OS error) to a [`CliError`].
fn map_wait_error(error: WaitError) -> CliError {
    match error {
        WaitError::TimedOut(duration) => CliError::Network {
            message: format!(
                "Code generation timed out after {} minutes",
                duration.as_secs() / 60
            ),
            metadata: Some(Box::new(ErrorMetadata::with_suggestion(
                "Check that the docker daemon responds, then run the command again",
            ))),
        },
        WaitError::Wait(e) => CliError::Internal(anyhow::anyhow!(
            "Failed to wait for the code generation process: {e}"
        )),
    }
}

/// Make raw process output safe for a one-line error message.
fn sanitize(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let stripped = strip_terminal_control_sequences(text.trim());
    truncate_display_text(&stripped, STDERR_DISPLAY_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(targets: &[&str]) -> CodegenRequest {
        CodegenRequest {
            pack_dir: PathBuf::from("pack"),
            sdk_path: PathBuf::from("sdk"),
            spec_dir: PathBuf::from("sdk/spec"),
            spec_file: None,
            service: None,
            image_version: Some("2026.3.0".to_string()),
            targets: targets.iter().map(|t| (*t).to_string()).collect(),
            extra_vars: Vec::new(),
        }
    }

    #[test]
    fn test_effective_targets_defaults_to_all() {
        assert_eq!(effective_targets(&request(&[])), vec!["all".to_string()]);
    }

    #[test]
    fn test_effective_targets_keeps_explicit_list() {
        assert_eq!(
            effective_targets(&request(&["sdk_all", "doc_index_all"])),
            vec!["sdk_all".to_string(), "doc_index_all".to_string()]
        );
    }

    #[test]
    fn test_map_spawn_error_names_make_when_missing() {
        let err = map_spawn_error("make", &std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(err.to_string().contains("make is not installed"));
    }

    #[test]
    fn test_map_spawn_error_names_wsl_when_missing() {
        let err = map_spawn_error(
            "wsl.exe",
            &std::io::Error::from(std::io::ErrorKind::NotFound),
        );
        assert!(err.to_string().contains("WSL is not installed"));
    }

    #[test]
    fn test_map_wait_error_timeout_reports_minutes() {
        let err = map_wait_error(WaitError::TimedOut(Duration::from_secs(3600)));
        assert!(err.to_string().contains("60 minutes"));
    }

    #[test]
    fn test_sanitize_strips_escape_sequences_and_truncates() {
        let raw = format!("\u{1b}[31mboom\u{1b}[0m {}", "x".repeat(2000));
        let text = sanitize(raw.as_bytes());
        assert!(!text.contains('\u{1b}'));
        assert!(text.starts_with("boom"));
        assert!(text.chars().count() < 600, "not truncated: {}", text.len());
    }

    #[test]
    fn test_output_for_lists_services_targets_and_command() {
        let plan = CodegenPlan {
            program: "make".to_string(),
            args: vec!["all".to_string()],
            working_dir: None,
            services: vec!["guild".to_string()],
            staged_spec: None,
            warnings: Vec::new(),
        };
        let output = output_for(&request(&[]), &plan);
        assert_eq!(output.services, vec!["guild".to_string()]);
        assert_eq!(output.targets, vec!["all".to_string()]);
        assert_eq!(output.command, "make all");
    }
}
