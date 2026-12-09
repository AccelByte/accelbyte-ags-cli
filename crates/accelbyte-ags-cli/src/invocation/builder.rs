//! Build dynamic Clap command trees from `ServiceSchema`.

use clap::{Arg, Command};

use crate::frontend::style;
use crate::invocation::flags::LeafSelectors;
use ags_protocol::catalogue::ServiceSchema;
use ags_runtime::catalogue::Catalogue;

// ── Public entry points ──

/// Build the root command structure (name, help, about, args, and standalone
/// subcommands) without any service subcommands attached. Both the lazy
/// routing path (`build_root_command`) and the fully-populated completion
/// path (`build_full_command`) extend this shared shell with different
/// service-subcommand strategies.
fn build_root_shell() -> Command {
    let mut services_lines: Vec<String> = Vec::new();
    let col_width = Catalogue::service_ids()
        .map(|service| Catalogue::display_name_or_panic(service).len())
        .max()
        .unwrap_or(0)
        + 4;

    for service in Catalogue::service_ids() {
        let display = Catalogue::display_name_or_panic(service);
        let desc = Catalogue::service_description(service);
        let padding = " ".repeat(col_width - display.len());
        services_lines.push(format!(
            "  {}{padding}{desc}",
            style::styled_literal(display)
        ));
    }

    let services_section = services_lines.join("\n");

    let root_after_help = format!(
        "{}:\n  \
         ags auth login\n  \
         ags iam users search --namespace my-game\n  \
         ags platform items create --namespace my-game --store-id main --json @item.json\n\
         \n\
         {}:\n  \
         0 = success\n  \
         1 = usage error\n  \
         2 = auth error\n  \
         3 = API error\n  \
         4 = network error\n  \
         5 = internal error\n\
         \n\
         {}:\n  \
         Docs:      https://docs.accelbyte.io/\n  \
         Feedback:  https://github.com/AccelByte/accelbyte-ags-cli/issues\n",
        style::styled_header("Examples"),
        style::styled_header("Exit codes"),
        style::styled_header("Links"),
    );

    let root_help_template = format!(
        "{{about-with-newline}}\n\
         {{usage-heading}}\n  {{usage}}\n\n\
         {}:\n\
         {{subcommands}}\n\n\
         {}:\n\
         {services_section}\n\n\
         {}:\n\
         {{options}}\
         {{after-help}}",
        style::styled_header("Commands (standalone)"),
        style::styled_header("Services (API groups)"),
        style::styled_header("Flags"),
    );

    let mut root = Command::new("ags")
        .version(env!("CARGO_PKG_VERSION"))
        .help_template(root_help_template)
        .about(
            "AccelByte Gaming Services CLI\n\n\
                Manage your AccelByte backend from the terminal. Authenticate,\n\
                call any admin API, and automate cross-service workflows.",
        )
        .override_usage(format!(
            "{} [FLAGS] <COMMAND> [OPTIONS]\n  {} [FLAGS] <SERVICE> <RESOURCE> <METHOD> [OPTIONS]",
            style::styled_literal("ags"),
            style::styled_literal("ags")
        ))
        .after_help(root_after_help)
        .args(global_flag_args())
        .subcommand_required(false)
        .arg_required_else_help(true)
        .disable_help_subcommand(true);

    root = root.subcommand(build_auth_command());
    root = root.subcommand(build_completions_command());
    root = root.subcommand(build_config_command());
    root = root.subcommand(build_profile_command());
    root = root.subcommand(build_describe_command());
    root = root.subcommand(build_doctor_command());
    root = root.subcommand(build_refresh_specs_command());
    root = root.subcommand(build_update_command());
    root = root.subcommand(build_extend_command());

    root
}

/// Build the root command listing all services.
///
/// Services are registered as hidden empty stubs: routing still works
/// (the router matches on the service name string), but the clap tree
/// carries no resources or operations for them. This keeps startup fast
/// because each service's full tree is built lazily only when the router
/// dispatches to it.
pub fn build_root_command() -> Command {
    let mut root = build_root_shell();
    // Flat workflow command (positional `<workflow-id>`): the routing/help path
    // parses the id and per-workflow flags itself, so it needs no expansion.
    root = root.subcommand(build_workflow_command());

    for service in Catalogue::service_ids() {
        let display = Catalogue::display_name_or_panic(service);
        let desc = Catalogue::service_description(service);
        root = root.subcommand(Command::new(display).about(desc).hide(true));
    }

    root
}

/// Build a fully-populated root command with every service's resources and
/// operations attached. Intended for shell-completion generation, where
/// `clap_complete::generate` must walk the complete tree.
///
/// If a service's bundled spec fails to load, falls back to the same hidden
/// stub used by `build_root_command` so completion generation still
/// succeeds for the remaining services.
pub fn build_full_command() -> Command {
    let mut root = build_root_shell();
    // Completion-only expansion: one `run` subcommand per registered workflow,
    // each carrying its own `--<input>` flags, so the shell can complete both
    // the workflow id and its flags.
    root = root.subcommand(build_workflow_completion_command());

    for internal in Catalogue::service_ids() {
        let display = Catalogue::display_name_or_panic(internal);
        let desc = Catalogue::service_description(internal);
        let service_command = match Catalogue::load_bundled(internal) {
            Ok(schema) => {
                crate::invocation::routes::service::clap_tree::build_service_command_tree(
                    &schema,
                    &LeafSelectors::default(),
                )
            }
            Err(e) => {
                // Bundled specs are embedded via include_bytes! — a load
                // failure means a corrupt binary, not a runtime condition.
                // Warn visibly and fall back to a stub so completions
                // succeed for the other services.
                crate::frontend::write_stderr_line(&format!(
                    "ags: warning: could not load spec for '{display}' ({e}); completions for this service will be incomplete",
                ));
                Command::new(display.to_string()).about(desc).hide(true)
            }
        };
        root = root.subcommand(list_crash_url_under(
            service_command,
            LIST_CRASH_REPORTING_COMMANDS,
        ));
    }

    root
}

/// Add the hand-written `crash-url` group under the `crash-reporting`
/// service command when `list` is on; any other command, or `list` off,
/// comes back unchanged. The group goes under the service, never beside it:
/// clap panics on two root commands with one name.
fn list_crash_url_under(service_command: Command, list: bool) -> Command {
    if list && service_command.get_name() == CRASH_REPORTING_SERVICE {
        service_command.subcommand(build_crash_url_subcommand())
    } else {
        service_command
    }
}

/// Build a service command with resource subcommands.
pub fn build_service_command_tree(schema: &ServiceSchema, selectors: &LeafSelectors) -> Command {
    crate::invocation::routes::service::clap_tree::build_service_command_tree(schema, selectors)
}

/// Build the auth command using Clap's default styling.
pub fn build_auth_command() -> Command {
    let auth_help_template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("auth")
        .help_template(auth_help_template.clone())
        .about("Authentication management")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_login_subcommand())
        .subcommand(
            Command::new("logout")
                .help_template(auth_help_template.clone())
                .about("Log out and clear credentials")
                .long_about(
                    "Log out and clear credentials\n\n\
                     \x20 Removes stored tokens, client secret, and refresh token from the\n\
                     \x20 OS keychain. Clears the client ID from the config file. The base\n\
                     \x20 URL is preserved.\n\n\
                     \x20 Use --all to log out from every profile at once.\n\n\
                     \x20 With --format json, outputs {\"status\": \"cleared\"} on success.",
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .help("Log out from all profiles")
                        .action(clap::ArgAction::SetTrue),
                ),
        )
        .subcommand(
            Command::new("status")
                .help_template(auth_help_template.clone())
                .about("Show current authentication status")
                .long_about(
                    "Show current authentication status\n\n\
                     \x20 Displays the active authentication source (environment variables\n\
                     \x20 or stored credentials), base URL, client ID, token expiry time,\n\
                     \x20 and whether a refresh token is available.\n\n\
                     \x20 With --format json, outputs full auth state as machine-readable JSON.",
                ),
        )
        .subcommand(
            Command::new("token")
                .help_template(auth_help_template.clone())
                .about("Print the current access token to stdout")
                .long_about(
                    "Print the current access token to stdout\n\n\
                     \x20 Prints a secret. The token is written to stdout on its own, with\n\
                     \x20 nothing else, so a script can reuse this session instead of running\n\
                     \x20 its own login:\n\n\
                     \x20   curl -H \"Authorization: Bearer $(ags auth token)\" ...\n\n\
                     \x20 The token is resolved exactly as an API call resolves it:\n\
                     \x20 AGS_ACCESS_TOKEN first, then the stored token, refreshing it when\n\
                     \x20 it has expired. Exits 2 with login guidance when authentication\n\
                     \x20 fails, or 4 when the identity service cannot be reached. Stdout is\n\
                     \x20 empty in both cases.\n\n\
                     \x20 --dry-run is refused because the command's only output would be a\n\
                     \x20 live credential.\n\n\
                     \x20 Redirect stdout with care: anything that captures it captures a\n\
                     \x20 live credential.\n\n\
                     \x20 With --format json, outputs the token alongside its expiry and\n\
                     \x20 source.",
                ),
        )
        .subcommand(
            Command::new("refresh")
                .help_template(auth_help_template)
                .about("Refresh the access token using stored credentials")
                .long_about(
                    "Refresh the access token using stored credentials\n\n\
                     \x20 Re-mints the access token without a full browser login. Client-credentials\n\
                     \x20 profiles re-run the client-credentials grant. Authorization-code profiles\n\
                     \x20 force a refresh-token exchange using the stored refresh token.\n\n\
                     \x20 If your permissions changed (for example new roles were added), you may\n\
                     \x20 still need to run 'ags auth login' again for them to take effect.\n\n\
                     \x20 With --format json, outputs the refreshed status, base URL, client ID, and\n\
                     \x20 token expiry.",
                ),
        )
}

