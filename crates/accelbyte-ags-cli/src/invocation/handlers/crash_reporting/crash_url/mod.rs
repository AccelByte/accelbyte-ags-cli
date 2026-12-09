//! Handlers for `ags crash-reporting crash-url set` and
//! `ags crash-reporting crash-url get`.
//!
//! `set` points an Unreal project's Crash Report Client at AGS crash reporting
//! by writing `DataRouterUrl` under `[CrashReportClient]` in the project's
//! `Config/DefaultEngine.ini`, building the URL from the project's AGS SDK
//! settings in that same file; `get` reads that value back. Both edit or read
//! only the project in `--project`, or in the current folder without it, sign
//! in to nothing and call no API.

mod ini;
mod sdk_settings;
mod url;

use std::path::{Path, PathBuf};

use clap::ArgMatches;

use crate::errors::{CliError, ErrorMetadata};
use crate::frontend::{style, write_stderr_line, Frontend};
use crate::invocation::confirm::{confirm_or_refuse, read_line_from_stdin, Confirmation};
use crate::invocation::context::FrontendContext;
use crate::invocation::flags::GlobalFlags;
use crate::invocation::handlers::project_file::atomic_write_env_file;
use crate::invocation::InvocationOutcome;
use ags_protocol::output::{
    CommandOutput, CrashUrlGetOutput, CrashUrlKind, CrashUrlOutput, CrashUrlSetOutput,
    CrashUrlStatus,
};

/// The project folder that holds the engine settings file.
const CONFIG_DIR: &str = "Config";
/// The project's engine settings file, which carries `[CrashReportClient]`.
const ENGINE_INI: &str = "DefaultEngine.ini";
/// Extension of the file that marks a folder as an Unreal project.
const UPROJECT_EXTENSION: &str = "uproject";
/// Shown in place of a crash URL the file does not have.
const NOT_FOUND: &str = "not found";
/// Why `set` refuses the global `--namespace`.
const NAMESPACE_FLAG_REFUSED: &str = "--namespace is not used by crash-reporting crash-url set: the namespace comes from the project's AGS SDK settings";
/// How to give `set` a namespace instead of the global `--namespace`.
const NAMESPACE_FLAG_REFUSED_FIX: &str =
    "Set Namespace under [/Script/AccelByteUe4Sdk.AccelByteSettings] in Config/DefaultEngine.ini";
/// Why `get` refuses the global `--namespace`.
const GET_NAMESPACE_FLAG_REFUSED: &str = "--namespace is not used by crash-reporting crash-url get: it reads only the project's Config/DefaultEngine.ini";
/// How to run `get` after it refused the global `--namespace`.
const GET_NAMESPACE_FLAG_REFUSED_FIX: &str = "Run the command without --namespace";

/// What `set` will do to the file, worked out before anything is written.
#[derive(Debug)]
struct SetPlan {
    file: PathBuf,
    /// The file's text the plan was made from (empty for a missing file),
    /// compared with the file again just before the write.
    text: String,
    previous: Option<String>,
    url: String,
    /// The file's new text, or `None` when it already holds the URL.
    edited: Option<String>,
}

// ── Entry points ──

/// Execute `ags crash-reporting crash-url set`.
///
/// Before `--dry-run` returns, the command refuses the global `--namespace`,
/// checks the project folder (it must hold a `.uproject` file), reads the file
/// (a missing file counts as empty), refusing one it cannot read or that is
/// not UTF-8, takes the namespace, client ID and base URL from the project's
/// AGS SDK settings (`--client-id` overrides the client ID), and builds the
/// URL. A dry run then shows the file, its current value and the new value,
/// and writes nothing. Only a real run refuses a read-only file and confirms
/// before replacing another backend's URL, and only after both checks, and a
/// second read that finds the file as it was, does it write the file.
pub(crate) fn handle_set(
    matches: &ArgMatches,
    flags: &GlobalFlags,
    frontend: &mut dyn Frontend,
    frontend_context: &FrontendContext,
) -> Result<InvocationOutcome, CliError> {
    refuse_namespace_flag(flags, NAMESPACE_FLAG_REFUSED, NAMESPACE_FLAG_REFUSED_FIX)?;
    let file = engine_ini(&project_folder(matches)?);
    let text = read_ini_text(&file)?.unwrap_or_default();
    let client_id_flag = matches.get_one::<String>("client-id").map(String::as_str);
    let settings = sdk_settings::read_sdk_settings(&text, &file, client_id_flag)?;
    let client_id_source = if client_id_flag.is_some() {
        url::ClientIdSource::Flag
    } else {
        url::ClientIdSource::Settings
    };
    let url = url::build_crash_url(
        &settings.base_url,
        &settings.namespace,
        &settings.client_id,
        client_id_source,
    )?;
    let plan = plan_set(file, &text, url);

    if flags.is_dry_run {
        write_stderr_line(&dry_run_text(&plan, style::is_stderr_enabled()));
        return Ok(InvocationOutcome::Complete);
    }

    apply_and_render(
        &plan,
        flags,
        frontend,
        frontend_context,
        &mut read_line_from_stdin,
    )
}

