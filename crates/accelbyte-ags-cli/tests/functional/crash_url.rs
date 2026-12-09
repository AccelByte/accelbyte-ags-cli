//! Functional tests for `ags crash-reporting crash-url set` and
//! `ags crash-reporting crash-url get`.
//!
//! Each test runs the built binary against a temporary Unreal project folder
//! (a folder that holds a `.uproject` file). `set` builds the URL from the
//! project's AGS SDK settings in `Config/DefaultEngine.ini` and edits that
//! file only, so no test needs a network, a mock server, or a sign-in.

use std::path::{Path, PathBuf};

use crate::common::cli_helpers::ags_isolated;

const BASE_URL: &str = "https://demo.accelbyte.io";
const NAMESPACE: &str = "mygame";
const CLIENT_ID: &str = "0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";
/// The URL `set` builds from `BASE_URL`, `NAMESPACE` and `CLIENT_ID`.
const AGS_URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d";
/// An AGS crash reporting URL for a different game client, as an earlier
/// `set` would leave it.
const OLD_AGS_URL: &str = "https://demo.accelbyte.io/adt-core/v1/public/namespaces/mygame/crashreport/1a2b3c4d5e6f4a7b8c9d0e1f2a3b4c5d";
/// A studio's own crash backend: not an AGS crash reporting URL.
const STUDIO_URL: &str = "https://crash.studio.example/submit";
/// The section of `DefaultEngine.ini` the AGS SDK reads its settings from.
const SDK_SECTION: &str = "[/Script/AccelByteUe4Sdk.AccelByteSettings]";
/// The AGS SDK settings that make `set` build `AGS_URL`.
const SDK_SETTINGS: &str = "[/Script/AccelByteUe4Sdk.AccelByteSettings]\n\
                            Namespace=mygame\n\
                            ClientId=0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d\n\
                            BaseUrl=https://demo.accelbyte.io\n";

/// Create a temporary Unreal project folder that holds a `.uproject` file.
fn unreal_project() -> tempfile::TempDir {
    let project = tempfile::TempDir::new().unwrap();
    std::fs::write(project.path().join("MyGame.uproject"), "{}\n").unwrap();
    project
}

/// Path of the project's `Config/DefaultEngine.ini`.
fn engine_ini(project: &Path) -> PathBuf {
    project.join("Config").join("DefaultEngine.ini")
}

/// Write `content` as the project's `Config/DefaultEngine.ini`.
fn write_engine_ini(project: &Path, content: &str) {
    std::fs::create_dir_all(project.join("Config")).unwrap();
    std::fs::write(engine_ini(project), content).unwrap();
}

/// An isolated `ags` command with no base URL, namespace or profile taken
/// from the shell that runs the tests.
fn ags_clean() -> assert_cmd::Command {
    let mut command = ags_isolated();
    command
        .env_remove("AGS_BASE_URL")
        .env_remove("AGS_NAMESPACE")
        .env_remove("AGS_PROFILE");
    command
}

/// The process's stdout or stderr as text.
fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The two stderr lines of a usage error: the message, then its fix.
fn usage_error(message: &str, fix: &str) -> String {
    format!("\u{2715} {message}\n\u{2192} Fix: {fix}\n")
}

/// The stderr of a `set` that wrote `url` with no earlier value.
fn written(file: &Path, url: &str) -> String {
    format!(
        "\u{2714} Set the crash URL in {}\n    URL: {url}\n",
        file.display()
    )
}

// ── set: inputs ──

#[test]
fn set_reads_inputs_from_ags_sdk_settings() {
    let project = unreal_project();
    // Spaces, quotes and a trailing slash are cleaned off, as the ADT SDK does.
    let original = format!(
        "[/Script/EngineSettings.GameMapsSettings]\nGameDefaultMap=/Game/Maps/Main\n\n\
         {SDK_SECTION}\nNamespace = {NAMESPACE}\nClientId=\"{CLIENT_ID}\"\nBaseUrl={BASE_URL}/\n"
    );
    write_engine_ini(project.path(), &original);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{original}\n[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n")
    );
    assert_eq!(text(&output.stderr), written(&file, AGS_URL));
}

