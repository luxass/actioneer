//! Replace workflow files and cached GitHub responses without sharing a temporary file.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The temporary file lives beside its destination so the rename stays on one filesystem.
pub(crate) fn write_atomic(
    path: &Path,
    contents: &[u8],
    permissions: Option<Permissions>,
) -> io::Result<()> {
    let (tmp, mut file) = create_sibling(path)?;
    let result = file.write_all(contents).and_then(|()| {
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        Ok(())
    });
    drop(file);
    let result = result.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn create_sibling(path: &Path) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);

    let pid = std::process::id();
    for attempt in 0..100 {
        let tmp = path.with_file_name(format!(".actioneer-{pid}-{attempt}.tmp"));
        match options.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_rename_removes_only_the_file_we_created() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("index.json");
        fs::create_dir(&destination).unwrap();
        let existing = root
            .path()
            .join(format!(".actioneer-{}-0.tmp", std::process::id()));
        fs::write(&existing, "unrelated").unwrap();
        assert!(write_atomic(&destination, b"new", None).is_err());
        assert!(destination.is_dir());
        assert_eq!(fs::read_to_string(existing).unwrap(), "unrelated");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