/// Build the `ags profile` command tree
pub fn build_profile_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("profile")
        .help_template(template.clone())
        .about("Profile management")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(
            Command::new("list")
                .help_template(template.clone())
                .about("List all profiles"),
        )
        .subcommand(
            Command::new("create")
                .help_template(template.clone())
                .about("Create a new profile")
                .arg(Arg::new("name").required(true).help("Profile name")),
        )
        .subcommand(
            Command::new("use")
                .help_template(template.clone())
                .about("Set the active profile")
                .arg(Arg::new("name").required(true).help("Profile name")),
        )
        .subcommand(
            Command::new("show")
                .help_template(template.clone())
                .about("Show profile configuration")
                .arg(Arg::new("name").help("Profile name (defaults to active profile)")),
        )
        .subcommand(
            Command::new("delete")
                .help_template(template.clone())
                .about("Delete a profile and its stored configuration and credentials")
                .arg(Arg::new("name").required(true).help("Profile name")),
        )
        .subcommand(
            Command::new("rename")
                .help_template(template)
                .about("Rename a profile")
                .arg(Arg::new("old").required(true).help("Current profile name"))
                .arg(Arg::new("new").required(true).help("New profile name")),
        )
}

/// Build the `completions` subcommand for argument parsing and help display.
pub fn build_completions_command() -> Command {
    use clap::builder::{PossibleValuesParser, TypedValueParser};
    use clap_complete::Shell;

    let shell_parser = PossibleValuesParser::new(["bash", "zsh", "fish", "powershell"]).map(|s| {
        s.parse::<Shell>()
            .expect("PossibleValuesParser gates the set")
    });

    Command::new("completions")
        .about("Generate a shell completion script")
        .arg(
            Arg::new("shell")
                .value_name("SHELL")
                .help(
                    "Shell to generate completions for. \
                     If omitted, detected from $SHELL (or PowerShell on Windows).",
                )
                .value_parser(shell_parser)
                .required(false),
        )
        .after_help(
            "Examples:\n  \
             source <(ags completions zsh)\n  \
             source <(ags completions bash)\n  \
             ags completions fish | source\n  \
             ags completions powershell | Out-String | Invoke-Expression",
        )
}

/// Generate the "Profile keys: ... / Global keys: ..." help fragment from the
/// config key registry so the lists stay in sync with `KNOWN_KEYS` in
/// `ags-runtime` and never drift.
fn config_key_help_lines() -> String {
    use ags_runtime::runtime::config::{ConfigScope, KNOWN_KEYS};

    let profile_keys: Vec<&str> = KNOWN_KEYS
        .iter()
        .filter(|k| k.scope == ConfigScope::Profile)
        .map(|k| k.cli_name)
        .collect();
    let global_keys: Vec<&str> = KNOWN_KEYS
        .iter()
        .filter(|k| k.scope == ConfigScope::Global)
        .map(|k| k.cli_name)
        .collect();

    format!(
        " Profile keys: {}\n Global keys:  {}",
        profile_keys.join(", "),
        global_keys.join(", "),
    )
}

/// Build the `ags config` command tree
pub fn build_config_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("config")
        .help_template(template.clone())
        .about("Configuration management")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(
            Command::new("get")
                .help_template(template.clone())
                .about("Get a configuration value")
                .long_about(
                    "Get a configuration value\n\n\
                     \x20 Run without a key to show all configuration values and their sources.",
                )
                .arg(Arg::new("key").help("Config key (omit to show all)")),
        )
        .subcommand(
            Command::new("set")
                .help_template(template.clone())
                .about("Set a configuration value")
                .long_about(format!(
                    "Set a configuration value\n\n\
                     \x20{}\n\n\
                     \x20 Scope is auto-detected from the key. Use --global or --profile to override.",
                    config_key_help_lines(),
                ))
                .arg(Arg::new("key").required(true).help("Config key"))
                .arg(Arg::new("value").required(true).help("Value to set"))
                .arg(
                    Arg::new("global")
                        .long("global")
                        .help("Target global config (auto-detected for global keys)")
                        .action(clap::ArgAction::SetTrue),
                ),
        )
        .subcommand(
            Command::new("unset")
                .help_template(template)
                .about("Remove a configuration value")
                .long_about(format!(
                    "Remove a configuration value\n\n\
                     \x20{}\n\n\
                     \x20 Scope is auto-detected from the key. Use --global or --profile to override.",
                    config_key_help_lines(),
                ))
                .arg(Arg::new("key").required(true).help("Config key"))
                .arg(
                    Arg::new("global")
                        .long("global")
                        .help("Target global config (auto-detected for global keys)")
                        .action(clap::ArgAction::SetTrue),
                ),
        )
}

/// Build the standalone Clap subcommand for `ags describe`.
pub fn build_describe_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("describe")
        .help_template(template)
        .about("Machine-readable command discovery and introspection (JSON)")
        .long_about(
            "Machine-readable command discovery and introspection (JSON)\n\n\
             \x20 Pass parts of a command path to narrow the output:\n\n\
             \x20   ags describe                       outputs all services\n\
             \x20   ags describe iam                   outputs resources within a service\n\
             \x20   ags describe iam users             outputs methods within a resource\n\
             \x20   ags describe iam users search      outputs full parameter schema for a method\n\n\
             \x20 Registered workflows have their own path:\n\n\
             \x20   ags describe workflow              lists registered multi-step workflows\n\
             \x20   ags describe workflow <id>         outputs a workflow's inputs and steps\n\n\
             \x20 Output is always JSON. No authentication required.",
        )
        .arg(Arg::new("service").help("Service name"))
        .arg(Arg::new("resource").help("Resource name"))
        .arg(Arg::new("method").help("Method name"))
}

/// Build the `ags doctor` command
pub fn build_doctor_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("doctor")
        .help_template(template)
        .about("Check environment, configuration, and connectivity")
        .long_about(
            "Check environment, configuration, and connectivity\n\n\
             \x20 Exit code 0 if all checks pass or warn, 1 if any check fails. The\n\
             \x20 --all flag overrides --profile and runs against every profile.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("offline")
                .long("offline")
                .help("Skip network checks")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .help("Check all profiles")
                .action(clap::ArgAction::SetTrue),
        )
}

/// Build the `refresh-specs` subcommand.
pub fn build_refresh_specs_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("refresh-specs")
        .help_template(template)
        .about("Rebuild the parsed-schema cache from bundled specs")
        .long_about(
            "Rebuild the parsed-schema cache from bundled specs.\n\n\
             Without an argument, clears the cache directory and rebuilds\n\
             every service. With a service argument, rebuilds just that\n\
             service's cache.\n\n\
             Use this after updating the bundled specs or when the CLI\n\
             reports a stale or corrupt cache.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("service")
                .help("Optional service name; omit to refresh all services")
                .required(false),
        )
}

/// Build the `ags update` command.
pub fn build_update_command() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("update")
        .help_template(template)
        .about("Check for a newer release and show how to install it")
        .long_about(
            "Check for a newer release and show how to install it\n\n\
             \x20 Asks GitHub for the latest release, compares it with this build,\n\
             \x20 and prints the upgrade instruction for the way this copy was\n\
             \x20 installed. It does not download or modify anything.\n\n\
             \x20 With --install, downloads the newest release's installer script\n\
             \x20 and runs it for this copy, after asking for confirmation. Never\n\
             \x20 runs unless typed. When an update is available, refuses for a copy\n\
             \x20 installed with Homebrew; run brew upgrade instead.\n\n\
             \x20 Exit code 0 in both outcomes; 4 when GitHub cannot be reached,\n\
             \x20 answers with an error status, or answers with a tag that is not a release version.\n\n\
             \x20 With --install: exit 0 when installed or already current; 1 when\n\
             \x20 --no-input is given without --yes or the copy was installed with\n\
             \x20 Homebrew; 2 when the confirmation is declined or the upgrade is\n\
             \x20 interrupted; 4 when the installer script cannot be downloaded;\n\
             \x20 5 when it cannot be saved, the installer fails, the new binary\n\
             \x20 does not verify, or the previous binary could not be restored.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("install")
                .long("install")
                .action(clap::ArgAction::SetTrue)
                .help(
                    "Download the newest release's installer script and run it \
                     for this copy, after asking for confirmation",
                ),
        )
}

