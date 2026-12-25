//! The project that a folder belongs to: the name of the Git repository around it.

use std::fs;
use std::path::Path;

/// Also from a worktree, whose `.git` is a small file that names the repository.
pub fn name(folder: &Path) -> Option<String> {
    let root = folder.ancestors().find(|root| root.join(".git").exists())?;
    let git = root.join(".git");
    let repository = if git.is_dir() {
        root.to_owned()
    } else {
        let source = fs::read_to_string(git).ok()?;
        let target = root.join(source.strip_prefix("gitdir:")?.trim());
        let is_git = |part: &&Path| part.file_name().is_some_and(|name| name == ".git");
        match target.ancestors().find(is_git).and_then(Path::parent) {
            Some(repository) => repository.to_owned(),
            None => root.to_owned(),
        }
    };
    Some(repository.file_name()?.to_string_lossy().into_owned())
}
