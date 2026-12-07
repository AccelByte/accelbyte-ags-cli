//! Functional tests for `ags extend codegen`.
//!
//! The offline tests use `--dry-run` or fail before `make` is spawned, so
//! they need neither `make`, docker nor WSL. The test that runs a real
//! `make` is marked `#[ignore]` following the convention used by sibling
//! functional test modules.

use crate::common::cli_helpers::ags_isolated;
use predicates::prelude::*;
use std::path::Path;

/// Create a pack directory, an SDK directory and a spec directory with one
/// service, all inside `root`. Returns `(pack, sdk)`.
fn fixture(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let pack = root.join("pack");
    let sdk = root.join("sdk");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::create_dir_all(sdk.join("spec")).unwrap();
    std::fs::write(
        pack.join("Makefile"),
        "all:\n\t@echo ran $(CODEGEN_IMAGE_VERSION)\n",
    )
    .unwrap();
    std::fs::write(sdk.join("spec").join("guild.json"), "{}").unwrap();
    (pack, sdk)
}

// ── Dry run ──

/// `--dry-run` previews the plan, lists the services, and writes nothing.
#[test]
fn test_dry_run_lists_services_and_command() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
            "--var",
            "VERSION=9",
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("Dry run"))
        .stderr(predicate::str::contains("guild"))
        .stderr(predicate::str::contains("CODEGEN_IMAGE_VERSION=2026.3.0"))
        .stderr(predicate::str::contains("VERSION=9"));
}

// ── Argument and input validation ──

/// With `--var CODEGEN_PATH=...` the image version is optional and is not
/// passed to make.
#[test]
fn test_codegen_path_makes_image_version_optional() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--var",
            "CODEGEN_PATH=python3 -m x",
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("CODEGEN_PATH=python3 -m x"))
        .stderr(predicate::str::contains("CODEGEN_IMAGE_VERSION").not());
}

/// `--spec`/`--out` previews the staging and writes nothing on a dry run.
#[test]
fn test_spec_flow_dry_run_stages_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, _sdk) = fixture(tmp.path());
    let spec = tmp.path().join("g.json");
    std::fs::write(
        &spec,
        r#"{"paths":{"/a":{"post":{"x-operationId":"guild/public/guild/create/v1"}}}}"#,
    )
    .unwrap();
    let out = tmp.path().join("out");

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--spec",
            spec.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("Stage spec"))
        .stderr(predicate::str::contains("SERVICE=guild"));
    assert!(!out.exists(), "dry run must not create the output dir");
}

/// `--spec` and `--spec-dir` cannot be combined.
#[test]
fn test_spec_conflicts_with_spec_dir() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());
    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--spec",
            "x.json",
            "--spec-dir",
            "y",
            "--image-version",
            "2026.3.0",
        ])
        .assert()
        .failure();
}

/// Without `--image-version` and without `CODEGEN_PATH` the command fails
/// and names the flag.
#[test]
fn test_missing_image_version_is_a_usage_error() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    ags_isolated()
        .args([
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--image-version"));
}

/// A pack directory without a Makefile is rejected with the reason.
#[test]
fn test_pack_without_makefile_is_rejected() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());
    std::fs::remove_file(pack.join("Makefile")).unwrap();

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No Makefile"));
}

/// A spec directory outside the SDK path and the pack directory is rejected,
/// because the codegen container would not be able to read it.
#[test]
fn test_spec_dir_outside_mounted_paths_is_rejected() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());
    let other = tempfile::TempDir::new().unwrap();
    std::fs::write(other.path().join("svc.json"), "{}").unwrap();

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--spec-dir",
            other.path().to_str().unwrap(),
            "--image-version",
            "2026.3.0",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("outside both"));
}

/// A make variable that the command sets itself cannot be overridden.
#[test]
fn test_reserved_var_is_rejected() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    ags_isolated()
        .args([
            "--dry-run",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
            "--var",
            "SDK_PATH=/elsewhere",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("SDK_PATH"));
}

// ── Confirmation gate ──

/// A real run without `--yes` cannot prompt when input is not a terminal,
/// so it is refused before `make` starts.
#[test]
fn test_no_yes_without_terminal_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    ags_isolated()
        .args([
            "--no-input",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("requires confirmation"));
}

// ── Real make (requires make on PATH) ──

/// With `--yes` the pack Makefile runs and the JSON envelope is printed.
/// Requires `make` on PATH; on Windows it also requires WSL.
#[test]
#[ignore]
fn test_json_envelope_has_expected_keys() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (pack, sdk) = fixture(tmp.path());

    let assert = ags_isolated()
        .args([
            "--format",
            "json",
            "extend",
            "codegen",
            "--pack-dir",
            pack.to_str().unwrap(),
            "--sdk-path",
            sdk.to_str().unwrap(),
            "--image-version",
            "2026.3.0",
            "--yes",
        ])
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not valid JSON ({e}):\n{stdout}"));

    for key in [
        "pack_dir",
        "sdk_path",
        "spec_dir",
        "image_version",
        "targets",
        "services",
        "command",
    ] {
        assert!(json.get(key).is_some(), "missing key {key}");
    }
    assert_eq!(json["services"][0], "guild");
}