/// Build the `ags extend` command tree: Extend-platform tooling and
/// migration shortcuts.
///
/// Migration shortcut subcommands are added by iterating the static
/// registration table so that renaming a shortcut costs one string edit
/// in `service_shims.rs` and zero edits here.
pub fn build_extend_command() -> Command {
    use crate::invocation::handlers::extend::service_shims;

    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    let cmd = Command::new("extend")
        .help_template(template)
        .about("Extend platform tooling")
        .long_about(
            "Extend platform tooling\n\n\
             \x20 Extend specific commands and shortcuts to ease migration.",
        )
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_clone_template_subcommand())
        .subcommand(build_docker_login_subcommand())
        .subcommand(build_image_upload_subcommand())
        .subcommand(build_tunnel_subcommand())
        .subcommand(build_update_secret_subcommand())
        .subcommand(build_update_var_subcommand());

    // The shim layer creates hidden parent groups (e.g. `app-ui` for the
    // `create` migration shortcut, `security-assessment` for `list` /
    // `list-endpoints`). After shim registration, promote each to visible
    // and add its native (non-shimmed) subcommands.
    let cmd = service_shims::add_shim_subcommands(cmd);
    let cmd = cmd.mut_subcommand("app-ui", |sub| {
        sub.hide(false)
            .about("Extend App UI commands")
            .subcommand(build_setup_env_subcommand())
            .subcommand(build_upload_subcommand())
    });
    let cmd = cmd.mut_subcommand("security-assessment", |sub| {
        sub.hide(false)
            .about("Pen-testing engagement requests and reports for Extend apps")
            .subcommand(build_security_assessment_result_subcommand())
            .subcommand(build_security_assessment_request_subcommand())
    });

    // Build the `remote-debug` group natively with all three subcommands.
    // The `disable` shim was removed from the SHIMS table, so no shim
    // creates this group — it must be built here directly.
    cmd.subcommand(build_remote_debug_subcommand())
        .subcommand(build_logs_subcommand())
}

/// Build the `clone-template` subcommand under `extend`.
fn build_clone_template_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("clone-template")
        .help_template(template)
        .about("Clone a starter template for Extend apps")
        .long_about(
            "Clone a starter template for Extend apps.\n\n\
             Without --template, prompts interactively through scenario,\n\
             template, and language selection. Use --template for CI/scripted use.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("template")
                .long("template")
                .help("Select a template by name (non-interactive)")
                .value_name("name"),
        )
        .arg(
            Arg::new("destination")
                .long("destination")
                .short('d')
                .help("Destination directory")
                .value_name("path"),
        )
        .arg(
            Arg::new("depth")
                .long("depth")
                .help("Shallow clone depth (default: 1, 0 for full)")
                .value_name("n")
                .value_parser(clap::value_parser!(u32)),
        )
}

/// Build the `setup-env` subcommand under `app-ui`.
fn build_setup_env_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("setup-env")
        .help_template(template)
        .about("Write .env.local for an Extend App UI")
        .long_about(
            "Write .env.local for an Extend App UI.\n\n\
             Reads the App UI's public client settings and writes the four\n\
             VITE_AB_* variables into .env.local in the project directory.\n\n\
             If .env.example exists, it is used as the template and only those\n\
             keys are replaced or appended. Comments, blank lines, and other\n\
             keys are kept.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("name")
                .long("name")
                .help("App UI name")
                .value_name("name")
                .required(true),
        )
        .arg(
            Arg::new("project-path")
                .long("project-path")
                .help("Project directory (default: current directory)")
                .value_name("path")
                .default_value("."),
        )
        .arg(
            Arg::new("force")
                .long("force")
                .help("Overwrite existing .env.local")
                .action(clap::ArgAction::SetTrue),
        )
}

/// Build the `upload` subcommand under `app-ui`.
///
/// Five flags: `--name` (required), `--project-path`, `--build-path`,
/// `--build-version`, `--no-build`. The `--verbosity` compat flag is
/// registered through the shared `CompatFlag` mechanism. `--namespace`
/// is a global flag and is NOT registered on this command.
fn build_upload_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("upload")
        .help_template(template)
        .about("Build and upload an Extend App UI")
        .long_about(
            "Build and upload an Extend App UI.\n\n\
             Runs the frontend build, archives the output, and uploads it.\n\
             With --no-build, skips the build and archives the existing output.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n      \
             --dry-run                    Preview without executing\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("name")
                .long("name")
                .help("App UI name")
                .value_name("name")
                .required(true),
        )
        .arg(
            Arg::new("project-path")
                .long("project-path")
                .help("Project directory (default: current directory)")
                .value_name("path")
                .default_value("."),
        )
        .arg(
            Arg::new("build-path")
                .long("build-path")
                .help("Build output directory, relative to project path (default: dist)")
                .value_name("path")
                .default_value("dist"),
        )
        .arg(
            Arg::new("build-version")
                .long("build-version")
                .help("Build version identifier (default: random 8-char hex)")
                .value_name("version"),
        )
        .arg(
            Arg::new("no-build")
                .long("no-build")
                .help("Skip the frontend build step")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(crate::invocation::compat_flags::APP_UI_UPLOAD_VERBOSITY.to_arg())
}

/// Build the `docker-login` subcommand under `extend`.
///
/// Six flags matching the Go `extend-helper-cli` surface: `--namespace`,
/// `--app`, `--print`, `--print-format`, plus two compat flags (`--login`,
/// `--verbosity`) registered via the shared [`compat_flags`] mechanism so
/// a notice is emitted when either is explicitly supplied.
///
/// `--print-format` (formerly `--format`) was renamed to avoid shadowing
/// the global `--format` flag, which controls the output envelope.
fn build_docker_login_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("docker-login")
        .help_template(template)
        .about("Log in to the Extend app container registry")
        .long_about(
            "Log in to the Extend app container registry.\n\n\
             Gets short-lived credentials for one Extend app and runs\n\
             `docker login`.\n\n\
             With --print, writes the credentials to stdout instead of\n\
             running Docker.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("print")
                .long("print")
                .short('p')
                .help("Print credentials to stdout instead of running docker login")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("print-format")
                .long("print-format")
                .help("Output format for --print")
                .value_name("json|token")
                .default_value("json"),
        )
        .arg(crate::invocation::compat_flags::DOCKER_LOGIN_LOGIN.to_arg())
        .arg(crate::invocation::compat_flags::DOCKER_LOGIN_VERBOSITY.to_arg())
}

/// Build the `security-assessment` subcommand under `extend`, with its
/// `list`, `list-endpoints`, `result`, and `request` actions.
///
/// `list` and `list-endpoints` are registered as `service_shims` entries
/// instead, rewriting straight to `ags csm security-assessment
/// {list,get-app-endpoints}`. `result` and `request` are native.
///
/// Build the `result` subcommand under `security-assessment`.
fn build_security_assessment_result_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("result")
        .help_template(template)
        .about("Download a completed security assessment report")
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("report-format")
                .long("report-format")
                .help("Report file format")
                .value_name("pdf|md")
                .default_value("pdf"),
        )
        .arg(
            // Named `--report-output`, not `--output` — the latter is
            // already a reserved global flag (writes a response body to a
            // file), pre-scanned out of argv before any subcommand flag is
            // parsed. Same naming-collision fix as `--report-format` above.
            Arg::new("report-output")
                .long("report-output")
                .short('o')
                .help("Local file path to write the report to (default: <app>-<engagementId>-report.<ext>)")
                .value_name("path"),
        )
        .arg(
            Arg::new("engagement-id")
                .long("engagement-id")
                .help("Engagement (session) id of the report to download, skipping the picker")
                .value_name("id"),
        )
}

/// Build the `request` subcommand under `security-assessment`.
///
/// Without `--all-endpoints`/`--operation-ids`, prompts interactively through
/// a single-screen endpoint checklist (requires a real terminal). `--permission`
/// is repeatable, one per endpoint needing a permission override.
fn build_security_assessment_request_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("request")
        .help_template(template)
        .about("Request a security assessment for an Extend app")
        .long_about(
            "Request a security assessment for an Extend app.\n\n\
             Lists the app's testable endpoints. Without --all-endpoints or\n\
             --operation-ids, prompts a checklist so you can choose which to\n\
             include and fill in permissions that were not discovered\n\
             automatically.\n\n\
             Warns before submitting if any selected endpoint can modify or\n\
             delete data.\n\n\
             With --wait, waits until the session reaches COMPLETED or FAILED,\n\
             polling every 10s up to --wait-limit seconds (default 1800) and\n\
             printing the current status each poll (hidden with --quiet).\n\
             Ctrl-C stops only the local wait. The session keeps running;\n\
             check it later with\n\
             'ags extend security-assessment list --namespace <namespace>'.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n      \
             --yes                        Skip the mutating-endpoint confirmation\n      \
             --dry-run                    Preview without requesting an assessment\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("all-endpoints")
                .long("all-endpoints")
                .help("Select every discovered endpoint (non-interactive)")
                .action(clap::ArgAction::SetTrue)
                .conflicts_with("operation-ids"),
        )
        .arg(
            Arg::new("operation-ids")
                .long("operation-ids")
                .help("Select exactly these endpoints by operation id (non-interactive)")
                .value_name("id1,id2,..."),
        )
        .arg(
            Arg::new("permission")
                .long("permission")
                .help("Permission override for one endpoint, repeatable")
                .value_name("operationId=RESOURCE [ACTION]")
                .action(clap::ArgAction::Append),
        )
        .arg(
            Arg::new("wait")
                .long("wait")
                .help("Wait until the session reaches COMPLETED or FAILED")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("wait-limit")
                .long("wait-limit")
                .help("Maximum seconds to wait before giving up (default 1800)")
                .value_name("SECONDS")
                .value_parser(clap::value_parser!(u64))
                .requires("wait"),
        )
}

