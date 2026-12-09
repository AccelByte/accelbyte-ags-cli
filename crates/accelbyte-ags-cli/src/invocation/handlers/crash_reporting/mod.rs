//! `crash-reporting crash-url`: hand-written tooling for AGS crash reporting.
//! Every other `crash-reporting` call is the bundled crash reporting service.
//!
//! Contains `crash-url set` and `crash-url get`, which write and read the
//! crash report URL in an Unreal project's `Config/DefaultEngine.ini`. They
//! run locally: no sign-in and no API call.

pub(crate) mod crash_url;

use crate::errors::CliError;
use crate::invocation::builder;
use crate::invocation::clap_helpers;
use crate::invocation::flags::GlobalFlags;
use crate::invocation::InvocationOutcome;

/// Route `ags crash-reporting crash-url <subcommand>` to the appropriate
/// handler. Every other `crash-reporting` call is the bundled service and
/// never reaches here.
pub(crate) fn handle_crash_reporting(
    args: &[String],
    flags: &GlobalFlags,
    frontend: &mut dyn crate::frontend::Frontend,
    frontend_context: &crate::invocation::context::FrontendContext,
) -> Result<InvocationOutcome, CliError> {
    let mut command = builder::build_crash_reporting_command();
    let argv = clap_helpers::build_argv("crash-reporting", args);

    match command.try_get_matches_from_mut(argv.iter().map(String::as_str)) {
        Ok(matches) => match matches
            .subcommand_matches(builder::CRASH_URL_GROUP)
            .and_then(|crash_url| crash_url.subcommand())
        {
            Some(("set", set)) => crash_url::handle_set(set, flags, frontend, frontend_context),
            Some(("get", get)) => crash_url::handle_get(get, flags, frontend),
            _ => {
                if let Some(crash_url) = command.find_subcommand_mut(builder::CRASH_URL_GROUP) {
                    let _ = crash_url.print_help();
                }
                Ok(InvocationOutcome::Exit(1))
            }
        },
        Err(error) => clap_helpers::outcome_from_clap_error(error),
    }
}