#[test]
fn set_client_id_flag_overrides_sdk_settings() {
    const OTHER_CLIENT_ID: &str = "9e8d7c6b5a4f4e3d2c1b0a9f8e7d6c5b";
    let with_other_client = format!(
        "{SDK_SECTION}\nNamespace={NAMESPACE}\nClientId={OTHER_CLIENT_ID}\nBaseUrl={BASE_URL}\n"
    );
    let without_client = format!("{SDK_SECTION}\nNamespace={NAMESPACE}\nBaseUrl={BASE_URL}\n");

    // The flag wins over the setting, and stands in for a setting that is not there.
    for original in [with_other_client, without_client] {
        let project = unreal_project();
        write_engine_ini(project.path(), &original);
        let file = engine_ini(project.path());

        let output = ags_clean()
            .args(["crash-reporting", "crash-url", "set", "--project"])
            .arg(project.path())
            .args(["--client-id", CLIENT_ID])
            .output()
            .unwrap();

        assert_eq!(
            output.status.code(),
            Some(0),
            "settings {original:?}, stderr: {}",
            text(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{original}\n[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n")
        );
        assert_eq!(text(&output.stderr), written(&file, AGS_URL));
    }
}

#[test]
fn set_ignores_profile_base_url_and_namespace() {
    const OTHER_BASE_URL: &str = "https://other.accelbyte.io";
    const OTHER_NAMESPACE: &str = "othergame";
    let project = unreal_project();
    write_engine_ini(project.path(), SDK_SETTINGS);
    let file = engine_ini(project.path());
    // A profile for another environment, with no stored token.
    for (key, value) in [("base-url", OTHER_BASE_URL), ("namespace", OTHER_NAMESPACE)] {
        let config = ags_clean()
            .args(["config", "set", key, value])
            .output()
            .unwrap();
        assert_eq!(
            config.status.code(),
            Some(0),
            "config set {key}: {}",
            text(&config.stderr)
        );
    }

    let from_profile = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();
    assert_eq!(
        from_profile.status.code(),
        Some(0),
        "stderr: {}",
        text(&from_profile.stderr)
    );
    assert_eq!(text(&from_profile.stderr), written(&file, AGS_URL));

    // The environment variables for another host change nothing either: the
    // file already holds the URL, so the second run leaves it as it is.
    let from_environment = ags_clean()
        .env("AGS_BASE_URL", OTHER_BASE_URL)
        .env("AGS_NAMESPACE", OTHER_NAMESPACE)
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();
    assert_eq!(
        from_environment.status.code(),
        Some(0),
        "stderr: {}",
        text(&from_environment.stderr)
    );
    assert_eq!(
        text(&from_environment.stderr),
        format!(
            "\u{203a} The crash URL in {} is already set\n    URL: {AGS_URL}\n",
            file.display()
        )
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{SDK_SETTINGS}\n[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n")
    );
}

#[test]
fn set_refuses_namespace_flag() {
    let project = unreal_project();
    write_engine_ini(project.path(), SDK_SETTINGS);
    let file = engine_ini(project.path());

    // Global flags are read from any position: before the command and after it.
    let before = [
        "--namespace",
        "othergame",
        "crash-reporting",
        "crash-url",
        "set",
    ];
    let after = [
        "crash-reporting",
        "crash-url",
        "set",
        "--namespace",
        "othergame",
    ];
    for args in [before, after] {
        let output = ags_clean()
            .args(args)
            .arg("--project")
            .arg(project.path())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "args {args:?}");
        assert_eq!(
            text(&output.stderr),
            usage_error(
                "--namespace is not used by crash-reporting crash-url set: the namespace comes from the \
                 project's AGS SDK settings",
                "Set Namespace under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
                 Config/DefaultEngine.ini",
            ),
            "args {args:?}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), SDK_SETTINGS);
    }
}

#[test]
fn get_refuses_namespace_flag() {
    // A folder with no .uproject file: the flag is refused before the
    // project folder is checked.
    let folder = tempfile::TempDir::new().unwrap();

    // Global flags are read from any position: before the command and after it.
    let before = ["--namespace", "x", "crash-reporting", "crash-url", "get"];
    let after = ["crash-reporting", "crash-url", "get", "--namespace", "x"];
    for args in [before, after] {
        let output = ags_clean()
            .args(args)
            .arg("--project")
            .arg(folder.path())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "args {args:?}");
        assert_eq!(
            text(&output.stderr),
            usage_error(
                "--namespace is not used by crash-reporting crash-url get: it reads only the project's Config/DefaultEngine.ini",
                "Run the command without --namespace",
            ),
            "args {args:?}"
        );
        assert_eq!(text(&output.stdout), "", "args {args:?}");
    }
}

#[test]
fn set_without_sdk_settings_names_missing_keys_and_client_id_flag() {
    let project = unreal_project();
    let original = "[/Script/EngineSettings.GameMapsSettings]\nGameDefaultMap=/Game/Maps/Main\n";
    write_engine_ini(project.path(), original);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        usage_error(
            &format!(
                "Missing Namespace, ClientId, BaseUrl under \
                 [/Script/AccelByteUe4Sdk.AccelByteSettings] in {}",
                file.display()
            ),
            "Set them under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
             Config/DefaultEngine.ini, or pass --client-id",
        )
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn set_without_base_url_names_base_url() {
    let project = unreal_project();
    let original = format!("{SDK_SECTION}\nNamespace={NAMESPACE}\nClientId={CLIENT_ID}\n");
    write_engine_ini(project.path(), &original);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        usage_error(
            &format!(
                "Missing BaseUrl under [/Script/AccelByteUe4Sdk.AccelByteSettings] in {}",
                file.display()
            ),
            "Set them under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
             Config/DefaultEngine.ini",
        )
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn set_with_invalid_namespace_in_settings_names_the_settings_line() {
    let project = unreal_project();
    let original =
        format!("{SDK_SECTION}\nNamespace=my/game\nClientId={CLIENT_ID}\nBaseUrl={BASE_URL}\n");
    write_engine_ini(project.path(), &original);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        usage_error(
            "Namespace under [/Script/AccelByteUe4Sdk.AccelByteSettings] contains invalid \
             characters: 'my/game' (only letters, digits, '.', '-', and '_' are allowed)",
            "Fix the Namespace line under [/Script/AccelByteUe4Sdk.AccelByteSettings] in \
             Config/DefaultEngine.ini",
        )
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn set_with_invalid_client_id_flag_names_the_flag() {
    let project = unreal_project();
    write_engine_ini(project.path(), SDK_SETTINGS);
    let file = engine_ini(project.path());
    let original = std::fs::read_to_string(&file).unwrap();

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .args(["--client-id", "bad\"id"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    // The bad value came from the flag, so the error names the flag and has
    // no fix line pointing at the settings file.
    assert_eq!(
        text(&output.stderr),
        "\u{2715} --client-id contains invalid characters: 'bad\"id' (only letters, digits, \
         '.', '-', and '_' are allowed)\n"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn set_defaults_to_current_folder() {
    let project = unreal_project();
    write_engine_ini(project.path(), SDK_SETTINGS);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .current_dir(project.path())
        .args(["crash-reporting", "crash-url", "set"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{SDK_SETTINGS}\n[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n")
    );
    assert_eq!(text(&output.stderr), written(&file, AGS_URL));
}

#[test]
fn set_without_uproject_is_refused() {
    let folder = tempfile::TempDir::new().unwrap();
    let expected = usage_error(
        &format!(
            "No Unreal project found in '{}': it has no .uproject file",
            folder.path().display()
        ),
        "Run the command in the folder that holds the game's .uproject file, or pass that \
         folder with --project",
    );

    let named = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(folder.path())
        .output()
        .unwrap();
    assert_eq!(named.status.code(), Some(1));
    assert_eq!(text(&named.stderr), expected);

    let current = ags_clean()
        .current_dir(folder.path())
        .args(["crash-reporting", "crash-url", "set"])
        .output()
        .unwrap();
    assert_eq!(current.status.code(), Some(1));
    assert_eq!(text(&current.stderr), expected);

    assert!(!folder.path().join("Config").exists());
}

// ── set: the file ──

#[test]
fn set_keeps_crlf_and_byte_order_mark_when_adding_the_section() {
    let project = unreal_project();
    let file = engine_ini(project.path());
    // The settings section is the first line after the byte order mark.
    let original = b"\xEF\xBB\xBF[/Script/AccelByteUe4Sdk.AccelByteSettings]\r\n\
                     Namespace=mygame\r\n\
                     ClientId=0f8b2c4d6e8f4a1b9c3d5e7f9a1b3c5d\r\n\
                     BaseUrl=https://demo.accelbyte.io\r\n"
        .to_vec();
    std::fs::create_dir_all(project.path().join("Config")).unwrap();
    std::fs::write(&file, &original).unwrap();

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    // A blank line, the header and the key are appended, each ending in CRLF.
    let mut expected = original;
    expected.extend_from_slice(
        format!("\r\n[CrashReportClient]\r\nDataRouterUrl=\"{AGS_URL}\"\r\n").as_bytes(),
    );
    assert_eq!(std::fs::read(&file).unwrap(), expected);
}

#[test]
fn set_refuses_utf16_file_and_leaves_it_unchanged() {
    let project = unreal_project();
    let file = engine_ini(project.path());
    // UTF-16 little-endian text, starting with its byte order mark.
    let mut original = vec![0xFF, 0xFE];
    for unit in SDK_SETTINGS.encode_utf16() {
        original.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::create_dir_all(project.path().join("Config")).unwrap();
    std::fs::write(&file, &original).unwrap();

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .arg("--yes")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        usage_error(
            &format!(
                "'{}' is UTF-16; only UTF-8 files can be edited",
                file.display()
            ),
            "Save the file as UTF-8 and run the command again",
        )
    );
    assert_eq!(std::fs::read(&file).unwrap(), original);
}

#[test]
fn set_dry_run_writes_nothing() {
    let project = unreal_project();
    let original = format!("{SDK_SETTINGS}[CrashReportClient]\nDataRouterUrl=\"{OLD_AGS_URL}\"\n");
    write_engine_ini(project.path(), &original);
    let file = engine_ini(project.path());

    // `--dry-run` before the command name: global flags are read from any position.
    let output = ags_clean()
        .args([
            "--dry-run",
            "crash-reporting",
            "crash-url",
            "set",
            "--project",
        ])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert_eq!(
        text(&output.stderr),
        format!(
            "\u{203a} Dry run: no file will be written\n    File: {}\n    Current: {OLD_AGS_URL}\n    New: {AGS_URL}\n",
            file.display()
        )
    );
}

#[test]
fn set_replaces_other_url_with_yes() {
    let project = unreal_project();
    write_engine_ini(
        project.path(),
        &format!("{SDK_SETTINGS}[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n"),
    );
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--project"])
        .arg(project.path())
        .arg("--yes")
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{SDK_SETTINGS}[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n")
    );
    assert_eq!(
        text(&output.stderr),
        format!(
            "\u{2714} Set the crash URL in {}\n    URL: {AGS_URL}\n    Previous: {STUDIO_URL}\n",
            file.display()
        )
    );
}

#[test]
fn set_refuses_other_url_with_no_input() {
    let project = unreal_project();
    let original = format!("{SDK_SETTINGS}[CrashReportClient]\nDataRouterUrl=\"{STUDIO_URL}\"\n");
    write_engine_ini(project.path(), &original);
    let file = engine_ini(project.path());

    let output = ags_clean()
        .args([
            "--no-input",
            "crash-reporting",
            "crash-url",
            "set",
            "--project",
        ])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    // The test's stdin and stderr are pipes, so the shared confirmation gives
    // that as its reason.
    assert_eq!(
        text(&output.stderr),
        format!(
            "\u{2715} The crash URL in {} is not an AGS crash reporting URL: {STUDIO_URL}\n    \
             Reason: Attempting to run interactively, but stdin and stderr are not terminals.\n\
             \u{2192} Fix: Use --yes to confirm in non-interactive mode\n",
            file.display()
        )
    );
}

#[test]
fn set_json_reports_file_previous_url_status() {
    let project = unreal_project();
    write_engine_ini(
        project.path(),
        &format!("{SDK_SETTINGS}[CrashReportClient]\nDataRouterUrl=\"{OLD_AGS_URL}\"\n"),
    );
    let file = engine_ini(project.path()).display().to_string();

    let run = || {
        ags_clean()
            .args(["crash-reporting", "crash-url", "set", "--project"])
            .arg(project.path())
            .args(["--format", "json"])
            .output()
            .unwrap()
    };

    let first = run();
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr: {}",
        text(&first.stderr)
    );
    let first_json: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(
        first_json,
        serde_json::json!({
            "file": file,
            "previous": OLD_AGS_URL,
            "url": AGS_URL,
            "status": "written",
        })
    );

    let second = run();
    assert_eq!(
        second.status.code(),
        Some(0),
        "stderr: {}",
        text(&second.stderr)
    );
    let second_json: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(
        second_json,
        serde_json::json!({
            "file": file,
            "previous": AGS_URL,
            "url": AGS_URL,
            "status": "unchanged",
        })
    );
}

// ── get ──

#[test]
fn get_reports_ags_and_other() {
    for (url, kind) in [(AGS_URL, "ags"), (STUDIO_URL, "other")] {
        let project = unreal_project();
        write_engine_ini(
            project.path(),
            &format!("[CrashReportClient]\nDataRouterUrl=\"{url}\"\n"),
        );
        let file = engine_ini(project.path()).display().to_string();

        // `--format json` after the command name: global flags are read from any position.
        let output = ags_clean()
            .args(["crash-reporting", "crash-url", "get", "--project"])
            .arg(project.path())
            .args(["--format", "json"])
            .output()
            .unwrap();

        assert_eq!(
            output.status.code(),
            Some(0),
            "kind {kind}, stderr: {}",
            text(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "file": file, "value": url, "kind": kind }),
            "kind {kind}"
        );
    }
}

#[test]
fn get_reads_global_flag_between_crash_reporting_and_crash_url() {
    let project = unreal_project();
    write_engine_ini(
        project.path(),
        &format!("[CrashReportClient]\nDataRouterUrl=\"{AGS_URL}\"\n"),
    );
    let file = engine_ini(project.path()).display().to_string();

    // `--format json` between the two words: the router must still see
    // `crash-reporting crash-url` and not send the call to the service.
    let output = ags_clean()
        .args([
            "crash-reporting",
            "--format",
            "json",
            "crash-url",
            "get",
            "--project",
        ])
        .arg(project.path())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        json,
        serde_json::json!({ "file": file, "value": AGS_URL, "kind": "ags" })
    );
}

#[test]
fn get_without_url_says_not_set_and_exits_1() {
    let project = unreal_project();
    // The AGS SDK settings are there, but no crash URL is.
    write_engine_ini(project.path(), SDK_SETTINGS);
    let file = engine_ini(project.path());

    // Human output, run in the project folder without --project.
    let human = ags_clean()
        .current_dir(project.path())
        .args(["crash-reporting", "crash-url", "get"])
        .output()
        .unwrap();
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(text(&human.stdout), "");
    assert_eq!(
        text(&human.stderr),
        format!(
            "No crash upload URL set in this project\n    File: {}\n",
            file.display()
        )
    );

    // JSON output: the same object as before, and the same exit code.
    let json = ags_clean()
        .args(["crash-reporting", "crash-url", "get", "--project"])
        .arg(project.path())
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert_eq!(
        json.status.code(),
        Some(1),
        "stderr: {}",
        text(&json.stderr)
    );
    assert_eq!(text(&json.stderr), "");
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "file": file.display().to_string(),
            "value": null,
            "kind": "none",
        })
    );
}

// ── Listing ──
//
// `crash-reporting` is the bundled crash reporting service. The hand-written
// `crash-url` group lives beside it: the router sends
// `crash-reporting crash-url ...` to `crash-url` and every other
// `crash-reporting ...` call to the service. These tests pin that split while
// `crash-url` is not listed yet.

/// Names of the children of a describe catalogue envelope.
fn describe_child_names(json: &serde_json::Value) -> Vec<String> {
    json["data"]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn root_help_lists_crash_reporting_once_as_the_service() {
    for args in [vec!["--help"], vec!["help"], vec![]] {
        let output = ags_clean().args(&args).output().unwrap();
        let stdout = text(&output.stdout);

        assert!(
            stdout
                .lines()
                .any(|line| line.trim_start().starts_with("extend ")),
            "args {args:?}: the standalone command list must be printed: {stdout}"
        );
        let services = stdout
            .split("Services (API groups):")
            .nth(1)
            .unwrap_or_else(|| panic!("args {args:?}: no services section: {stdout}"));
        let listed = |body: &str| {
            body.lines()
                .filter(|line| line.trim_start().starts_with("crash-reporting "))
                .count()
        };
        assert_eq!(
            listed(services),
            1,
            "args {args:?}: crash-reporting must be listed once among the services: {stdout}"
        );
        assert_eq!(
            listed(&stdout),
            1,
            "args {args:?}: crash-reporting must not also be a standalone command: {stdout}"
        );
    }
}

#[test]
fn root_describe_lists_crash_reporting_once_as_the_service() {
    let output = ags_clean().arg("describe").output().unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let crash_reporting: Vec<&serde_json::Value> = json["data"]["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|child| child["name"] == "crash-reporting")
        .collect();
    assert_eq!(
        crash_reporting.len(),
        1,
        "children: {:?}",
        describe_child_names(&json)
    );
    assert_eq!(crash_reporting[0]["node_type"], "service");
    assert_eq!(
        crash_reporting[0]["path"],
        serde_json::json!(["crash-reporting"])
    );
}

#[test]
fn crash_reporting_service_help_and_describe_do_not_list_crash_url() {
    let help = ags_clean()
        .args(["crash-reporting", "--help"])
        .output()
        .unwrap();
    assert_eq!(
        help.status.code(),
        Some(0),
        "stderr: {}",
        text(&help.stderr)
    );
    let help_text = text(&help.stdout);
    assert!(
        help_text
            .lines()
            .any(|line| line.trim_start().starts_with("crashes ")),
        "`ags crash-reporting --help` must be the service's help: {help_text}"
    );
    assert!(
        !help_text
            .lines()
            .any(|line| line.trim_start().starts_with("crash-url")),
        "`ags crash-reporting --help` must not list crash-url: {help_text}"
    );

    let describe = ags_clean()
        .args(["describe", "crash-reporting"])
        .output()
        .unwrap();
    assert_eq!(
        describe.status.code(),
        Some(0),
        "stderr: {}",
        text(&describe.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(json["data"]["node_type"], "service");
    let names = describe_child_names(&json);
    assert!(
        names.iter().any(|name| name == "crashes"),
        "children: {names:?}"
    );
    assert!(
        !names.iter().any(|name| name == "crash-url"),
        "children: {names:?}"
    );
}

#[test]
fn crash_reporting_help_and_describe_still_work() {
    let group = ags_clean()
        .args(["crash-reporting", "crash-url", "--help"])
        .output()
        .unwrap();
    assert_eq!(group.status.code(), Some(0));
    let group_help = text(&group.stdout);
    for line in [
        "  set  Send an Unreal project's crash reports to AGS crash reporting",
        "  get  Show an Unreal project's crash report URL",
    ] {
        assert!(
            group_help.lines().any(|l| l == line),
            "missing {line:?} in stdout: {group_help}"
        );
    }

    let set = ags_clean()
        .args(["crash-reporting", "crash-url", "set", "--help"])
        .output()
        .unwrap();
    assert_eq!(set.status.code(), Some(0));
    let set_help = text(&set.stdout);
    assert!(
        set_help.starts_with(
            "Send an Unreal project's crash reports to AGS crash reporting.\n\n\
             Writes DataRouterUrl under [CrashReportClient] in the project's\n\
             Config/DefaultEngine.ini. The URL is built from the base URL, the\n\
             namespace and the client ID in the project's AGS SDK settings\n\
             ([/Script/AccelByteUe4Sdk.AccelByteSettings] in Config/DefaultEngine.ini);\n\
             --client-id overrides the client ID. No sign-in is needed.\n\
             Every other line of the file is kept as it is.\n\n\
             An existing AGS crash reporting URL is replaced. A URL for another\n\
             crash backend is replaced only after you confirm, or with --yes.\n\n\
             Usage:\n  crash-reporting crash-url set [OPTIONS]\n"
        ),
        "stdout: {set_help}"
    );

    let describe = ags_clean()
        .args(["describe", "crash-reporting", "crash-url"])
        .output()
        .unwrap();
    assert_eq!(describe.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(json["kind"], "catalogue");
    assert_eq!(
        json["path"],
        serde_json::json!(["crash-reporting", "crash-url"])
    );
    assert_eq!(
        json["data"]["children"],
        serde_json::json!([
            {
                "node_type": "command",
                "name": "set",
                "path": ["crash-reporting", "crash-url", "set"],
                "summary": "Send an Unreal project's crash reports to AGS crash reporting",
            },
            {
                "node_type": "command",
                "name": "get",
                "path": ["crash-reporting", "crash-url", "get"],
                "summary": "Show an Unreal project's crash report URL",
            },
        ])
    );
}

#[test]
fn refresh_specs_crash_reporting_refreshes_the_service() {
    // A temporary AGS home, so the refreshed cache never lands in the
    // user's real cache folder.
    let home = tempfile::TempDir::new().unwrap();
    let output = ags_clean()
        .env("AGS_HOME", home.path())
        .args(["refresh-specs", "crash-reporting"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        text(&output.stderr)
    );
    let stderr = text(&output.stderr);
    assert!(
        stderr.starts_with("\u{2714} Refreshed crashreporting in "),
        "stderr: {stderr}"
    );
    assert!(
        home.path()
            .join("cache")
            .join("crashreporting.json")
            .exists(),
        "the service's cache file was not written"
    );
}