/// Build the `update-var` subcommand under `extend`.
///
/// Five flags: `--key`, `--value` (both required), `--description`,
/// `--sensitive` (bool, default false — presence checked via
/// `ArgMatches::value_source` to distinguish "not supplied" from
/// "supplied"), `--force`. `--app`/`-a` is required, matching
/// `docker-login`'s pattern. `--namespace`/`-n` is the global flag and is
/// NOT registered here.
fn build_update_var_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("update-var")
        .help_template(template)
        .about("Create or update an Extend app environment variable")
        .long_about(
            "Create or update an Extend app environment variable.\n\n\
             Sets the variable named --key to --value when it already exists.\n\
             Pass --force to create it when it does not. When --sensitive or\n\
             --description is omitted, the current setting is kept. Pass\n\
             --sensitive false to stop masking the value.\n\n\
             Prefer --value-stdin over --value so the value is not saved in\n\
             shell history.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n      \
             --dry-run                    Preview without executing\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("key")
                .long("key")
                .help("Environment variable name")
                .value_name("key")
                .required(true),
        )
        .arg(
            Arg::new("value")
                .long("value")
                .help("Variable value (visible in shell history)")
                .value_name("value")
                .required_unless_present("value-stdin")
                .conflicts_with("value-stdin")
                .allow_hyphen_values(true),
        )
        .arg(
            Arg::new("value-stdin")
                .long("value-stdin")
                .help("Read variable value from stdin")
                .action(clap::ArgAction::SetTrue)
                .conflicts_with("value"),
        )
        .arg(
            Arg::new("description")
                .long("description")
                .help("Variable description (kept when omitted)")
                .value_name("text"),
        )
        .arg(
            Arg::new("sensitive")
                .long("sensitive")
                .help(
                    "Mask the value. Defaults to false when creating. On update, the current \
                     setting is kept when omitted. Pass false to stop masking.",
                )
                .value_parser(clap::value_parser!(bool))
                .num_args(0..=1)
                .default_missing_value("true"),
        )
        .arg(
            Arg::new("force")
                .long("force")
                .help("Create the variable when --key does not exist yet")
                .action(clap::ArgAction::SetTrue),
        )
}

/// Build the `image-upload` subcommand under `extend`.
///
/// Nine flags matching the Go `extend-helper-cli` surface: `--app`,
/// `--image-tag`, `--dockerfile`, `--platform`, `--work-dir`, `--login`,
/// `--retry-limit`, `--retry-interval`, `--retry-rate`.
///
/// `--namespace`, `--dry-run`, and `--format` are globals and are NOT
/// registered on this command. `--verbosity` is deferred to a separate PR.
fn build_image_upload_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("image-upload")
        .help_template(template)
        .about("Build and push an Extend app container image")
        .long_about(
            "Build and push an Extend app container image.\n\n\
             Builds the image from a Dockerfile and pushes it to the Extend\n\
             app container registry. Requires Docker or Podman on PATH.\n\n\
             With --login, logs in to the registry before building. Without\n\
             --login, the registry must already be logged in.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n      \
             --dry-run                    Preview without executing\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("image-tag")
                .long("image-tag")
                .short('t')
                .help("Image tag to build and push")
                .value_name("tag")
                .required(true)
                .value_parser(parse_docker_tag),
        )
        .arg(
            Arg::new("dockerfile")
                .long("dockerfile")
                .short('f')
                .help("Path to the Dockerfile")
                .value_name("path")
                .default_value("Dockerfile"),
        )
        .arg(
            Arg::new("platform")
                .long("platform")
                .short('p')
                .help("Target platform(s)")
                .value_name("platform")
                .action(clap::ArgAction::Append)
                .default_value("linux/amd64"),
        )
        .arg(
            Arg::new("work-dir")
                .long("work-dir")
                .short('w')
                .help("Build context directory")
                .value_name("path"),
        )
        .arg(
            Arg::new("login")
                .long("login")
                .short('l')
                .help("Log in to the registry before building")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("retry-limit")
                .long("retry-limit")
                .help("Number of retries on failure (0 = no retries)")
                .value_name("n")
                .default_value("0")
                .value_parser(clap::value_parser!(u32)),
        )
        .arg(
            Arg::new("retry-interval")
                .long("retry-interval")
                .help("Base interval between retries in seconds")
                .value_name("seconds")
                .default_value("1.0")
                .allow_hyphen_values(true)
                .value_parser(parse_finite_nonneg_f64),
        )
        .arg(
            Arg::new("retry-rate")
                .long("retry-rate")
                .help("Exponential backoff rate multiplier")
                .value_name("rate")
                .default_value("2.0")
                .allow_hyphen_values(true)
                .value_parser(parse_finite_nonneg_f64),
        )
}

/// Build the `update-secret` subcommand under `extend`.
///
/// Six flags: `--key` (required), `--value` / `--value-stdin` (exactly one
/// required), `--description`, `--sensitive` (bool-valued via
/// `num_args(0..=1)` + `default_missing_value("true")` — the same shape
/// as `update-var`; only the CREATE default differs: `true` here vs `false`
/// for `update-var`), `--force`. `--app`/`-a` is required.
/// `--namespace`/`-n` is the global flag and is NOT registered here.
///
/// `--value-stdin` mirrors the `--client-secret-stdin` pattern from
/// `build_login_subcommand()`: mutually exclusive with `--value`, reads a
/// single line from stdin so the plaintext never appears in shell history.
fn build_update_secret_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("update-secret")
        .help_template(template)
        .about("Create or update an Extend app environment secret")
        .long_about(
            "Create or update an Extend app environment secret.\n\n\
             Sets the secret named --key to --value when it already exists.\n\
             Pass --force to create it when it does not. When --sensitive or\n\
             --description is omitted, the current setting is kept. A new\n\
             secret is masked unless you pass --sensitive false.\n\n\
             Prefer --value-stdin over --value so the secret is not saved in\n\
             shell history.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n      \
             --dry-run                    Preview without executing\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("key")
                .long("key")
                .help("Environment secret name")
                .value_name("key")
                .required(true),
        )
        .arg(
            Arg::new("value")
                .long("value")
                .help("Secret value (insecure — visible in shell history)")
                .value_name("value")
                .required_unless_present("value-stdin")
                .conflicts_with("value-stdin")
                .allow_hyphen_values(true),
        )
        .arg(
            Arg::new("value-stdin")
                .long("value-stdin")
                .help("Read secret value from stdin")
                .action(clap::ArgAction::SetTrue)
                .conflicts_with("value"),
        )
        .arg(
            Arg::new("description")
                .long("description")
                .help("Secret description (kept when omitted)")
                .value_name("text"),
        )
        .arg(
            Arg::new("sensitive")
                .long("sensitive")
                .help(
                    "Mask the value. Defaults to true. On update, the current setting is \
                     kept when omitted. Pass false to stop masking.",
                )
                .value_parser(clap::value_parser!(bool))
                .num_args(0..=1)
                .default_missing_value("true"),
        )
        .arg(
            Arg::new("force")
                .long("force")
                .help("Create the secret when --key does not exist yet")
                .action(clap::ArgAction::SetTrue),
        )
}

/// Build the `database-tunnel` subcommand under `extend`.
///
/// Two flags: `--resource-name` / `-r` (required) and `--local-port` / `-p`
/// (required, u16). `--namespace` is a global flag and is NOT registered on
/// this command. The old name `tunnel` stays as a hidden alias for one
/// release: `ags extend tunnel` still opens this command and does not
/// appear in `ags extend --help`. Pod targeting stays on
/// `remote-debug connect`; this command never sends `podName`.
fn build_tunnel_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("database-tunnel")
        .alias("tunnel")
        .help_template(template)
        .about("Connect to an Extend database from your machine")
        .long_about(
            "Connect to an Extend database from your machine.\n\n\
             Opens a port on localhost and forwards it to a NoSQL, SQL, or\n\
             Key Value Store database. Use the Resource Name shown on that\n\
             database's page in the Admin Portal. The command keeps running\n\
             until you press Ctrl-C.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("resource-name")
                .long("resource-name")
                .short('r')
                .help("Resource Name from the database page in the Admin Portal")
                .value_name("name")
                .required(true),
        )
        .arg(
            Arg::new("local-port")
                .long("local-port")
                .short('p')
                .help("Port on localhost for your database client")
                .value_name("port")
                .required(true)
                .value_parser(clap::value_parser!(u16)),
        )
}

