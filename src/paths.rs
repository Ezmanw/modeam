use anyhow::{Context, Result, bail};
use std::path::{Component, Path, PathBuf};

/// Where everything lives. Always inside the user's home, never system-wide.
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `$MODEAM_HOME`, else `$XDG_DATA_HOME/modeam`, else `~/.local/share/modeam`.
    pub fn from_env() -> Result<Self> {
        let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        if let Some(p) = var("MODEAM_HOME") {
            return Ok(Self::new(std::path::absolute(p)?));
        }
        // The XDG spec says relative values must be ignored.
        let data = match var("XDG_DATA_HOME").filter(|p| p.is_absolute()) {
            Some(p) => p,
            None => var("HOME").context("HOME is not set")?.join(".local/share"),
        };
        Ok(Self::new(data.join("modeam")))
    }

    pub fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }
    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }
    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
    pub fn java(&self) -> PathBuf {
        self.root.join("java")
    }
    pub fn packs(&self) -> PathBuf {
        self.root.join("packs")
    }
}

/// Joins a path that came from downloaded metadata, refusing anything that could leave `base`.
pub fn safe_join(base: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if rel.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("unsafe path in downloaded metadata: {rel:?}");
    }
    Ok(base.join(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_blocks_escapes() {
        let b = Path::new("/base");
        assert_eq!(safe_join(b, "a/b.jar").unwrap(), Path::new("/base/a/b.jar"));
        for bad in ["../x", "a/../../x", "/etc/passwd", ""] {
            assert!(safe_join(b, bad).is_err(), "{bad}");
        }
    }
}