/// Execute `ags crash-reporting crash-url get`.
///
/// The global `--namespace` is refused before the project folder is checked:
/// `get` reads only the project's file. A project with no crash URL (no file,
/// no section, or no key) exits with code 1 in every output format, so a
/// script reads the same answer either way.
pub(crate) fn handle_get(
    matches: &ArgMatches,
    flags: &GlobalFlags,
    frontend: &mut dyn Frontend,
) -> Result<InvocationOutcome, CliError> {
    refuse_namespace_flag(
        flags,
        GET_NAMESPACE_FLAG_REFUSED,
        GET_NAMESPACE_FLAG_REFUSED_FIX,
    )?;
    let file = engine_ini(&project_folder(matches)?);
    let value = read_ini_text(&file)?
        .as_deref()
        .and_then(ini::crash_url_value);
    let kind = value.as_deref().map_or(CrashUrlKind::None, url::url_kind);
    frontend.render(&CommandOutput::CrashUrl(CrashUrlOutput::Get(
        CrashUrlGetOutput {
            file: file.display().to_string(),
            value,
            kind,
        },
    )))?;
    if kind == CrashUrlKind::None {
        return Ok(InvocationOutcome::Exit(1));
    }
    Ok(InvocationOutcome::Complete)
}

// ── Inputs ──

/// Refuse the global `--namespace` with `message` and its `fix`: `set` takes
/// the namespace from the project's AGS SDK settings and `get` reads only the
/// project's file, so a flag either one ignored would mislead.
fn refuse_namespace_flag(flags: &GlobalFlags, message: &str, fix: &str) -> Result<(), CliError> {
    if flags.namespace.is_none() {
        return Ok(());
    }
    Err(CliError::Usage {
        message: message.to_string(),
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(fix))),
    })
}

/// The `--project` folder, or the current folder without it, as an absolute
/// path, refused unless it holds a `.uproject` file, so the command never
/// writes into a folder that is not an Unreal project.
fn project_folder(matches: &ArgMatches) -> Result<PathBuf, CliError> {
    let project = match matches.get_one::<String>("project") {
        Some(raw) => std::path::absolute(raw).map_err(|e| {
            CliError::Internal(anyhow::anyhow!(
                "failed to resolve the project folder '{raw}': {e}"
            ))
        })?,
        None => std::env::current_dir().map_err(|e| {
            CliError::Internal(anyhow::anyhow!("failed to read the current folder: {e}"))
        })?,
    };
    match has_uproject(&project) {
        Ok(true) => Ok(project),
        Ok(false) => Err(no_project_error(&project)),
        Err(error) => Err(uproject_lookup_error(&project, &error)),
    }
}

/// Whether `folder` holds a `.uproject` file (the extension in any case), or
/// the error that kept the folder from being read.
fn has_uproject(folder: &Path) -> std::io::Result<bool> {
    let entries = std::fs::read_dir(folder)?;
    Ok(entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(UPROJECT_EXTENSION))
    }))
}

/// The error for a project folder that could not be read: a folder that does
/// not exist, or is not a folder, holds no Unreal project; any other failure
/// (for example, permission denied) keeps its cause.
fn uproject_lookup_error(folder: &Path, error: &std::io::Error) -> CliError {
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            no_project_error(folder)
        }
        _ => CliError::Internal(anyhow::anyhow!(
            "failed to read the project folder '{}': {error}",
            folder.display()
        )),
    }
}

/// The usage error for a folder that holds no `.uproject` file.
fn no_project_error(folder: &Path) -> CliError {
    CliError::Usage {
        message: format!(
            "No Unreal project found in '{}': it has no .uproject file",
            folder.display()
        ),
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(
            "Run the command in the folder that holds the game's .uproject file, or pass \
             that folder with --project",
        ))),
    }
}

