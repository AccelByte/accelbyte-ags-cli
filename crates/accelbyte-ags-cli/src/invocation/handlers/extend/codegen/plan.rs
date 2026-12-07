//! Pure planning for `ags extend codegen`: input validation and the
//! construction of the `make` command line.
//!
//! Nothing here spawns a process or writes a file, so every rule can be
//! tested without docker, `make` or WSL.

use std::path::{Path, PathBuf};

use crate::errors::{CliError, ErrorMetadata};

/// Default `make` target. Every extend template pack defines `all`.
pub(crate) const DEFAULT_TARGET: &str = "all";

/// Raw inputs of the command, as given on the command line.
#[derive(Debug, Clone)]
pub(crate) struct CodegenRequest {
    /// Unzipped template pack directory that contains the `Makefile`.
    pub pack_dir: PathBuf,
    /// Root of the SDK module repository the pack generates into.
    pub sdk_path: PathBuf,
    /// Directory with one OpenAPI 2.0 JSON file per service.
    pub spec_dir: PathBuf,
    /// Version tag of the `accelbyte/extend-codegen-cli` image.
    pub image_version: String,
    /// `make` targets to run, in order.
    pub targets: Vec<String>,
    /// Extra `NAME=value` make variables a pack needs (for example the
    /// Python pack's `VERSION`).
    pub extra_vars: Vec<String>,
}

/// Where `make` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    /// `make` is on the PATH of this machine (Linux, macOS).
    Native,
    /// `make` runs inside WSL, driven through `wsl.exe` (Windows).
    Wsl,
}

impl Host {
    /// The host that fits the operating system this binary runs on.
    pub(crate) fn detect() -> Self {
        if cfg!(windows) {
            Host::Wsl
        } else {
            Host::Native
        }
    }
}

/// A validated request, ready to run.
#[derive(Debug, Clone)]
pub(crate) struct CodegenPlan {
    /// Program to spawn (`make` or `wsl.exe`).
    pub program: String,
    /// Arguments for the program.
    pub args: Vec<String>,
    /// Directory to run the program in. `make` must run from the pack
    /// directory, because the pack mounts its working directory. `None` on
    /// WSL, where `wsl.exe --cd` sets it.
    pub working_dir: Option<PathBuf>,
    /// Service ids found in the spec directory, sorted.
    pub services: Vec<String>,
    /// Non-blocking findings the user should see before the run.
    pub warnings: Vec<String>,
}

impl CodegenPlan {
    /// The full command line as one display string.
    pub(crate) fn command_line(&self) -> String {
        let mut parts = vec![self.program.clone()];
        parts.extend(self.args.iter().cloned());
        parts.join(" ")
    }
}

/// Validate `request` against the file system and build the command.
///
/// Rules, each learnt from a manual run of the Go pack:
/// - the pack directory holds a `Makefile`;
/// - `SDK_PATH` is an existing directory (the pack generates into an
///   existing SDK checkout);
/// - the spec directory holds at least one `*.json` file, and lies inside
///   `SDK_PATH` or the pack directory, because the container mounts only
///   those two.
pub(crate) fn build_plan(request: &CodegenRequest, host: Host) -> Result<CodegenPlan, CliError> {
    validate_image_version(&request.image_version)?;
    for target in &request.targets {
        validate_target(target)?;
    }
    for assignment in &request.extra_vars {
        validate_extra_var(assignment)?;
    }

    let pack_dir = existing_dir(&request.pack_dir, "--pack-dir")?;
    if !pack_dir.join("Makefile").is_file() {
        return Err(usage(
            format!("No Makefile in the pack directory {}", pack_dir.display()),
            "Point --pack-dir at the unzipped template pack",
        ));
    }
    let sdk_path = existing_dir(&request.sdk_path, "--sdk-path")?;
    let spec_dir = existing_dir(&request.spec_dir, "--spec-dir")?;

    let services = list_services(&spec_dir)?;
    if services.is_empty() {
        return Err(usage(
            format!("No .json spec files in {}", spec_dir.display()),
            "Put one OpenAPI 2.0 JSON file per service in the spec directory",
        ));
    }
    if !spec_dir.starts_with(&sdk_path) && !spec_dir.starts_with(&pack_dir) {
        return Err(usage(
            format!(
                "The spec directory {} is outside both the SDK path and the pack directory",
                spec_dir.display()
            ),
            "The codegen container mounts only those two paths; move the specs inside the SDK path",
        ));
    }

    let mut warnings = Vec::new();
    if spec_dir != sdk_path.join("spec") {
        warnings.push(format!(
            "Some pack Makefiles read specs from {}/spec and ignore --spec-dir; \
             copy the spec files there if generation reports a missing file",
            sdk_path.display()
        ));
    }

    let targets: Vec<String> = if request.targets.is_empty() {
        vec![DEFAULT_TARGET.to_string()]
    } else {
        request.targets.clone()
    };
    let (program, args) = build_command(
        host,
        &pack_dir,
        &sdk_path,
        &spec_dir,
        &request.image_version,
        &targets,
        &request.extra_vars,
    )?;

    let working_dir = (host == Host::Native).then(|| pack_dir.clone());
    Ok(CodegenPlan {
        program,
        args,
        working_dir,
        services,
        warnings,
    })
}

