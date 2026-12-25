use crate::download::write_atomic;
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Loader {
    Vanilla,
    Fabric { version: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: Loader,
    /// None means pick a safe amount for this device.
    #[serde(default)]
    pub memory_mb: Option<u32>,
    #[serde(default)]
    pub scenery: Scenery,
    /// The block this pack's island and Cube are made of.
    #[serde(default = "default_block")]
    pub block: String,
    /// Texture packs for this pack's looks in Modeam, highest priority first.
    #[serde(default)]
    pub texture_packs: Vec<PathBuf>,
    /// Seconds since 1970.
    #[serde(default)]
    pub last_played: Option<u64>,
}

fn default_block() -> String {
    "grass_block".into()
}

/// The setting of a pack's island.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scenery {
    #[default]
    Meadow,
    Depths,
    Frost,
    City,
}

impl Pack {
    pub fn create(paths: &Paths, name: &str, minecraft: &str, loader: Loader) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() {
            bail!("a pack needs a name");
        }
        let base = slug(name);
        let id = (1..)
            .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
            .find(|id| !paths.packs().join(id).exists())
            .unwrap();
        // Take turns, so neighbouring islands look different.
        let count = fs::read_dir(paths.packs()).map_or(0, |d| d.count());
        let scenery = [Scenery::Meadow, Scenery::Depths, Scenery::Frost, Scenery::City][count % 4];
        let pack = Self {
            id,
            name: name.to_string(),
            minecraft: minecraft.to_string(),
            loader,
            memory_mb: None,
            scenery,
            block: crate::islands::look(scenery).block.into(),
            texture_packs: Vec::new(),
            last_played: None,
        };
        fs::create_dir_all(pack.game_dir(paths))?;
        pack.save(paths)?;
        Ok(pack)
    }

    pub fn load(paths: &Paths, id: &str) -> Result<Self> {
        let file = safe_join(&paths.packs(), id)?.join("pack.json");
        let data = fs::read(&file).with_context(|| format!("there is no pack called {id:?}"))?;
        let mut pack: Self =
            serde_json::from_slice(&data).with_context(|| format!("{} is damaged", file.display()))?;
        pack.id = id.to_string(); // the folder name is what counts
        Ok(pack)
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        write_atomic(&self.dir(paths).join("pack.json"), &serde_json::to_vec_pretty(self)?)
    }

    /// Every readable pack, plus a message for each one that couldn't be read.
    pub fn list(paths: &Paths) -> Result<(Vec<Self>, Vec<String>)> {
        let (mut packs, mut problems) = (Vec::new(), Vec::new());
        let Ok(dir) = fs::read_dir(paths.packs()) else { return Ok((packs, problems)) };
        for e in dir {
            let e = e?;
            if e.path().is_dir() {
                match Self::load(paths, &e.file_name().to_string_lossy()) {
                    Ok(p) => packs.push(p),
                    Err(e) => problems.push(format!("{e:#}")),
                }
            }
        }
        packs.sort_by_key(|p| p.name.to_lowercase());
        Ok((packs, problems))
    }

    pub fn dir(&self, paths: &Paths) -> PathBuf {
        paths.packs().join(&self.id)
    }

    /// Takes a pack off the home screen. Its folder moves to `removed-packs`, worlds and all.
    pub fn remove(&self, paths: &Paths) -> Result<()> {
        let bin = paths.root.join("removed-packs");
        fs::create_dir_all(&bin)?;
        let to = (1..)
            .map(|n| bin.join(if n == 1 { self.id.clone() } else { format!("{}-{n}", self.id) }))
            .find(|p| !p.exists())
            .unwrap();
        fs::rename(self.dir(paths), to).with_context(|| format!("couldn't remove {}", self.name))
    }

    /// What Minecraft sees as `.minecraft`.
    pub fn game_dir(&self, paths: &Paths) -> PathBuf {
        self.dir(paths).join("minecraft")
    }
}

fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-');
    if s.is_empty() { "pack".into() } else { s.chars().take(48).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_safe_unique_folders() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path());
        let mk = |n| Pack::create(&paths, n, "1.20.1", Loader::Vanilla).unwrap().id;
        assert_eq!(mk("My Pack!"), "my-pack");
        assert_eq!(mk("my pack"), "my-pack-2");
        assert_eq!(mk("../../etc"), "etc");
        assert_eq!(mk("日本"), "pack");
        assert!(Pack::create(&paths, "  ", "1.20.1", Loader::Vanilla).is_err());
        assert!(Pack::load(&paths, "../packs/etc").is_err());
        assert_eq!(Pack::list(&paths).unwrap().0.len(), 4);
    }
}
