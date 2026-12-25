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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_belongs_to_its_repository() {
        let name_of = |path: &Path| name(path);
        let root = std::env::temp_dir().join(format!("heavy-project-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (main, tree) = (root.join("some-project"), root.join("elsewhere/tree"));
        fs::create_dir_all(main.join(".git/worktrees/tree")).unwrap();
        fs::create_dir_all(main.join("deep/er")).unwrap();
        fs::create_dir_all(tree.join("src")).unwrap();
        let target = main.join(".git/worktrees/tree");
        fs::write(tree.join(".git"), format!("gitdir: {}\n", target.display())).unwrap();
        assert_eq!(
            name_of(&main.join("deep/er")).as_deref(),
            Some("some-project")
        );
        assert_eq!(name_of(&tree.join("src")).as_deref(), Some("some-project"));
        fs::write(tree.join(".git"), "nonsense").unwrap();
        assert_eq!(name_of(&tree), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
