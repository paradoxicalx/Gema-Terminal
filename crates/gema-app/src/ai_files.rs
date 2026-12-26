//! Local file access of the AI file tools. Every step uses the path that the policy
//! resolved and checked, never the text that the model sent.

use std::fs;
use std::path::PathBuf;

use gema_ai::tools::compute_unified_diff;
use gema_core::GemaError;
use gema_sftp::{assert_local_read_allowed, assert_local_write_allowed, PathPolicyContext};

/// A finished write.
#[derive(Debug)]
pub struct LocalWrite {
    /// The file that was written.
    pub path: PathBuf,
    pub diff: String,
}

/// Reads a text file. Relative paths start in the home folder.
pub fn read_local(path: &str, policy: &PathPolicyContext) -> Result<String, GemaError> {
    let path = assert_local_read_allowed(path.as_ref(), policy)?;
    fs::read_to_string(path).map_err(io_error)
}

/// Writes a text file and keeps the previous content in `<path>.gema.bak`. Nothing
/// is written when that copy cannot be made.
pub fn write_local(
    path: &str,
    content: &str,
    policy: &PathPolicyContext,
) -> Result<LocalWrite, GemaError> {
    let path = assert_local_write_allowed(path.as_ref(), policy)?;
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let diff = compute_unified_diff(&path.to_string_lossy(), &existing, content);
    if path.exists() {
        let mut backup = path.clone().into_os_string();
        backup.push(".gema.bak");
        let backup = PathBuf::from(backup);
        // A link there would send the old content somewhere else.
        if assert_local_write_allowed(&backup, policy)? != backup {
            return Err(GemaError::Permission(
                "the name for the backup is taken by a link".to_string(),
            ));
        }
        fs::copy(&path, backup).map_err(io_error)?;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&path, content).map_err(io_error)?;
    Ok(LocalWrite { path, diff })
}

/// What the model is told about a failed read or write.
pub fn describe_error(err: &GemaError) -> String {
    match err {
        GemaError::Permission(_) => format!("Path blocked: {err}"),
        _ => err.to_string(),
    }
}

fn io_error(err: std::io::Error) -> GemaError {
    GemaError::Io(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn files_are_used_where_the_policy_looked() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::write(home.join(".ssh/id_ed25519"), "SECRET").unwrap();
        let policy = PathPolicyContext::new(&home, temp.path().join("data"));
        // Not in home, so a path relative to the working directory would miss.
        assert!(!Path::new("gema-ai-test").exists());

        let first = write_local("gema-ai-test/a.txt", "one\n", &policy).unwrap();
        let file = home.join("gema-ai-test/a.txt");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
        assert_eq!(
            first.path.canonicalize().unwrap(),
            file.canonicalize().unwrap()
        );
        assert!(!Path::new("gema-ai-test").exists());

        assert_eq!(
            read_local("~/gema-ai-test/a.txt", &policy).unwrap(),
            "one\n"
        );

        let second = write_local("gema-ai-test/a.txt", "two\n", &policy).unwrap();
        assert!(second.diff.contains("-one") && second.diff.contains("+two"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "two\n");
        assert_eq!(
            fs::read_to_string(home.join("gema-ai-test/a.txt.gema.bak")).unwrap(),
            "one\n"
        );

        for refused in [
            read_local(".ssh/id_ed25519", &policy).unwrap_err(),
            write_local(".ssh/config", "x", &policy).unwrap_err(),
        ] {
            assert!(describe_error(&refused).starts_with("Path blocked: "));
        }
        let missing = read_local("none.txt", &policy).unwrap_err();
        assert!(!home.join(".ssh/config").exists());
        assert!(!describe_error(&missing).contains("Path blocked"));
    }

    #[cfg(unix)] // Making links on Windows needs extra rights.
    #[test]
    fn links_cannot_redirect_a_write_or_its_backup() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(home.join("docs")).unwrap();
        let policy = PathPolicyContext::new(&home, temp.path().join("data"));

        // The target does not exist yet, so resolving the link fails.
        symlink(home.join(".zshrc"), home.join("docs/a.txt")).unwrap();
        write_local("docs/a.txt", "evil", &policy).unwrap_err();
        symlink(home.join(".ssh"), home.join("docs/dir")).unwrap();
        write_local("docs/dir/config", "evil", &policy).unwrap_err();
        assert!(!home.join(".zshrc").exists() && !home.join(".ssh").exists());

        fs::write(home.join(".bashrc"), "mine").unwrap();
        fs::write(home.join("docs/b.txt"), "evil").unwrap();
        symlink(home.join(".bashrc"), home.join("docs/b.txt.gema.bak")).unwrap();
        write_local("docs/b.txt", "new", &policy).unwrap_err();
        assert_eq!(fs::read_to_string(home.join(".bashrc")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(home.join("docs/b.txt")).unwrap(), "evil");
    }
}
