use anyhow::{Result, anyhow};
use std::{
    env,
    path::{Path, PathBuf},
};

#[must_use]
pub fn cargo_home() -> Option<PathBuf> {
    if let Ok(cargo_home) = env::var(crate::env::CARGO_HOME) {
        Some(PathBuf::from(cargo_home))
    } else {
        env::home_dir().map(|path| path.join(".cargo"))
    }
}

/// Expands a leading `~` path component to the current user's home directory.
pub fn expand_leading_tilde(path: &Path) -> Result<PathBuf> {
    if let Ok(rest) = path.strip_prefix("~") {
        let home = env::home_dir().ok_or_else(|| anyhow!("Could not find HOME directory"))?;
        Ok(home.join(rest))
    } else {
        Ok(path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_only_leading_tilde_component() {
        let home = env::home_dir().unwrap();
        assert_eq!(home, expand_leading_tilde(Path::new("~")).unwrap());
        assert_eq!(
            home.join("dylint"),
            expand_leading_tilde(Path::new("~/dylint")).unwrap()
        );
        #[cfg(windows)]
        assert_eq!(
            home.join("dylint"),
            expand_leading_tilde(Path::new(r"~\dylint")).unwrap()
        );
        assert_eq!(
            Path::new("~other/dylint"),
            expand_leading_tilde(Path::new("~other/dylint")).unwrap()
        );
        assert_eq!(
            Path::new("dir/~/dylint"),
            expand_leading_tilde(Path::new("dir/~/dylint")).unwrap()
        );
    }
}
