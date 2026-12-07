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
    /// Directory with one OpenAPI 2.0 JSON file per service. Ignored when
    /// `spec_file` is set (the spec is staged into `<sdk_path>/spec`).
    pub spec_dir: PathBuf,
    /// A single spec file to stage into `<sdk_path>/spec/<service>.json`
    /// before generation; `sdk_path` is created when missing.
    pub spec_file: Option<PathBuf>,
    /// Service name for `spec_file`; derived from the spec's
    /// `x-operationId` when absent.
    pub service: Option<String>,
    /// Version tag of the `accelbyte/extend-codegen-cli` image. May be
    /// absent when the pack gets a local `CODEGEN_PATH` through `--var`.
    pub image_version: Option<String>,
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
    /// Spec copy to perform after confirmation and before `make` runs.
    pub staged_spec: Option<StagedSpec>,
    /// Non-blocking findings the user should see before the run.
    pub warnings: Vec<String>,
}

/// A spec file copied into the SDK checkout before generation.
#[derive(Debug, Clone)]
pub(crate) struct StagedSpec {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Copy the staged spec into place, creating the SDK directories.
pub(crate) fn stage_spec(staged: &StagedSpec) -> Result<(), CliError> {
    if staged.from == staged.to {
        return Ok(());
    }
    let fail = |e: std::io::Error| {
        usage(
            format!("Cannot stage the spec at {}: {e}", staged.to.display()),
            "Check that the --out path is writable",
        )
    };
    if let Some(parent) = staged.to.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    std::fs::copy(&staged.from, &staged.to).map_err(fail)?;
    Ok(())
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
    match request.image_version.as_deref() {
        Some(version) => validate_image_version(version)?,
        None => {
            if !request
                .extra_vars
                .iter()
                .any(|a| a.starts_with("CODEGEN_PATH="))
            {
                return Err(usage(
                    "--image-version is required unless --var CODEGEN_PATH=<command> is given"
                        .to_string(),
                    "Pass --image-version 2026.3.0 for the docker image, or --var CODEGEN_PATH=... for a local codegen",
                ));
            }
        }
    }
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

    let mut warnings = Vec::new();
    let mut extra_vars = request.extra_vars.clone();
    let (sdk_path, spec_dir, services, staged_spec) = if let Some(file) = &request.spec_file {
        let from = existing_file(file, "--spec")?;
        let service = match &request.service {
            Some(name) => {
                validate_service(name)?;
                name.clone()
            }
            None => derive_service(&from)?,
        };
        let sdk_path = sdk_path_for_staging(&request.sdk_path)?;
        let spec_dir = sdk_path.join("spec");
        let to = spec_dir.join(format!("{service}.json"));
        if let Ok(others) = list_services(&spec_dir) {
            if others.iter().any(|s| *s != service) {
                warnings.push(format!(
                    "{} holds other specs; packs that regenerate every spec in it will \
                     generate those services too",
                    spec_dir.display()
                ));
            }
        }
        if !extra_vars.iter().any(|a| a.starts_with("SERVICE=")) {
            extra_vars.push(format!("SERVICE={service}"));
        }
        (
            sdk_path,
            spec_dir,
            vec![service],
            Some(StagedSpec { from, to }),
        )
    } else {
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
        if spec_dir != sdk_path.join("spec") {
            warnings.push(format!(
                "Some pack Makefiles read specs from {}/spec and ignore --spec-dir; \
                 copy the spec files there if generation reports a missing file",
                sdk_path.display()
            ));
        }
        (sdk_path, spec_dir, services, None)
    };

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
        request.image_version.as_deref(),
        &targets,
        &extra_vars,
    )?;

    let working_dir = (host == Host::Native).then(|| pack_dir.clone());
    Ok(CodegenPlan {
        program,
        args,
        working_dir,
        services,
        staged_spec,
        warnings,
    })
}

/// Require an existing regular file; return its plain canonical path.
fn existing_file(path: &Path, flag: &str) -> Result<PathBuf, CliError> {
    let canonical = path.canonicalize().map_err(|_| {
        usage(
            format!("{flag} does not exist: {}", path.display()),
            "Check the path and try again",
        )
    })?;
    let plain = PathBuf::from(strip_verbatim_prefix(&canonical.display().to_string()));
    if plain.is_file() {
        Ok(plain)
    } else {
        Err(usage(
            format!("{flag} is not a file: {}", path.display()),
            "Point the flag at an OpenAPI 2.0 JSON file",
        ))
    }
}

/// The SDK path for the spec-staging flow: the directory when it exists,
/// otherwise its absolute form (it is created before `make` runs).
fn sdk_path_for_staging(path: &Path) -> Result<PathBuf, CliError> {
    if path.exists() {
        return existing_dir(path, "--out");
    }
    let absolute = std::path::absolute(path).map_err(|e| {
        usage(
            format!("Cannot resolve --out {}: {e}", path.display()),
            "Pass an absolute or valid relative path",
        )
    })?;
    Ok(PathBuf::from(strip_verbatim_prefix(
        &absolute.display().to_string(),
    )))
}

/// A service name safe to use as a file stem and make value.
fn validate_service(name: &str) -> Result<(), CliError> {
    let is_valid = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if is_valid {
        Ok(())
    } else {
        Err(usage(
            format!("Invalid --service '{name}'"),
            "Use letters, digits, hyphens and underscores, such as guild",
        ))
    }
}

