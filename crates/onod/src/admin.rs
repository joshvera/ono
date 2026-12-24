//! Files that only an administrator can write. An agent can run `ono` too, so whatever
//! has to be the person's own decision is in one of these (RFD 0001, section 6).
use serde::de::DeserializeOwned;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// Where such a file is, and whose it has to be.
#[derive(Debug, Clone)]
pub struct AdminFile {
    file: PathBuf,
    owner: u32,
}

impl AdminFile {
    /// One file for each user, that only root can write. No option or variable of
    /// `ono` or onod changes this, or an agent could use it.
    pub fn of_this_machine(suffix: &str) -> Self {
        // SAFETY: geteuid has no preconditions.
        let user = unsafe { libc::geteuid() };
        Self::at(format!("/etc/ono-sendai/{user}{suffix}.json").into(), 0)
    }

    pub fn at(file: PathBuf, owner: u32) -> Self {
        Self { file, owner }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// `PermissionDenied` if anyone else could have written it.
    pub fn read<T: DeserializeOwned>(&self) -> io::Result<T> {
        let foreign = || {
            let message = "not only an administrator can write to it or its directory";
            io::Error::new(io::ErrorKind::PermissionDenied, message)
        };
        // Whoever can write to the directory can put another file there.
        let directory = self.file.parent().ok_or(io::ErrorKind::NotFound)?;
        let found = fs::symlink_metadata(directory)?;
        if !found.is_dir() || found.uid() != self.owner || found.mode() & 0o022 != 0 {
            return Err(foreign());
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.file)?;
        let found = file.metadata()?;
        if !found.is_file() || found.uid() != self.owner || found.mode() & 0o022 != 0 {
            return Err(foreign());
        }
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(serde_json::from_str(&text)?)
    }
}
