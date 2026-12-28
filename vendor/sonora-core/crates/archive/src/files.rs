//! Writing files a person may also edit by hand.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result};

/// Replaces the file at `path` in one step, so a crash leaves the old one whole. A symlink keeps
/// pointing where it did, and a read-only file is left alone.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(path).context("cannot resolve settings symlink")?
        }
        Ok(_) => path.to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error).context("cannot inspect settings file"),
    };
    let parent = path.parent().context("cannot find settings directory")?;
    match fs::metadata(&path) {
        Ok(metadata) => anyhow::ensure!(
            !metadata.permissions().readonly(),
            "cannot write read-only settings file"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("cannot read settings permissions"),
    }
    let mut temporary = tempfile::Builder::new()
        .prefix(".settings-")
        .tempfile_in(parent)
        .context("cannot create temporary settings file")?;
    temporary
        .write_all(bytes)
        .context("cannot write temporary settings file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .context("cannot restrict settings permissions")?;
    }
    temporary
        .as_file()
        .sync_all()
        .context("cannot sync temporary settings file")?;
    temporary
        .persist(&path)
        .map_err(|error| error.error)
        .context("cannot replace settings file")?;
    #[cfg(unix)]
    if let Err(error) = fs::File::open(parent).and_then(|folder| folder.sync_all()) {
        log::debug!("settings: cannot sync {}: {error}", parent.display());
    }
    Ok(())
}