/// Build the program and arguments that run the pack Makefile.
///
/// On [`Host::Wsl`] the command is `wsl.exe --cd <pack> -e make ...` with
/// every path converted to its `/mnt/<drive>/...` form.
pub(crate) fn build_command(
    host: Host,
    pack_dir: &Path,
    sdk_path: &Path,
    spec_dir: &Path,
    image_version: &str,
    targets: &[String],
    extra_vars: &[String],
) -> Result<(String, Vec<String>), CliError> {
    match host {
        Host::Native => {
            let mut args: Vec<String> = targets.to_vec();
            args.push(format!("CODEGEN_IMAGE_VERSION={image_version}"));
            args.push(format!("SDK_PATH={}", sdk_path.display()));
            args.push(format!("SPEC_PATH={}", spec_dir.display()));
            args.extend(extra_vars.iter().cloned());
            Ok(("make".to_string(), args))
        }
        Host::Wsl => {
            let mut args = vec![
                "--cd".to_string(),
                strip_verbatim_prefix(&pack_dir.display().to_string()),
                "-e".to_string(),
                "make".to_string(),
            ];
            args.extend(targets.iter().cloned());
            args.push(format!("CODEGEN_IMAGE_VERSION={image_version}"));
            args.push(format!("SDK_PATH={}", wsl_arg(sdk_path)?));
            args.push(format!("SPEC_PATH={}", wsl_arg(spec_dir)?));
            args.extend(extra_vars.iter().cloned());
            Ok(("wsl.exe".to_string(), args))
        }
    }
}