// ── The file ──

/// The project's `Config/DefaultEngine.ini`.
fn engine_ini(project: &Path) -> PathBuf {
    project.join(CONFIG_DIR).join(ENGINE_INI)
}

/// The file's text, or `None` when the file does not exist yet.
fn read_ini_text(file: &Path) -> Result<Option<String>, CliError> {
    match std::fs::read(file) {
        Ok(bytes) => ini::decode(bytes, file).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CliError::Internal(anyhow::anyhow!(
            "failed to read '{}': {e}",
            file.display()
        ))),
    }
}

/// Work out the file's new text from its current `text`.
fn plan_set(file: PathBuf, text: &str, url: String) -> SetPlan {
    let previous = ini::crash_url_value(text);
    let edited = match ini::upsert_crash_url(text, &url) {
        ini::Upsert::Unchanged => None,
        ini::Upsert::Edited(edited) => Some(edited),
    };
    SetPlan {
        file,
        text: text.to_string(),
        previous,
        url,
        edited,
    }
}

/// Carry out the plan, render the result, and end the command as cancelled
/// when the user declines replacing another backend's URL.
fn apply_and_render(
    plan: &SetPlan,
    flags: &GlobalFlags,
    frontend: &mut dyn Frontend,
    frontend_context: &FrontendContext,
    read: &mut dyn FnMut() -> Result<String, CliError>,
) -> Result<InvocationOutcome, CliError> {
    let output = apply_set(plan, flags, frontend_context, read)?;
    let status = output.status;
    frontend.render(&CommandOutput::CrashUrl(CrashUrlOutput::Set(output)))?;
    if status == CrashUrlStatus::Declined {
        return Ok(InvocationOutcome::Cancelled);
    }
    Ok(InvocationOutcome::Complete)
}

/// Carry out the plan: refuse a read-only file, ask before replacing another
/// backend's URL, read the file again, then write. An AGS crash reporting URL
/// is replaced without a question. A file that changed after the plan was
/// made (for example, while the prompt waited) is left as it is.
fn apply_set(
    plan: &SetPlan,
    flags: &GlobalFlags,
    frontend_context: &FrontendContext,
    read: &mut dyn FnMut() -> Result<String, CliError>,
) -> Result<CrashUrlSetOutput, CliError> {
    let Some(edited) = &plan.edited else {
        return Ok(set_output(plan, CrashUrlStatus::Unchanged));
    };
    refuse_read_only(&plan.file)?;

    let other_url = plan
        .previous
        .as_deref()
        .filter(|previous| url::url_kind(previous) == CrashUrlKind::Other);
    if let Some(previous) = other_url {
        let file = plan.file.display().to_string();
        let confirmation = confirm_or_refuse(
            flags,
            frontend_context,
            &replace_prompt(&file, previous, &plan.url),
            &other_url_message(&file, previous),
            read,
        )?;
        if confirmation == Confirmation::Declined {
            return Ok(set_output(plan, CrashUrlStatus::Declined));
        }
    }

    // The edit was made from the text read earlier; writing it over newer
    // text would lose that change.
    if read_ini_text(&plan.file)?.unwrap_or_default() != plan.text {
        return Err(changed_file_error(&plan.file));
    }
    atomic_write_env_file(&plan.file, edited)?;
    Ok(set_output(plan, CrashUrlStatus::Written))
}

/// The rendered outcome of a plan.
fn set_output(plan: &SetPlan, status: CrashUrlStatus) -> CrashUrlSetOutput {
    CrashUrlSetOutput {
        file: plan.file.display().to_string(),
        previous: plan.previous.clone(),
        url: plan.url.clone(),
        status,
    }
}

/// Refuse a file marked read-only (for example, not checked out of source
/// control), before anything is written.
fn refuse_read_only(file: &Path) -> Result<(), CliError> {
    let read_only = std::fs::metadata(file).is_ok_and(|metadata| metadata.permissions().readonly());
    if read_only {
        return Err(CliError::Usage {
            message: format!("'{}' is read-only", file.display()),
            metadata: Some(Box::new(ErrorMetadata::with_suggestion(
                "Make the file writable (for example, check it out in source control) and run the command again",
            ))),
        });
    }
    Ok(())
}

// ── Messages ──