/// Build the `connect` subcommand under `remote-debug`.
///
/// Three flags: `--app` (required), `--local-grpc-port` (default
/// `"localhost:6565"`), `--local-http-port` (default `"localhost:8000"`).
/// `--namespace` is a global flag and is NOT registered on this command.
fn build_remote_debug_connect_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("connect")
        .help_template(template)
        .about("Connect Remote Debug to your machine")
        .long_about(
            "Connect Remote Debug to your machine.\n\n\
             Routes the Extend app's live traffic to your local app so you\n\
             can debug it without rebuilding or redeploying the image. The\n\
             app must be running and Remote Debug must be enabled\n\
             (see 'ags extend remote-debug enable'). The command keeps\n\
             running until you press Ctrl-C.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("local-grpc-port")
                .long("local-grpc-port")
                .help("Local gRPC address or bare port")
                .value_name("addr")
                .default_value("localhost:6565"),
        )
        .arg(
            Arg::new("local-http-port")
                .long("local-http-port")
                .help("Local HTTP address or bare port")
                .value_name("addr")
                .default_value("localhost:8000"),
        )
}

/// Build the `enable` subcommand under `remote-debug`.
///
/// One required flag: `--app`. `--namespace` is a global flag.
fn build_remote_debug_enable_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("enable")
        .help_template(template)
        .about("Enable Remote Debug for an Extend app")
        .long_about(
            "Enable Remote Debug for an Extend app.\n\n\
             Warns that Remote Debug can slow the app down. If the app is\n\
             running, asks you to confirm, because enabling Remote Debug\n\
             restarts the app. Pass --yes to skip the prompt.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n  \
             -y, --yes                    Skip confirmation prompt\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
}

/// Build the `disable` subcommand under `remote-debug`.
///
/// One required flag: `--app`. `--namespace` is a global flag.
fn build_remote_debug_disable_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("disable")
        .help_template(template)
        .about("Disable Remote Debug for an Extend app")
        .long_about(
            "Disable Remote Debug for an Extend app.\n\n\
             If the app is running, asks you to confirm, because disabling\n\
             Remote Debug restarts the app. Pass --yes to skip the prompt.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n  \
             -y, --yes                    Skip confirmation prompt\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
}

/// Build the `remote-debug` command group with all three subcommands.
///
/// Previously the group was created implicitly by the shim table and
/// promoted to visible via `mut_subcommand`. Now that `disable` is a
/// native command (no longer a shim), the group is built directly here.
fn build_remote_debug_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("remote-debug")
        .help_template(template)
        .about("Remote Debug commands")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_remote_debug_connect_subcommand())
        .subcommand(build_remote_debug_enable_subcommand())
        .subcommand(build_remote_debug_disable_subcommand())
}

/// Build the `logs` command group with log-related subcommands.
fn build_logs_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("logs")
        .help_template(template)
        .about("Extend app logs")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_logs_stream_subcommand())
}

/// Build the `stream` subcommand under `logs`.
///
/// Flags: `--app` (required), `--follow`, `--tail-lines` (default 100,
/// alias `--tail`), `--pods` (default 1), `--since-seconds`, `--previous`.
/// Integer flags must be at least 1.
fn build_logs_stream_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("stream")
        .help_template(template)
        .about("Stream an Extend app's container logs")
        .long_about(
            "Stream an Extend app's container logs.\n\n\
             Prints each log line. Without --follow, prints recent lines and\n\
             exits. With --follow, keeps printing new lines until you press\n\
             Ctrl-C.\n\n\
             With --format json and --follow, each line is one JSON object\n\
             and the command does not exit on its own.",
        )
        .after_help(
            "Global flags:\n  \
             -n, --namespace <namespace>  Game namespace\n\n\
             Use 'ags --help' for all global flags.",
        )
        .disable_help_subcommand(true)
        .arg(
            Arg::new("app")
                .long("app")
                .short('a')
                .help("Extend app name")
                .value_name("app")
                .required(true),
        )
        .arg(
            Arg::new("follow")
                .long("follow")
                .short('f')
                .help("Keep the connection open and print new lines as they arrive")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("tail-lines")
                .long("tail-lines")
                .visible_alias("tail")
                .help("Number of recent lines to fetch per pod")
                .value_name("lines")
                .default_value("100")
                .value_parser(parse_at_least_one_u32),
        )
        .arg(
            Arg::new("pods")
                .long("pods")
                .help("Maximum number of pods to stream from")
                .value_name("count")
                .default_value("1")
                .value_parser(parse_at_least_one_u32),
        )
        .arg(
            Arg::new("since-seconds")
                .long("since-seconds")
                .help("Only return logs newer than this many seconds")
                .value_name("seconds")
                .value_parser(parse_at_least_one_u32),
        )
        .arg(
            Arg::new("previous")
                .long("previous")
                .help("Logs of each pod's previous container instance. A pod whose container has not restarted prints no log lines; the server says why when that pod's stream finishes")
                .action(clap::ArgAction::SetTrue),
        )
}

/// Whether the hand-written `crash-url` group is listed under the
/// `crash-reporting` service: in `ags describe crash-reporting` and in the
/// shell completion tree.
///
/// Off until the AGS SDK release that carries crash reporting ships; turn it
/// on then. `ags crash-reporting crash-url ...` and its `--help` work either
/// way, because the router sends `crash-reporting crash-url` to the
/// hand-written group before the service sees it. The service's own
/// `ags crash-reporting --help` does not list `crash-url` either way.
pub const LIST_CRASH_REPORTING_COMMANDS: bool = false;

/// The bundled service the hand-written `crash-url` group lives beside.
pub const CRASH_REPORTING_SERVICE: &str = "crash-reporting";

/// The hand-written group under `crash-reporting`, run by the builtin route.
pub const CRASH_URL_GROUP: &str = "crash-url";

/// Build the clap tree that parses `ags crash-reporting crash-url ...`.
///
/// The `crash-reporting` root here only wraps the hand-written `crash-url`
/// group, so it carries no help text of its own: the router sends nothing
/// else here, and `ags crash-reporting` and its `--help` are the bundled
/// service's.
pub fn build_crash_reporting_command() -> Command {
    Command::new(CRASH_REPORTING_SERVICE)
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_crash_url_subcommand())
}

/// Build the `crash-url` group under `crash-reporting`.
pub fn build_crash_url_subcommand() -> Command {
    Command::new(CRASH_URL_GROUP)
        .about("Set or show the crash report URL of an Unreal project")
        .disable_help_subcommand(true)
        .arg_required_else_help(true)
        .subcommand_required(true)
        .subcommand(build_crash_url_set_subcommand())
        .subcommand(build_crash_url_get_subcommand())
}

/// Build the `set` subcommand under `crash-reporting crash-url`.
///
/// `--project` and `--client-id` are local flags; `--yes`, `--no-input`,
/// `--dry-run` and `--format` are global flags. The global `--namespace` is
/// refused: the namespace comes from the project's AGS SDK settings.
fn build_crash_url_set_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("set")
        .help_template(template)
        .about("Send an Unreal project's crash reports to AGS crash reporting")
        .long_about(
            "Send an Unreal project's crash reports to AGS crash reporting.\n\n\
             Writes DataRouterUrl under [CrashReportClient] in the project's\n\
             Config/DefaultEngine.ini. The URL is built from the base URL, the\n\
             namespace and the client ID in the project's AGS SDK settings\n\
             ([/Script/AccelByteUe4Sdk.AccelByteSettings] in Config/DefaultEngine.ini);\n\
             --client-id overrides the client ID. No sign-in is needed.\n\
             Every other line of the file is kept as it is.\n\n\
             An existing AGS crash reporting URL is replaced. A URL for another\n\
             crash backend is replaced only after you confirm, or with --yes.",
        )
        .disable_help_subcommand(true)
        .arg(project_arg())
        .arg(
            Arg::new("client-id")
                .long("client-id")
                .help(
                    "The game's IAM client ID, which crash reports are sent with; \
                     overrides ClientId in the project's AGS SDK settings",
                )
                .value_name("id")
                .value_parser(clap::builder::NonEmptyStringValueParser::new()),
        )
}

/// Build the `get` subcommand under `crash-reporting crash-url`.
fn build_crash_url_get_subcommand() -> Command {
    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("get")
        .help_template(template)
        .about("Show an Unreal project's crash report URL")
        .long_about(
            "Show an Unreal project's crash report URL.\n\n\
             Prints the DataRouterUrl under [CrashReportClient] in the project's\n\
             Config/DefaultEngine.ini, and whether it points at AGS crash reporting\n\
             (ags), at another crash backend (other), or is not set (none). When it\n\
             is not set, the command exits with code 1.",
        )
        .disable_help_subcommand(true)
        .arg(project_arg())
}

