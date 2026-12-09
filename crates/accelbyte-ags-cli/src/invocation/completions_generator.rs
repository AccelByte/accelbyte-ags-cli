//! Shell-completion script generation. Pure in-memory — no I/O, no auth,
//! no config reads — so this sits outside the `Runtime` impl and takes
//! no context.

use clap_complete::Shell;

use crate::invocation::builder;

/// Generate a shell-completion script for the given shell over the full
/// command tree.
pub fn generate_completion_script(shell: Shell) -> String {
    let mut command = builder::build_full_command();
    let mut buffer: Vec<u8> = Vec::new();
    clap_complete::generate(shell, &mut command, "ags", &mut buffer);
    String::from_utf8(buffer).expect("clap_complete produces UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zsh_script_has_compdef_marker() {
        let script = generate_completion_script(Shell::Zsh);
        assert!(script.contains("#compdef ags"));
        assert!(script.contains("_ags"));
    }

    #[test]
    fn test_bash_script_has_complete_marker() {
        let script = generate_completion_script(Shell::Bash);
        assert!(script.contains("complete -"));
    }

    #[test]
    fn test_fish_script_has_complete_c_ags() {
        let script = generate_completion_script(Shell::Fish);
        assert!(script.contains("complete -c ags"));
    }

    /// Completion scripts are generated from this tree, and every generator
    /// offers hidden commands too, so the hand-written `crash-url` group is
    /// left out of the tree until it is listed. `crash-reporting` itself is
    /// the bundled service and appears once, as the only root command of
    /// that name.
    #[test]
    fn test_completion_tree_lists_crash_url_under_crash_reporting_only_when_turned_on() {
        let root = builder::build_full_command();
        let crash_reporting: Vec<&clap::Command> = root
            .get_subcommands()
            .filter(|command| command.get_name() == "crash-reporting")
            .collect();
        assert_eq!(crash_reporting.len(), 1);
        assert!(
            crash_reporting[0].find_subcommand("crashes").is_some(),
            "crash-reporting must be the bundled service"
        );
        assert_eq!(
            crash_reporting[0].find_subcommand("crash-url").is_some(),
            builder::LIST_CRASH_REPORTING_COMMANDS
        );
    }

    #[test]
    fn test_powershell_script_has_register_marker() {
        let script = generate_completion_script(Shell::PowerShell);
        assert!(script.contains("Register-ArgumentCompleter"));
    }
}