/// The usage error for a file that changed between the first read and the
/// write, so nothing was written.
fn changed_file_error(file: &Path) -> CliError {
    CliError::Usage {
        message: format!(
            "'{}' changed after it was read; nothing was written",
            file.display()
        ),
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(
            "Run the command again",
        ))),
    }
}

/// Why another backend's URL is not replaced without a confirmation.
fn other_url_message(file: &str, previous: &str) -> String {
    format!("The crash URL in {file} is not an AGS crash reporting URL: {previous}")
}

/// The question asked before replacing another backend's URL.
fn replace_prompt(file: &str, previous: &str, url: &str) -> String {
    format!(
        "{}\nReplace it with {url}? [y/N] ",
        other_url_message(file, previous)
    )
}

/// The `--dry-run` preview: the file, the value it holds and the value `set` would write.
fn dry_run_text(plan: &SetPlan, color: bool) -> String {
    [
        style::info("Dry run: no file will be written", color),
        format!("    File: {}", plan.file.display()),
        format!(
            "    Current: {}",
            plan.previous.as_deref().unwrap_or(NOT_FOUND)
        ),
        format!("    New: {}", plan.url),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::output::json::frontend::JsonFrontend;
    use crate::frontend::RenderOptions;
    use crate::invocation::context::{ConsumerKind, InteractionPolicy, TerminalCapabilities};
    use crate::invocation::flags::UiFlag;
    use ags_protocol::request::OutputDestination;

    const URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";
    const OLD_AGS_URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/1a2b3c4d5e6f4a7b8c9d0e1f2a3b4c5d";
    const STUDIO_URL: &str = "https://crash.studio.example/submit";

    /// A context where a person can answer a prompt.
    fn promptable_context() -> FrontendContext {
        FrontendContext {
            consumer: ConsumerKind::Human,
            interaction: InteractionPolicy {
                allow_input: true,
                prefer_rich_ui: false,
                prefer_fullscreen: false,
            },
            terminal: TerminalCapabilities {
                stdin_is_tty: true,
                stdout_is_tty: true,
                stderr_is_tty: true,
                color_force_off: true,
            },
            ui_intent: UiFlag::Auto,
        }
    }

    /// A context where no prompt may be shown (`--no-input`, JSON, or no terminal).
    fn automation_context() -> FrontendContext {
        FrontendContext {
            consumer: ConsumerKind::Automation,
            interaction: InteractionPolicy {
                allow_input: false,
                prefer_rich_ui: false,
                prefer_fullscreen: false,
            },
            terminal: TerminalCapabilities {
                stdin_is_tty: false,
                stdout_is_tty: false,
                stderr_is_tty: false,
                color_force_off: true,
            },
            ui_intent: UiFlag::Auto,
        }
    }

    /// A project folder whose `Config/DefaultEngine.ini` holds `content`.
    fn project_with_ini(content: &str) -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::TempDir::new().unwrap();
        let file = engine_ini(project.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, content).unwrap();
        (project, file)
    }

    /// The plan for writing `URL` into `file`, from the file's current text.
    fn plan_for(file: &Path) -> SetPlan {
        let text = read_ini_text(file).unwrap().unwrap_or_default();
        plan_set(file.to_path_buf(), &text, URL.to_string())
    }

    /// A line reader that fails the test if the command asks anything.
    fn no_prompt() -> Result<String, CliError> {
        panic!("the command must not prompt here")
    }

    #[test]
    fn other_url_prompt_declined_leaves_file_unchanged() {
        let original = format!("[CrashReportClient]\r\nDataRouterUrl=\"{STUDIO_URL}\"\r\n");
        let (_project, file) = project_with_ini(&original);
        let plan = plan_for(&file);

        let mut asked = 0;
        let output = apply_set(
            &plan,
            &GlobalFlags::default(),
            &promptable_context(),
            &mut || {
                asked += 1;
                Ok("n".to_string())
            },
        )
        .unwrap();

        assert_eq!(asked, 1, "another backend's URL must be asked about once");
        assert_eq!(output.status, CrashUrlStatus::Declined);
        assert_eq!(output.previous.as_deref(), Some(STUDIO_URL));
        assert_eq!(std::fs::read(&file).unwrap(), original.into_bytes());
    }

    #[test]
    fn declined_replacement_cancels_the_command() {
        let original = format!("[CrashReportClient]\r\nDataRouterUrl=\"{STUDIO_URL}\"\r\n");
        let (project, file) = project_with_ini(&original);
        let plan = plan_for(&file);
        // The JSON frontend renders into a file in the temporary project, so
        // the test prints nothing to its own stdout.
        let mut frontend = JsonFrontend::new(RenderOptions {
            output: Some(OutputDestination::File(
                project.path().join("rendered.json"),
            )),
            ..RenderOptions::default()
        });

        let outcome = apply_and_render(
            &plan,
            &GlobalFlags::default(),
            &mut frontend,
            &promptable_context(),
            &mut || Ok("n".to_string()),
        )
        .unwrap();

        // A cancelled command exits with code 2 (`InvocationOutcome::Cancelled`).
        assert!(
            matches!(outcome, InvocationOutcome::Cancelled),
            "outcome: {outcome:?}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), original.into_bytes());
    }

    #[test]
    fn test_other_url_prompt_confirmed_writes_file() {
        let (_project, file) = project_with_ini(&format!(
            "[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n"
        ));
        let plan = plan_for(&file);

        let output = apply_set(
            &plan,
            &GlobalFlags::default(),
            &promptable_context(),
            &mut || Ok("y".to_string()),
        )
        .unwrap();

        assert_eq!(output.status, CrashUrlStatus::Written);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n")
        );
    }

    #[test]
    fn test_file_changed_during_prompt_is_refused_and_kept() {
        let (_project, file) = project_with_ini(&format!(
            "[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n"
        ));
        let plan = plan_for(&file);
        // Another program saves the file while the prompt waits for an answer.
        let changed = "[CrashReportClient]\nDataRouterUrl=\"https://crash.other.example/submit\"\n";

        let result = apply_set(
            &plan,
            &GlobalFlags::default(),
            &promptable_context(),
            &mut || {
                std::fs::write(&file, changed).unwrap();
                Ok("y".to_string())
            },
        );

        let outcome = match result {
            Err(CliError::Usage { message, metadata }) => {
                (message, metadata.and_then(|m| m.suggestion))
            }
            other => panic!("expected a usage error, got {other:?}"),
        };
        assert_eq!(
            outcome,
            (
                format!(
                    "'{}' changed after it was read; nothing was written",
                    file.display()
                ),
                Some("Run the command again".to_string())
            )
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);
    }

    #[test]
    fn test_other_url_without_input_is_refused_and_file_unchanged() {
        let original = format!("[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n");
        let (_project, file) = project_with_ini(&original);
        let plan = plan_for(&file);

        let result = apply_set(
            &plan,
            &GlobalFlags::default(),
            &automation_context(),
            &mut no_prompt,
        );

        match result {
            Err(CliError::Usage { message, metadata }) => {
                assert_eq!(
                    message,
                    format!(
                        "The crash URL in {} is not an AGS crash reporting URL: {STUDIO_URL}",
                        file.display()
                    )
                );
                assert_eq!(
                    metadata.and_then(|m| m.suggestion).as_deref(),
                    Some("Use --yes to confirm in non-interactive mode")
                );
            }
            other => panic!("expected a usage error, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn test_ags_url_is_replaced_without_prompt() {
        let (_project, file) = project_with_ini(&format!(
            "[CrashReportClient]\nDataRouterUrl=\"{OLD_AGS_URL}\"\n"
        ));
        let plan = plan_for(&file);

        let output = apply_set(
            &plan,
            &GlobalFlags::default(),
            &automation_context(),
            &mut no_prompt,
        )
        .unwrap();

        assert_eq!(output.status, CrashUrlStatus::Written);
        assert_eq!(output.previous.as_deref(), Some(OLD_AGS_URL));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n")
        );
    }

    #[test]
    fn test_read_only_file_is_refused_before_any_prompt() {
        let original = format!("[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n");
        let (_project, file) = project_with_ini(&original);
        let writable = std::fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&file, read_only).unwrap();
        let plan = plan_for(&file);

        let result = apply_set(
            &plan,
            &GlobalFlags::default(),
            &promptable_context(),
            &mut no_prompt,
        );

        let outcome = match result {
            Err(CliError::Usage { message, metadata }) => {
                (message, metadata.and_then(|m| m.suggestion))
            }
            other => panic!("expected a usage error, got {other:?}"),
        };
        assert_eq!(
            outcome,
            (
                format!("'{}' is read-only", file.display()),
                Some(
                    "Make the file writable (for example, check it out in source control) \
                     and run the command again"
                        .to_string()
                )
            )
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        // Let the temporary folder be removed.
        std::fs::set_permissions(&file, writable).unwrap();
    }

    #[test]
    fn test_unchanged_file_is_not_written_even_when_read_only() {
        let original = format!("[CrashReportClient]\nDataRouterUrl=\"{URL}\"\n");
        let (_project, file) = project_with_ini(&original);
        let writable = std::fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&file, read_only).unwrap();
        let plan = plan_for(&file);

        let output = apply_set(
            &plan,
            &GlobalFlags::default(),
            &automation_context(),
            &mut no_prompt,
        )
        .unwrap();

        assert_eq!(output.status, CrashUrlStatus::Unchanged);
        assert_eq!(output.previous.as_deref(), Some(URL));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        std::fs::set_permissions(&file, writable).unwrap();
    }

    #[test]
    fn test_unreadable_file_is_an_internal_error() {
        // A folder where the file should be cannot be read as a file.
        let project = tempfile::TempDir::new().unwrap();
        let file = engine_ini(project.path());
        std::fs::create_dir_all(&file).unwrap();

        match read_ini_text(&file) {
            Err(CliError::Internal(error)) => {
                let message = error.to_string();
                let prefix = format!("failed to read '{}': ", file.display());
                assert!(message.starts_with(&prefix), "message: {message}");
            }
            other => panic!("expected an internal error, got {other:?}"),
        }
    }

    #[test]
    fn test_uproject_extension_matches_any_case() {
        let folder = tempfile::TempDir::new().unwrap();
        assert!(!has_uproject(folder.path()).unwrap());
        std::fs::write(folder.path().join("MyGame.UPROJECT"), "{}").unwrap();
        assert!(has_uproject(folder.path()).unwrap());
        let missing = has_uproject(&folder.path().join("missing")).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn uproject_lookup_error_reports_permission_denied() {
        let folder = Path::new("/projects/MyGame");
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "access denied");

        match uproject_lookup_error(folder, &error) {
            CliError::Internal(error) => assert_eq!(
                error.to_string(),
                "failed to read the project folder '/projects/MyGame': access denied"
            ),
            other => panic!("expected an internal error, got {other:?}"),
        }
    }

    #[test]
    fn uproject_lookup_error_keeps_no_project_message_for_missing_folder() {
        let folder = Path::new("/projects/MyGame");
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::NotADirectory,
        ] {
            let outcome = match uproject_lookup_error(folder, &std::io::Error::from(kind)) {
                CliError::Usage { message, metadata } => {
                    (message, metadata.and_then(|m| m.suggestion))
                }
                other => panic!("{kind:?}: expected a usage error, got {other:?}"),
            };
            assert_eq!(
                outcome,
                (
                    "No Unreal project found in '/projects/MyGame': it has no .uproject file"
                        .to_string(),
                    Some(
                        "Run the command in the folder that holds the game's .uproject file, \
                         or pass that folder with --project"
                            .to_string()
                    )
                ),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn test_dry_run_text_shows_file_current_and_new() {
        let plan = SetPlan {
            file: PathBuf::from("Config").join("DefaultEngine.ini"),
            text: String::new(),
            previous: Some(STUDIO_URL.to_string()),
            url: URL.to_string(),
            edited: None,
        };
        assert_eq!(
            dry_run_text(&plan, false),
            format!(
                "\u{203a} Dry run: no file will be written\n    File: {}\n    Current: {STUDIO_URL}\n    New: {URL}",
                plan.file.display()
            )
        );
    }

    #[test]
    fn test_dry_run_text_without_current_value_says_not_found() {
        let plan = SetPlan {
            file: PathBuf::from("DefaultEngine.ini"),
            text: String::new(),
            previous: None,
            url: URL.to_string(),
            edited: None,
        };
        assert_eq!(
            dry_run_text(&plan, false),
            format!(
                "\u{203a} Dry run: no file will be written\n    File: DefaultEngine.ini\n    Current: not found\n    New: {URL}"
            )
        );
    }

    #[test]
    fn test_replace_prompt_names_file_both_urls_and_default_no() {
        assert_eq!(
            replace_prompt("/p/Config/DefaultEngine.ini", STUDIO_URL, URL),
            format!(
                "The crash URL in /p/Config/DefaultEngine.ini is not an AGS crash reporting URL: {STUDIO_URL}\n\
                 Replace it with {URL}? [y/N] "
            )
        );
    }
}