/// The `--project` flag shared by `crash-reporting crash-url set` and `get`; without it
/// the command uses the current folder.
fn project_arg() -> Arg {
    Arg::new("project")
        .long("project")
        .help(
            "The Unreal project folder, the one that holds the .uproject file \
             (default: the current folder)",
        )
        .value_name("dir")
        .value_parser(clap::builder::NonEmptyStringValueParser::new())
}

/// Build the hand-written `ags ams upload` command.
///
/// Injected into the generated `ams` service tree by
/// `routes::service::clap_tree`, so it appears in `ags ams --help` and in
/// shell completions alongside the spec-derived resources. It is hand-written
/// because no OpenAPI operation describes it: the CLI archives a directory
/// locally, then ships it through pre-signed URLs.
pub fn build_ams_upload_command() -> Command {
    use ags_runtime::runtime::ams_upload::{TargetArchitecture, DEFAULT_PART_CONCURRENCY};

    let template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("upload")
        .help_template(template)
        .about("Upload a dedicated-server image to AMS")
        .long_about(
            "Upload a dedicated-server image to AMS.\n\n\
             \x20 Archives the build directory, uploads it, and registers it as an AMS\n\
             \x20 image ready to be referenced by a fleet. Credentials and the platform\n\
             \x20 host come from your login or profile, as with every other command.\n\n\
             \x20 The entrypoint must be a 64-bit little-endian ELF binary (x86-64 or\n\
             \x20 aarch64), or a shell script — in which case --target-arch is required.\n\n\
             \x20 Requires the AMS:UPLOAD permission with Create and Update, entered\n\
             \x20 un-namespaced. That is a different permission from the AMS:IMAGE behind\n\
             \x20 'ags ams images', so being able to list images is not enough. For CI, use\n\
             \x20 a confidential IAM client with AGS_CLIENT_ID / AGS_CLIENT_SECRET.\n\n\
             \x20 --namespace is accepted but ignored: AMS derives the destination from\n\
             \x20 the access token, so images land in the namespace the client belongs to.",
        )
        .term_width(120)
        .bin_name("ags ams upload")
        .disable_help_subcommand(true)
        .arg(
            Arg::new("path")
                .long("path")
                .value_name("path")
                .help("Directory to upload")
                .default_value("."),
        )
        .arg(
            Arg::new("executable")
                .long("executable")
                .value_name("path")
                .help("Required. Entrypoint to run, relative to --path")
                .required(true),
        )
        .arg(
            Arg::new("image-name")
                .long("image-name")
                .value_name("name")
                .help("Required. Name of the image to create")
                .required(true),
        )
        .arg(
            Arg::new("target-arch")
                .long("target-arch")
                .value_name("arch")
                .help("Target architecture; required for a shell-script entrypoint")
                .value_parser(TargetArchitecture::all()),
        )
        .arg(
            Arg::new("symbol-files")
                .long("symbol-files")
                .help("Include debug-symbol files (.pdb, .sym, .debug) in the archive")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("skip-script-validation")
                .long("skip-script-validation")
                .help("Upload a shell-script entrypoint without validating it")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            Arg::new("upload-url")
                .long("upload-url")
                .value_name("url")
                .help("AMS upload host to use instead of discovering one"),
        )
        .arg(
            Arg::new("part-concurrency")
                .long("part-concurrency")
                .value_name("count")
                .help("Parts to upload at once for archives over 500 MiB")
                .value_parser(clap::value_parser!(u16).range(1..=32))
                .default_value(DEFAULT_PART_CONCURRENCY.to_string()),
        )
}

/// Build the `ags workflow` command and its `run` / `list` subcommands.
pub fn build_workflow_command() -> Command {
    let subcommand_template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    let run_template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}{after-help}"
        .to_string();

    Command::new("workflow")
        .help_template(subcommand_template.clone())
        .about("Run a registered multi-step workflow")
        .disable_help_subcommand(true)
        .subcommand_required(false)
        .subcommand(
            Command::new("run")
                .help_template(run_template)
                .about("Execute a registered workflow by id")
                .after_help(
                    "Each workflow declares its own --<input> flags. Run\n  \
                     ags workflow run <workflow-id> --help\nto see a specific \
                     workflow's flags.",
                )
                .disable_help_subcommand(true)
                .arg(
                    Arg::new("workflow-id")
                        .help("Id of the registered workflow to run")
                        .required(false),
                ),
        )
        .subcommand(
            Command::new("list")
                .help_template(subcommand_template.clone())
                .about("List registered workflows")
                .disable_help_subcommand(true),
        )
        .subcommand(
            Command::new("add")
                .help_template(subcommand_template.clone())
                .about("Validate and install a workflow YAML file")
                .long_about(
                    "Validate and install a workflow YAML file.\n\n\
                     The file is parsed and compiled, then copied into the CLI's\n\
                     config directory as <id>.yaml, named after its own `id:`\n\
                     field. That installed copy — not <path> — is what\n\
                     `workflow run`/`workflow list` use afterward, so editing\n\
                     <path> later has no effect until you run `add` again.\n\
                     Every file must declare a `workflow_protocol_version` field\n\
                     naming the workflow YAML protocol version it targets;\n\
                     `ags workflow template` fills this in automatically.\n\
                     Use --validate-only to check the file without installing it.",
                )
                .disable_help_subcommand(true)
                .arg(
                    Arg::new("path")
                        .required(true)
                        .help("Path to the workflow YAML file"),
                )
                .arg(
                    Arg::new("validate-only")
                        .long("validate-only")
                        .help("Validate without installing")
                        .action(clap::ArgAction::SetTrue),
                ),
        )
        .subcommand(
            Command::new("template")
                .help_template(subcommand_template.clone())
                .about("Print or write a starter workflow YAML skeleton")
                .disable_help_subcommand(true)
                .arg(
                    Arg::new("output")
                        .long("output")
                        .value_name("PATH")
                        .help("Write the skeleton to this path instead of stdout"),
                ),
        )
        .subcommand(
            Command::new("remove")
                .help_template(subcommand_template.clone())
                .about("Remove an installed external workflow YAML file")
                .long_about(
                    "Remove a workflow previously installed via `ags workflow add`.\n\n\
                     Only external workflows installed under the CLI's config\n\
                     directory can be removed this way. Built-in workflows\n\
                     (bundled into the `ags` binary, whether Rust or YAML)\n\
                     cannot be removed and produce an error naming the\n\
                     workflow as built-in.",
                )
                .disable_help_subcommand(true)
                .arg(
                    Arg::new("id")
                        .required(true)
                        .help("Id of the installed workflow to remove"),
                ),
        )
}

/// Build the `ags workflow` command tree for shell-completion generation.
///
/// Same `list` subcommand as [`build_workflow_command`], but `run` is expanded
/// into one subcommand per registered workflow, each carrying that workflow's
/// own `--<input>` flags. This lets the shell complete both the workflow id
/// (`ags workflow run <TAB>`) and its flags (`ags workflow run season-pass
/// --<TAB>`).
///
/// The expansion is completion-only. The runtime routing and `--help` path use
/// the flat [`build_workflow_command`] with a positional `<workflow-id>`,
/// because `workflow run` parses its id and input flags itself (see
/// `routes::workflow`).
pub fn build_workflow_completion_command() -> Command {
    use ags_runtime::runtime::workflows::{compile::compile_workflow, registry};

    let subcommand_template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    let mut run = Command::new("run")
        .help_template(subcommand_template.clone())
        .about("Execute a registered workflow by id")
        .disable_help_subcommand(true);

    // Seed every bundled service into the catalogue up front so the
    // `get_or_load` calls inside `compile_workflow` hit the in-memory cache and
    // never fall through to the on-disk parsed-schema cache — which would do
    // disk I/O and block on (and print progress for) its file lock. Completion
    // generation must stay pure and offline. A corrupt bundled spec is surfaced
    // by the service loop in `build_full_command`; here it is simply skipped.
    let mut catalogue = Catalogue::new();
    for service in Catalogue::service_ids() {
        let _ = catalogue.get_or_load_bundled(service);
    }

    // A workflow whose definition fails to compile is skipped so completion
    // generation still succeeds for the rest.
    for id in registry().ids() {
        let Some(workflow) = registry().resolve(id) else {
            continue;
        };
        if let Ok(compiled) = compile_workflow(workflow.definition(), &mut catalogue) {
            run = run.subcommand(
                crate::invocation::workflows::build_registered_workflow_clap(&compiled)
                    .about(compiled.name.clone()),
            );
        }
    }

    Command::new("workflow")
        .help_template(subcommand_template.clone())
        .about("Run a registered multi-step workflow")
        .disable_help_subcommand(true)
        .subcommand_required(false)
        .subcommand(run)
        .subcommand(
            Command::new("list")
                .help_template(subcommand_template.clone())
                .about("List registered workflows")
                .disable_help_subcommand(true),
        )
        .subcommand(Command::new("add"))
        .subcommand(Command::new("template"))
        .subcommand(Command::new("remove"))
}

// ── Helpers ──

// Auth

