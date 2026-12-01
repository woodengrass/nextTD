use std::{
    env, io,
    path::{Path, PathBuf},
};

/// Make a path absolute without losing the shell's spelling of the current directory.
pub fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() || path.as_os_str().is_empty() {
        return std::path::absolute(path);
    }
    let cwd = env::current_dir()?;
    let pwd = env::var_os("PWD").map(PathBuf::from).filter(|pwd| {
        pwd.is_absolute() && pwd.canonicalize().is_ok_and(|resolved| resolved == cwd)
    });
    std::path::absolute(pwd.unwrap_or(cwd).join(path))
}