/// Derive the service name the way the SDK v2 wrappers do: the first
/// segment of the first public `x-operationId` (at least 5 segments, none
/// of the first two `internal`), falling back to the file stem.
fn derive_service(spec_file: &Path) -> Result<String, CliError> {
    let text = std::fs::read_to_string(spec_file).map_err(|e| {
        usage(
            format!("Cannot read --spec {}: {e}", spec_file.display()),
            "Check the file and its permissions",
        )
    })?;
    let spec: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        usage(
            format!("--spec {} is not valid JSON: {e}", spec_file.display()),
            "Pass an OpenAPI 2.0 JSON file",
        )
    })?;
    let from_operations = spec
        .get("paths")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|paths| paths.values())
        .filter_map(serde_json::Value::as_object)
        .flat_map(|item| item.values())
        .filter_map(|op| op.get("x-operationId").and_then(serde_json::Value::as_str))
        .find_map(|id| {
            let parts: Vec<&str> = id.split('/').collect();
            (parts.len() >= 5 && parts[1] != "internal" && parts[2] != "internal")
                .then(|| parts[0].to_string())
        });
    let name = from_operations.unwrap_or_else(|| {
        spec_file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let name = if name == "gametelemetry" {
        "game-telemetry".to_string()
    } else {
        name
    };
    validate_service(&name).map_err(|_| {
        usage(
            format!(
                "Cannot derive a valid service name from {}",
                spec_file.display()
            ),
            "Pass --service <name>",
        )
    })?;
    Ok(name)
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
    image_version: Option<&str>,
    targets: &[String],
    extra_vars: &[String],
) -> Result<(String, Vec<String>), CliError> {
    match host {
        Host::Native => {
            let mut args: Vec<String> = targets.to_vec();
            if let Some(version) = image_version {
                args.push(format!("CODEGEN_IMAGE_VERSION={version}"));
            }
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
            if let Some(version) = image_version {
                args.push(format!("CODEGEN_IMAGE_VERSION={version}"));
            }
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
            spec_file: None,
            service: None,
            image_version: Some("2026.3.0".to_string()),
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
            request.image_version = Some(bad.to_string());
            assert!(build_plan(&request, Host::Native).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_build_plan_without_image_version_needs_codegen_path() {
        let (_root, mut request) = fixture();
        request.image_version = None;
        let err = build_plan(&request, Host::Native).unwrap_err();
        assert!(err.to_string().contains("--image-version is required"));
    }

    #[test]
    fn test_build_plan_codegen_path_replaces_image_version() {
        let (_root, mut request) = fixture();
        request.image_version = None;
        request.extra_vars = vec!["CODEGEN_PATH=python3 -m x".to_string()];
        let plan = build_plan(&request, Host::Native).unwrap();
        assert!(!plan
            .args
            .iter()
            .any(|a| a.starts_with("CODEGEN_IMAGE_VERSION")));
        assert!(plan.args.contains(&"CODEGEN_PATH=python3 -m x".to_string()));
    }

    /// Request for the spec-staging flow into a not-yet-existing SDK dir.
    fn staging_request(spec_body: &str) -> (tempfile::TempDir, CodegenRequest) {
        let (root, mut request) = fixture();
        let spec = root.path().join("guildServiceXid.json");
        std::fs::write(&spec, spec_body).unwrap();
        request.spec_file = Some(spec);
        request.sdk_path = root.path().join("out");
        request.spec_dir = request.sdk_path.join("spec");
        (root, request)
    }

    const GUILD_SPEC: &str = r#"{"paths":{"/a":{"get":{"x-operationId":"guild/internal/x/y/z"},
        "post":{"x-operationId":"guild/public/guild/createOrUpdate/v1"}}}}"#;

    #[test]
    fn test_build_plan_spec_flow_derives_service_and_stages() {
        let (_root, request) = staging_request(GUILD_SPEC);
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.services, vec!["guild".to_string()]);
        let staged = plan.staged_spec.expect("staged");
        assert!(
            staged.to.ends_with("out/spec/guild.json")
                || staged.to.ends_with(r"out\spec\guild.json")
        );
        assert!(plan.args.contains(&"SERVICE=guild".to_string()));
        assert!(!request.sdk_path.exists(), "planning must not write");
    }

    #[test]
    fn test_build_plan_spec_flow_explicit_service_wins() {
        let (_root, mut request) = staging_request(GUILD_SPEC);
        request.service = Some("custom".to_string());
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.services, vec!["custom".to_string()]);
        assert!(plan.args.contains(&"SERVICE=custom".to_string()));
    }

    #[test]
    fn test_build_plan_spec_flow_falls_back_to_file_stem() {
        let (_root, request) = staging_request("{}");
        let plan = build_plan(&request, Host::Native).unwrap();
        assert_eq!(plan.services, vec!["guildServiceXid".to_string()]);
    }

    #[test]
    fn test_build_plan_spec_flow_rejects_invalid_json_and_bad_service() {
        let (_root, request) = staging_request("not json");
        assert!(build_plan(&request, Host::Native).is_err());
        let (_root, mut request) = staging_request("{}");
        request.service = Some("a b".to_string());
        assert!(build_plan(&request, Host::Native).is_err());
    }

    #[test]
    fn test_stage_spec_copies_and_creates_directories() {
        let (_root, request) = staging_request(GUILD_SPEC);
        let plan = build_plan(&request, Host::Native).unwrap();
        let staged = plan.staged_spec.unwrap();
        stage_spec(&staged).unwrap();
        assert_eq!(std::fs::read_to_string(&staged.to).unwrap(), GUILD_SPEC);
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
            Some("2026.3.0"),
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
            Some("1"),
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
            staged_spec: None,
            warnings: Vec::new(),
        };
        assert_eq!(plan.command_line(), "make all X=1");
    }
}