/// Build the login subcommand with all auth flags.
fn build_login_subcommand() -> Command {
    let login_help_template = "{about-with-newline}\n\
        {usage-heading}\n  {usage}\n\n\
        {all-args}"
        .to_string();

    Command::new("login")
        .help_template(login_help_template)
        .about("Log in to AccelByte")
        .long_about(
            "Log in to AccelByte\n\n\
             \x20 Authenticates and stores credentials locally. The --grant flag\n\
             \x20 determines the login method.\n\n\
             \x20 Authorization code (default):\n\n\
             \x20   ags auth login\n\n\
             \x20   Browser-based login using PKCE. Requires a public IAM client\n\
             \x20   with http://127.0.0.1:<port> as a redirect URI (default port\n\
             \x20   is 8080, change with --port).\n\n\
             \x20 Client credentials (CI/service accounts):\n\n\
             \x20   ags auth login --grant client-credentials\n\n\
             \x20   Authenticates with a client secret. Requires a confidential\n\
             \x20   IAM client. You will be prompted for any values not provided\n\
             \x20   via flags or environment.\n\n\
             \x20 Access token (pre-authenticated):\n\n\
             \x20   AGS_ACCESS_TOKEN=<token> ags iam users search ...\n\n\
             \x20   Bypass login entirely with a pre-obtained token. No\n\
             \x20   credentials are stored.\n\n\
             \x20 Resolution order:\n\n\
             \x20   Base URL:       --base-url → AGS_BASE_URL → config → prompt\n\
             \x20   Client ID:      --client-id → AGS_CLIENT_ID → config → built-in client (browser login, some Base URLs) → prompt\n\
             \x20                   (browser login: press Enter at the prompt to create one)\n\
             \x20   Client Secret:  --client-secret → AGS_CLIENT_SECRET → keychain → prompt\n\n\
             \x20 With --format json, outputs one of:\n\
             \x20   {\"status\": \"logged_in\"}             — fresh successful grant\n\
             \x20   {\"status\": \"already_authenticated\"} — probe found a valid session\n\
             \x20   {\"status\": \"refreshed\"}             — probe refreshed an expired token",
        )
        .arg(
            Arg::new("grant")
                .long("grant")
                .help("Login method")
                .value_name("GRANT")
                .value_parser(clap::builder::PossibleValuesParser::new([
                    "authorization-code",
                    "client-credentials",
                ]))
                .default_value("authorization-code"),
        )
        .arg(
            Arg::new("base-url")
                .long("base-url")
                .help("Base URL (e.g. https://<studio-id>-<title-id>.prod.gamingservices.accelbyte.io)")
                .value_name("URL"),
        )
        .arg(
            Arg::new("client-id")
                .long("client-id")
                .help("OAuth client ID")
                .value_name("ID"),
        )
        .arg(
            Arg::new("client-secret")
                .long("client-secret")
                .help("Client secret (insecure — visible in shell history)")
                .value_name("SECRET")
                .conflicts_with("client-secret-stdin"),
        )
        .arg(
            Arg::new("client-secret-stdin")
                .long("client-secret-stdin")
                .help("Read client secret from stdin")
                .action(clap::ArgAction::SetTrue)
                .conflicts_with("client-secret"),
        )
        .arg(
            Arg::new("port")
                .long("port")
                .help("Callback server port, 1-65535 (default: 8080)")
                .value_name("PORT")
                .value_parser(clap::value_parser!(u16).range(1..)),
        )
}

// Command building

/// Global flags shown in help. These are pre-scanned from argv before Clap
/// parses, so they're defined here for display purposes only.
fn global_flag_args() -> Vec<Arg> {
    vec![
        Arg::new("dry-run")
            .long("dry-run")
            .help("Show HTTP request without executing")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("format")
            .long("format")
            .help("Output format for automation [json]")
            .long_help(
                "Output format for automation.\n\n\
                 Use --format json for machine-readable output in scripts and CI pipelines.\n\
                 Human-readable output (the default) may change between releases and\n\
                 should not be parsed programmatically.",
            )
            .global(true),
        Arg::new("ui")
            .long("ui")
            .help("Presentation backend for human output [auto|plain|inline|fullscreen]")
            .long_help(
                "Presentation backend for human output.\n\n\
                 Defaults to auto, which selects plain, inline, or fullscreen from the\n\
                 command and terminal. Use plain for line-oriented output, inline for an\n\
                 in-cursor surface, or fullscreen for an alternate-screen surface. --ui\n\
                 only affects presentation and cannot be combined with --format json.\n\n\
                 inline and fullscreen apply to workflow runs and interactive commands\n\
                 that gather input; read-only one-shot commands (e.g. auth status,\n\
                 config get) render plain regardless of --ui.",
            )
            .global(true),
        Arg::new("namespace")
            .long("namespace")
            .short('n')
            .help("Override namespace (default from config)")
            .global(true),
        Arg::new("no-color")
            .long("no-color")
            .help("Disable colored output")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("no-input")
            .long("no-input")
            .help("Disable all interactive prompts")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("output")
            .long("output")
            .help("Write response body to <path> (use '-' for stdout)")
            .long_help(
                "Write the raw response body to <path> instead of rendering it.\n\
                 Use '-' as <path> to write to stdout.\n\n\
                 Works for any response type. For binary-producing endpoints\n\
                 (image/png, application/zip, etc.) this flag, or a redirected\n\
                 stdout, is required — the CLI refuses to dump raw bytes onto\n\
                 an interactive terminal.",
            )
            .global(true),
        Arg::new("quiet")
            .long("quiet")
            .short('q')
            .help("Suppress non-essential output")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("verbose")
            .long("verbose")
            .short('v')
            .help("Show resolution trace and request/response details")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("yes")
            .long("yes")
            .short('y')
            .help("Skip confirmation prompts")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("skeleton")
            .long("skeleton")
            .help("Output a JSON request body template (for operations with --json)")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("timeout")
            .long("timeout")
            .help("Request timeout in seconds (default 60)")
            .global(true),
        Arg::new("page-all")
            .long("page-all")
            .help("Fetch all pages of paginated results")
            .action(clap::ArgAction::SetTrue)
            .global(true),
        Arg::new("page-limit")
            .long("page-limit")
            .help("Max pages to fetch with --page-all (default 10, max 100)")
            .global(true),
    ]
}

// ── Value parsers for image-upload flags ──

/// Parse an f64 value that must be finite and non-negative.
///
/// Used as the `value_parser` for `--retry-interval` and `--retry-rate`.
/// Rejects negative, NaN, and infinite values at the CLI edge so they
/// never reach `Duration::from_secs_f64` (which panics on such inputs).
fn parse_finite_nonneg_f64(s: &str) -> Result<f64, String> {
    let val: f64 = s
        .parse()
        .map_err(|e: std::num::ParseFloatError| e.to_string())?;
    if !val.is_finite() {
        return Err("must be a finite number".to_string());
    }
    if val < 0.0 {
        return Err("must be non-negative".to_string());
    }
    Ok(val)
}

/// Parse a `u32` that must be at least 1.
///
/// Used as the `value_parser` for `--tail-lines`, `--pods`, and
/// `--since-seconds` in `build_logs_stream_subcommand`. The built-in
/// `value_parser!(u32).range(1..)` prints the 32-bit maximum in its error
/// message, which is confusing. This parser says "must be at least 1".
pub(crate) fn parse_at_least_one_u32(s: &str) -> Result<u32, String> {
    let val: u32 = s
        .parse()
        .map_err(|e: std::num::ParseIntError| e.to_string())?;
    if val == 0 {
        return Err("must be at least 1".to_string());
    }
    Ok(val)
}

