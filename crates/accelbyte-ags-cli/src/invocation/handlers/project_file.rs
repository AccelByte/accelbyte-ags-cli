//! Shared write path for files the CLI edits in a user's project folder.
//!
//! `ags extend app-ui setup-env` writes `.env.local` and
//! `ags crash-reporting crash-url set` writes `Config/DefaultEngine.ini`
//! through this one temporary-file write, so both commands replace a file the
//! same way.

use std::path::Path;

use crate::errors::CliError;

/// Unix permissions for a file the CLI creates (readable by build tools).
#[cfg(unix)]
const NEW_FILE_MODE: u32 = 0o644;

/// Write `content` to `target` atomically: write a temporary file in the same
/// folder, then rename it into place. A reader never sees a half-written file,
/// and on failure the temporary file is removed.
///
/// On Unix an existing file keeps its permissions and a new file gets 0644.
pub(crate) fn atomic_write_env_file(target: &Path, content: &str) -> Result<(), CliError> {
    use std::io::Write;

    let dir = target.parent().ok_or_else(|| {
        CliError::Internal(anyhow::anyhow!(
            "cannot determine parent directory of '{}'",
            target.display()
        ))
    })?;

    #[cfg(unix)]
    let permissions = permissions_for(target)?;

    let mut tmp = tempfile::Builder::new()
        .prefix(".ags-tmp-")
        .tempfile_in(dir)
        .map_err(|e| {
            CliError::Internal(anyhow::anyhow!(
                "failed to create temporary file in '{}': {e}",
                dir.display()
            ))
        })?;

    tmp.write_all(content.as_bytes())
        .map_err(|e| CliError::Internal(anyhow::anyhow!("failed to write temporary file: {e}")))?;

    tmp.as_file()
        .sync_all()
        .map_err(|e| CliError::Internal(anyhow::anyhow!("failed to sync temporary file: {e}")))?;

    #[cfg(unix)]
    tmp.as_file().set_permissions(permissions).map_err(|e| {
        CliError::Internal(anyhow::anyhow!(
            "failed to set permissions on temporary file: {e}"
        ))
    })?;

    tmp.persist(target).map_err(|e| {
        // persist() consumes the NamedTempFile; on failure the temp file
        // is automatically cleaned up by the PersistError's Drop impl.
        CliError::Internal(anyhow::anyhow!(
            "failed to rename temporary file to '{}': {}",
            target.display(),
            e.error
        ))
    })?;

    Ok(())
}

/// The permissions the written file ends with: the existing file's, or
/// [`NEW_FILE_MODE`] when the file does not exist yet.
#[cfg(unix)]
fn permissions_for(target: &Path) -> Result<std::fs::Permissions, CliError> {
    use std::os::unix::fs::PermissionsExt;

    match std::fs::metadata(target) {
        Ok(metadata) => Ok(metadata.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(std::fs::Permissions::from_mode(NEW_FILE_MODE))
        }
        Err(e) => Err(CliError::Internal(anyhow::anyhow!(
            "failed to read the permissions of '{}': {e}",
            target.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_write_replaces_content_byte_for_byte() {
        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("DefaultEngine.ini");
        std::fs::write(&target, "old\r\n").unwrap();

        atomic_write_env_file(&target, "\u{feff}[A]\r\nB=1\r\n").unwrap();

        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"\xEF\xBB\xBF[A]\r\nB=1\r\n".to_vec()
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_atomic_write_keeps_existing_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("DefaultEngine.ini");
        std::fs::write(&target, "old\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();

        atomic_write_env_file(&target, "new\n").unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "existing permissions must be kept, got {mode:o}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_atomic_write_gives_new_file_0644() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("DefaultEngine.ini");

        atomic_write_env_file(&target, "new\n").unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "a new file must be 0644, got {mode:o}");
    }
}