/// Convert a Windows path such as `C:\work\sdk` to `/mnt/c/work/sdk`.
///
/// Accepts the `\\?\` verbatim prefix that `canonicalize` produces and
/// either slash style. Anything that is not a drive-letter path, such as a
/// UNC share, is rejected.
pub(crate) fn to_wsl_path(path: &str) -> Result<String, String> {
    let path = strip_verbatim_prefix(path);
    let bytes = path.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !has_drive || (bytes.len() > 2 && bytes[2] != b'\\' && bytes[2] != b'/') {
        return Err(format!(
            "{path} is not a drive-letter path and cannot be mapped into WSL"
        ));
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    let rest = path[2..].replace('\\', "/");
    let rest = rest.trim_end_matches('/');
    Ok(format!("/mnt/{drive}{rest}"))
}

/// The service ids of the `*.json` files in `spec_dir`, sorted.
///
/// The pack Makefiles use the file name without its extension as the
/// service id.
pub(crate) fn list_services(spec_dir: &Path) -> Result<Vec<String>, CliError> {
    let entries = std::fs::read_dir(spec_dir).map_err(|e| {
        usage(
            format!("Cannot read the spec directory {}: {e}", spec_dir.display()),
            "Check the --spec-dir path and its permissions",
        )
    })?;
    let mut services: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .filter_map(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .collect();
    services.sort();
    Ok(services)
}

/// Reject image versions that are not a plain tag.
fn validate_image_version(version: &str) -> Result<(), CliError> {
    let is_valid = !version.is_empty()
        && version.len() <= 128
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if is_valid {
        Ok(())
    } else {
        Err(usage(
            format!("Invalid --image-version '{version}'"),
            "Use a plain image tag such as 2026.3.0",
        ))
    }
}

/// Reject `make` targets that are not a plain target name.
///
/// The value reaches `make` as its own argument, but a leading dash would
/// still be read as an option and `=` as a variable assignment.
fn validate_target(target: &str) -> Result<(), CliError> {
    let is_valid = !target.is_empty()
        && !target.starts_with('-')
        && target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if is_valid {
        Ok(())
    } else {
        Err(usage(
            format!("Invalid --target '{target}'"),
            "Use a Makefile target name such as all or sdk_all",
        ))
    }
}

/// Variables the command sets itself and the user may not override.
const RESERVED_VARS: [&str; 3] = ["CODEGEN_IMAGE_VERSION", "SDK_PATH", "SPEC_PATH"];

/// Validate one `NAME=value` make variable passed with `--var`.
fn validate_extra_var(assignment: &str) -> Result<(), CliError> {
    let Some((name, value)) = assignment.split_once('=') else {
        return Err(usage(
            format!("Invalid --var '{assignment}': expected NAME=value"),
            "Pass a make variable such as --var VERSION=2026.3.0",
        ));
    };
    let name_is_valid = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !name_is_valid {
        return Err(usage(
            format!("Invalid --var name '{name}'"),
            "Use letters, digits and underscores, starting with a letter or underscore",
        ));
    }
    if RESERVED_VARS.contains(&name) {
        return Err(usage(
            format!("--var {name} is set by this command"),
            "Use the dedicated flag instead (--sdk-path, --spec-dir or --image-version)",
        ));
    }
    if value.contains(['\0', '\n', '\r']) {
        return Err(usage(
            format!("Invalid --var value for {name}"),
            "Values cannot contain control characters",
        ));
    }
    Ok(())
}

/// Canonicalise `path` and require that it is an existing directory.
fn existing_dir(path: &Path, flag: &str) -> Result<PathBuf, CliError> {
    let canonical = path.canonicalize().map_err(|_| {
        usage(
            format!("{flag} does not exist: {}", path.display()),
            "Check the path and try again",
        )
    })?;
    // `canonicalize` yields a `\\?\` path on Windows; keep the plain form so
    // the paths printed and handed to `wsl.exe` stay readable.
    let plain = PathBuf::from(strip_verbatim_prefix(&canonical.display().to_string()));
    if plain.is_dir() {
        Ok(plain)
    } else {
        Err(usage(
            format!("{flag} is not a directory: {}", path.display()),
            "Point the flag at a directory",
        ))
    }
}

/// Remove the Windows verbatim prefix `\\?\`, if present.
fn strip_verbatim_prefix(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

/// Convert a path to its WSL form, mapping the failure to a usage error.
fn wsl_arg(path: &Path) -> Result<String, CliError> {
    to_wsl_path(&path.display().to_string()).map_err(|message| {
        usage(
            message,
            "Use paths on a local drive; network shares are not reachable from WSL",
        )
    })
}

/// A usage error with a suggestion.
fn usage(message: String, suggestion: &str) -> CliError {
    CliError::Usage {
        message,
        metadata: Some(Box::new(ErrorMetadata::with_suggestion(suggestion))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Make a pack dir, an SDK dir and a spec dir inside the SDK dir.
    fn fixture() -> (tempfile::TempDir, CodegenRequest) {
        let root = tempfile::tempdir().unwrap();
        let pack = root.path().join("pack");
        let sdk = root.path().join("sdk");
        let spec = sdk.join("spec");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::create_dir_all(&spec).unwrap();
        std::fs::write(pack.join("Makefile"), "all:\n").unwrap();
        std::fs::write(spec.join("guild.json"), "{}").unwrap();
        std::fs::write(spec.join("Alpha.JSON"), "{}").unwrap();
        std::fs::write(spec.join("notes.txt"), "x").unwrap();
        let request = CodegenRequest {
            pack_dir: pack,
            sdk_path: sdk,
            spec_dir: spec,
            image_version: "2026.3.0".to_string(),
            targets: Vec::new(),
            extra_vars: Vec::new(),
        };
        (root, request)
    }

    #[test]
    fn test_to_wsl_path_converts_backslash_drive_path() {
        assert_eq!(to_wsl_path(r"C:\work\sdk").unwrap(), "/mnt/c/work/sdk");
    }

    #[test]
    fn test_to_wsl_path_converts_forward_slash_and_lowercases_drive() {
        assert_eq!(
            to_wsl_path("D:/Keerjaan/sdk/").unwrap(),
            "/mnt/d/Keerjaan/sdk"
        );
    }

    #[test]
    fn test_to_wsl_path_strips_verbatim_prefix() {
        assert_eq!(to_wsl_path(r"\\?\C:\a b\c").unwrap(), "/mnt/c/a b/c");
    }

    #[test]
    fn test_to_wsl_path_accepts_bare_drive_root() {
        assert_eq!(to_wsl_path(r"E:\").unwrap(), "/mnt/e");
    }

    #[test]
    fn test_to_wsl_path_rejects_unc_share() {
        assert!(to_wsl_path(r"\\server\share\sdk").is_err());
    }

    #[test]
    fn test_to_wsl_path_rejects_relative_path() {
        assert!(to_wsl_path(r"sdk\spec").is_err());
        assert!(to_wsl_path("C:sdk").is_err());
    }

    #[test]
    fn test_list_services_returns_sorted_json_stems_only() {
        let (_root, request) = fixture();
        let services = list_services(&request.spec_dir).unwrap();
        assert_eq!(services, vec!["Alpha".to_string(), "guild".to_string()]);
    }

    #[test]
    fn test_build_plan_native_defaults_to_all_target() {
        let (_root, request) = fixture();
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.program, "make");
        assert_eq!(plan.args[0], "all");
        assert!(plan
            .args
            .contains(&"CODEGEN_IMAGE_VERSION=2026.3.0".to_string()));
        assert!(plan.args.iter().any(|a| a.starts_with("SDK_PATH=")));
        assert!(plan.args.iter().any(|a| a.starts_with("SPEC_PATH=")));
        assert!(plan.warnings.is_empty());
    }

    #[test]
    fn test_build_plan_native_runs_in_the_pack_directory() {
        let (_root, request) = fixture();
        let plan = build_plan(&request, Host::Native).unwrap();
        let dir = plan.working_dir.expect("native runs in the pack dir");
        assert!(dir.join("Makefile").is_file());
    }

    #[test]
    fn test_build_plan_keeps_explicit_targets_in_order() {
        let (_root, mut request) = fixture();
        request.targets = vec!["sdk_all".to_string(), "doc_index_all".to_string()];
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(&plan.args[..2], ["sdk_all", "doc_index_all"]);
    }

    #[test]
    fn test_build_plan_rejects_missing_makefile() {
        let (_root, request) = fixture();
        std::fs::remove_file(request.pack_dir.join("Makefile")).unwrap();
        let err = build_plan(&request, Host::Native).unwrap_err();
        assert!(err.to_string().contains("No Makefile"));
    }

    #[test]
    fn test_build_plan_rejects_missing_sdk_path() {
        let (_root, mut request) = fixture();
        request.sdk_path = request.sdk_path.join("absent");
        let err = build_plan(&request, Host::Native).unwrap_err();
        assert!(err.to_string().contains("--sdk-path does not exist"));
    }

    #[test]
    fn test_build_plan_rejects_empty_spec_dir() {
        let (_root, request) = fixture();
        let empty = request.sdk_path.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let request = CodegenRequest {
            spec_dir: empty,
            ..request
        };
        let err = build_plan(&request, Host::Native).unwrap_err();
        assert!(err.to_string().contains("No .json spec files"));
    }

    #[test]
    fn test_build_plan_rejects_spec_dir_outside_mounted_paths() {
        let (_root, request) = fixture();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("svc.json"), "{}").unwrap();
        let request = CodegenRequest {
            spec_dir: other.path().to_path_buf(),
            ..request
        };
        let err = build_plan(&request, Host::Native).unwrap_err();
        assert!(err.to_string().contains("outside both"));
    }

    #[test]
    fn test_build_plan_warns_when_spec_dir_is_not_sdk_spec() {
        let (_root, request) = fixture();
        let custom = request.sdk_path.join("myspec");
        std::fs::create_dir_all(&custom).unwrap();
        std::fs::write(custom.join("svc.json"), "{}").unwrap();
        let request = CodegenRequest {
            spec_dir: custom,
            ..request
        };
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.warnings.len(), 1);
        assert!(plan.warnings[0].contains("ignore --spec-dir"));
    }

    #[test]
    fn test_build_plan_rejects_bad_image_version() {
        let (_root, mut request) = fixture();
        for bad in ["", "a b", "x;rm", "v1/../2", "a=b"] {
            request.image_version = bad.to_string();
            assert!(build_plan(&request, Host::Native).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_build_plan_rejects_option_like_or_assignment_targets() {
        let (_root, mut request) = fixture();
        for bad in ["-f", "--dry-run", "A=B", "a b", ""] {
            request.targets = vec![bad.to_string()];
            assert!(build_plan(&request, Host::Native).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_build_command_wsl_uses_wsl_exe_with_mounted_paths() {
        let (program, args) = build_command(
            Host::Wsl,
            Path::new(r"C:\packs\go"),
            Path::new(r"D:\sdk"),
            Path::new(r"D:\sdk\spec"),
            "2026.3.0",
            &["all".to_string()],
            &["VERSION=2026.3.0".to_string()],
        )
        .unwrap();
        assert_eq!(program, "wsl.exe");
        assert_eq!(
            args,
            vec![
                "--cd",
                r"C:\packs\go",
                "-e",
                "make",
                "all",
                "CODEGEN_IMAGE_VERSION=2026.3.0",
                "SDK_PATH=/mnt/d/sdk",
                "SPEC_PATH=/mnt/d/sdk/spec",
                "VERSION=2026.3.0",
            ]
        );
    }

    #[test]
    fn test_build_command_wsl_rejects_unc_sdk_path() {
        let result = build_command(
            Host::Wsl,
            Path::new(r"C:\packs\go"),
            Path::new(r"\\server\share\sdk"),
            Path::new(r"C:\spec"),
            "1",
            &["all".to_string()],
            &[],
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_build_plan_appends_extra_vars_after_the_fixed_ones() {
        let (_root, mut request) = fixture();
        request.extra_vars = vec!["VERSION=2026.3.0".to_string()];
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.args.last().unwrap(), "VERSION=2026.3.0");
    }

    #[test]
    fn test_build_plan_rejects_bad_extra_vars() {
        let (_root, mut request) = fixture();
        for bad in [
            "VERSION",
            "=1",
            "1A=2",
            "A B=1",
            "SDK_PATH=/x",
            "SPEC_PATH=/x",
            "CODEGEN_IMAGE_VERSION=1",
            "A=1\nB=2",
        ] {
            request.extra_vars = vec![bad.to_string()];
            assert!(build_plan(&request, Host::Native).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_build_plan_accepts_extra_var_with_equals_in_value() {
        let (_root, mut request) = fixture();
        request.extra_vars = vec!["FLAGS=-a=b".to_string()];
        assert!(build_plan(&request, Host::Native).is_ok());
    }

    #[test]
    fn test_command_line_joins_program_and_args() {
        let plan = CodegenPlan {
            program: "make".to_string(),
            args: vec!["all".to_string(), "X=1".to_string()],
            working_dir: None,
            services: Vec::new(),
            warnings: Vec::new(),
        };
        assert_eq!(plan.command_line(), "make all X=1");
    }
}