/// Parse and validate a Docker image tag for the clap `value_parser`.
///
/// Delegates to [`crate::invocation::handlers::extend::image_upload::check_docker_tag`]
/// so the charset rule has a single implementation.
fn parse_docker_tag(s: &str) -> Result<String, String> {
    crate::invocation::handlers::extend::image_upload::check_docker_tag(s)?;
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_workflow_command_includes_add_and_template() {
        let command = build_workflow_command();
        assert!(command.find_subcommand("add").is_some());
        assert!(command.find_subcommand("template").is_some());
    }

    #[test]
    fn test_build_workflow_command_includes_remove() {
        let command = build_workflow_command();
        assert!(command.find_subcommand("remove").is_some());
    }

    #[test]
    fn test_build_workflow_completion_command_includes_remove() {
        let command = build_workflow_completion_command();
        assert!(command.find_subcommand("remove").is_some());
    }

    // ── Extend subcommand flag-collision prohibition ──

    // ── Logs stream range-error tests ──

    #[test]
    fn logs_stream_tail_lines_zero_names_the_minimum() {
        let err = build_logs_stream_subcommand()
            .try_get_matches_from(["stream", "--app", "a", "--tail-lines", "0"])
            .unwrap_err();
        let rendered = err.to_string();
        let first_line = rendered.lines().next().unwrap();
        assert_eq!(
            first_line,
            "error: invalid value '0' for '--tail-lines <lines>': must be at least 1",
        );
        assert!(
            !rendered.contains("4294967295"),
            "must not contain the 32-bit maximum: {rendered}"
        );
    }

    #[test]
    fn logs_stream_pods_zero_names_the_minimum() {
        let err = build_logs_stream_subcommand()
            .try_get_matches_from(["stream", "--app", "a", "--pods", "0"])
            .unwrap_err();
        let rendered = err.to_string();
        let first_line = rendered.lines().next().unwrap();
        assert_eq!(
            first_line,
            "error: invalid value '0' for '--pods <count>': must be at least 1",
        );
        assert!(
            !rendered.contains("4294967295"),
            "must not contain the 32-bit maximum: {rendered}"
        );
    }

    #[test]
    fn logs_stream_since_seconds_zero_names_the_minimum() {
        let err = build_logs_stream_subcommand()
            .try_get_matches_from(["stream", "--app", "a", "--since-seconds", "0"])
            .unwrap_err();
        let rendered = err.to_string();
        let first_line = rendered.lines().next().unwrap();
        assert_eq!(
            first_line,
            "error: invalid value '0' for '--since-seconds <seconds>': must be at least 1",
        );
        assert!(
            !rendered.contains("4294967295"),
            "must not contain the 32-bit maximum: {rendered}"
        );
    }

    /// No `extend` subcommand may register a long or short flag that shadows
    /// a global flag consumed by `pre_scan_global_flags`. The global set is
    /// derived from `KNOWN_GLOBAL_FLAGS` — the same constant the prescan
    /// reads — so adding a new global flag automatically fails this test if
    /// any existing subcommand already uses that name.
    #[test]
    fn test_extend_subcommands_do_not_shadow_global_flags() {
        use std::collections::HashSet;

        // Derive the global long-flag and short-flag sets from the single
        // source of truth that `pre_scan_global_flags` consumes.
        let global_longs: HashSet<&str> = crate::invocation::flags::KNOWN_GLOBAL_FLAGS
            .iter()
            .filter(|(f, _)| f.starts_with("--"))
            .map(|(f, _)| *f)
            .collect();
        let global_shorts: HashSet<char> = crate::invocation::flags::KNOWN_GLOBAL_FLAGS
            .iter()
            .filter(|(f, _)| f.starts_with('-') && !f.starts_with("--"))
            .filter_map(|(f, _)| f.chars().nth(1))
            .collect();

        let cmd = build_extend_command();
        let mut collisions: Vec<String> = Vec::new();

        // Recursive walk: check every subcommand at every depth.
        fn walk(
            cmd: &Command,
            path: &str,
            global_longs: &HashSet<&str>,
            global_shorts: &HashSet<char>,
            collisions: &mut Vec<String>,
        ) {
            for arg in cmd.get_arguments() {
                if let Some(long) = arg.get_long() {
                    let flag_str = format!("--{long}");
                    if global_longs.contains(flag_str.as_str()) {
                        collisions.push(format!("{path}: --{long} shadows global flag"));
                    }
                }
                if let Some(short) = arg.get_short() {
                    if global_shorts.contains(&short) {
                        collisions.push(format!("{path}: -{short} shadows global flag"));
                    }
                }
            }
            for sub in cmd.get_subcommands() {
                let child_path = format!("{path} {}", sub.get_name());
                walk(sub, &child_path, global_longs, global_shorts, collisions);
            }
        }

        for sub in cmd.get_subcommands() {
            let path = format!("extend {}", sub.get_name());
            walk(sub, &path, &global_longs, &global_shorts, &mut collisions);
        }

        assert!(
            collisions.is_empty(),
            "extend subcommand flags shadow global flags:\n{}",
            collisions.join("\n")
        );
    }

    /// No `crash-reporting` subcommand flag may shadow a global flag: the prescan would
    /// consume it before clap sees it. Derived from `KNOWN_GLOBAL_FLAGS`.
    #[test]
    fn test_crash_reporting_subcommands_do_not_shadow_global_flags() {
        /// Every long flag in `cmd` and its subcommands, with its command path.
        fn long_flags(cmd: &Command, path: &str, found: &mut Vec<(String, String)>) {
            for arg in cmd.get_arguments() {
                if let Some(long) = arg.get_long() {
                    found.push((path.to_string(), format!("--{long}")));
                }
            }
            for sub in cmd.get_subcommands() {
                long_flags(sub, &format!("{path} {}", sub.get_name()), found);
            }
        }

        let mut found = Vec::new();
        long_flags(
            &build_crash_reporting_command(),
            "crash-reporting",
            &mut found,
        );
        let set_flags: Vec<&str> = found
            .iter()
            .filter(|(path, _)| path == "crash-reporting crash-url set")
            .map(|(_, flag)| flag.as_str())
            .collect();
        assert_eq!(set_flags, ["--project", "--client-id"]);

        let collisions: Vec<String> = found
            .iter()
            .filter(|(_, flag)| {
                crate::invocation::flags::KNOWN_GLOBAL_FLAGS
                    .iter()
                    .any(|(global, _)| global == flag)
            })
            .map(|(path, flag)| format!("{path}: {flag} shadows a global flag"))
            .collect();
        assert!(collisions.is_empty(), "{}", collisions.join("\n"));
        assert!(
            build_crash_reporting_command()
                .get_subcommands()
                .flat_map(|group| group.get_subcommands())
                .flat_map(|leaf| leaf.get_arguments())
                .all(|arg| arg.get_short().is_none()),
            "crash-reporting flags take no short form"
        );
    }

    /// With the switch on, `crash-url` goes under the `crash-reporting`
    /// service in the completion tree, and the tree still passes clap's own
    /// checks (a second root command of the same name would make it panic).
    #[test]
    fn test_list_crash_url_under_adds_group_to_crash_reporting_service_only() {
        let mut root = build_full_command();
        root = root.mut_subcommand(CRASH_REPORTING_SERVICE, |service| {
            list_crash_url_under(service, true)
        });
        root = root.mut_subcommand("iam", |service| list_crash_url_under(service, true));

        let crash_reporting = root.find_subcommand(CRASH_REPORTING_SERVICE).unwrap();
        assert!(crash_reporting.find_subcommand("crashes").is_some());
        let crash_url = crash_reporting.find_subcommand(CRASH_URL_GROUP).unwrap();
        let leaves: Vec<&str> = crash_url.get_subcommands().map(Command::get_name).collect();
        assert_eq!(leaves, ["set", "get"]);
        assert!(root
            .find_subcommand("iam")
            .unwrap()
            .find_subcommand(CRASH_URL_GROUP)
            .is_none());
        assert_eq!(
            root.get_subcommands()
                .filter(|c| c.get_name() == CRASH_REPORTING_SERVICE)
                .count(),
            1
        );
        root.debug_assert();
    }

    /// With the switch off, the service command comes back unchanged.
    #[test]
    fn test_list_crash_url_under_off_leaves_service_unchanged() {
        let service = build_full_command()
            .find_subcommand(CRASH_REPORTING_SERVICE)
            .unwrap()
            .clone();
        let before: Vec<String> = service
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        let after: Vec<String> = list_crash_url_under(service, false)
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect();
        assert_eq!(before, after);
        assert!(!after.iter().any(|name| name == CRASH_URL_GROUP));
    }

    /// Every flag in the `extend` command tree that is hidden or whose help
    /// text mentions "backward compatibility" must be declared through
    /// [`CompatFlag`] and registered in [`all_compat_flag_ids`]. A future
    /// route that adds a silent no-op flag via raw `Arg::new(...).hide(true)`
    /// bypassing CompatFlag will fail this test.
    ///
    /// Structural counterpart of `test_extend_subcommands_do_not_shadow_global_flags`.
    #[test]
    fn test_extend_hidden_compat_flags_registered_through_compat_flag() {
        use std::collections::HashSet;

        let known_compat_ids: HashSet<&str> =
            crate::invocation::compat_flags::all_compat_flag_ids()
                .iter()
                .copied()
                .collect();

        let cmd = build_extend_command();
        let mut unregistered: Vec<String> = Vec::new();

        fn walk(cmd: &Command, path: &str, known: &HashSet<&str>, unregistered: &mut Vec<String>) {
            for arg in cmd.get_arguments() {
                let help_text = arg.get_help().map(|h| h.to_string()).unwrap_or_default();
                let is_compat_like =
                    arg.is_hide_set() || help_text.contains("backward compatibility");
                if is_compat_like {
                    let id = arg.get_id().as_str();
                    if !known.contains(id) {
                        let long = arg.get_long().unwrap_or(id);
                        unregistered.push(format!(
                            "{path}: --{long} is hidden/compat-marked but not in CompatFlag registry"
                        ));
                    }
                }
            }
            for sub in cmd.get_subcommands() {
                let child_path = format!("{path} {}", sub.get_name());
                walk(sub, &child_path, known, unregistered);
            }
        }

        for sub in cmd.get_subcommands() {
            let path = format!("extend {}", sub.get_name());
            walk(sub, &path, &known_compat_ids, &mut unregistered);
        }

        assert!(
            unregistered.is_empty(),
            "Hidden/compat-marked flags not registered through CompatFlag:\n{}",
            unregistered.join("\n")
        );
    }
}
