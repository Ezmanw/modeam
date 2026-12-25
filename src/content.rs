//! What's inside a pack: mods, resource packs, shaders and worlds.

use crate::download::write_atomic;
use crate::pack::Pack;
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mod,
    ResourcePack,
    Shader,
}

impl Kind {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::Shader => "shaderpacks",
        }
    }
    /// Modrinth's name for it.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::Shader => "shader",
        }
    }
    fn extension(self) -> &'static str {
        if self == Self::Mod { ".jar" } else { ".zip" }
    }
}

const OFF: &str = ".disabled";

#[derive(Clone, Debug)]
pub struct Entry {
    /// File name, without the `.disabled` ending.
    pub file: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub icon: Option<String>,
}

/// Where an installed file came from, so it can be updated and not installed twice.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Installed {
    pub project: String,
    pub version_id: String,
    pub version: String,
    pub title: String,
    pub kind: Kind,
    pub file: String,
    /// Projects this one can't run without.
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
}

pub fn record(paths: &Paths, pack: &Pack) -> Result<Vec<Installed>> {
    let file = pack.dir(paths).join("content.json");
    match fs::read(&file) {
        Ok(d) => serde_json::from_slice(&d).with_context(|| format!("{} is damaged", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn save_record(paths: &Paths, pack: &Pack, list: &[Installed]) -> Result<()> {
    write_atomic(&pack.dir(paths).join("content.json"), &serde_json::to_vec_pretty(list)?)
}

pub fn list(paths: &Paths, pack: &Pack, kind: Kind) -> Result<Vec<Entry>> {
    let known = record(paths, pack).unwrap_or_default();
    let dir = pack.game_dir(paths).join(kind.folder());
    let mut out = Vec::new();
    for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let raw = e.file_name().to_string_lossy().into_owned();
        let (file, enabled) = match raw.strip_suffix(OFF) {
            Some(f) => (f.to_string(), false),
            None => (raw, true),
        };
        let folder = e.path().is_dir();
        if !(file.ends_with(kind.extension()) || folder && kind != Kind::Mod) || file.starts_with('.') {
            continue;
        }
        let (name, version, icon) = match known.iter().find(|k| k.kind == kind && k.file == file) {
            Some(k) => (k.title.clone(), k.version.clone(), k.icon.clone()),
            None => {
                let (n, v) = describe(&e.path(), kind)
                    .unwrap_or_else(|| (file.strip_suffix(kind.extension()).unwrap_or(&file).to_string(), String::new()));
                (n, v, None)
            }
        };
        out.push(Entry { file, name, version, enabled, icon });
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

/// Reads a Fabric mod's own name, for files the player added by hand.
fn describe(path: &Path, kind: Kind) -> Option<(String, String)> {
    if kind != Kind::Mod {
        return None;
    }
    let mut zip = zip::ZipArchive::new(File::open(path).ok()?).ok()?;
    let mut s = String::new();
    zip.by_name("fabric.mod.json").ok()?.take(1 << 20).read_to_string(&mut s).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    Some((v["name"].as_str().or(v["id"].as_str())?.into(), v["version"].as_str().unwrap_or("").into()))
}

fn locate(paths: &Paths, pack: &Pack, kind: Kind, file: &str) -> Result<(PathBuf, PathBuf)> {
    let on = safe_join(&pack.game_dir(paths).join(kind.folder()), file)?;
    let mut off = on.clone().into_os_string();
    off.push(OFF);
    Ok((on, off.into()))
}

pub fn set_enabled(paths: &Paths, pack: &Pack, kind: Kind, file: &str, enabled: bool) -> Result<()> {
    let (on, off) = locate(paths, pack, kind, file)?;
    let (from, to) = if enabled { (off, on) } else { (on, off) };
    if to.exists() {
        bail!("{file} is there twice, both on and off");
    }
    fs::rename(from, to).with_context(|| format!("couldn't change {file}"))
}

/// Takes something out of the pack. It's kept in the pack's `removed` folder, not deleted.
pub fn remove(paths: &Paths, pack: &Pack, kind: Kind, file: &str) -> Result<()> {
    let (on, off) = locate(paths, pack, kind, file)?;
    let from = if on.exists() { on } else { off };
    let bin = pack.dir(paths).join("removed").join(kind.folder());
    fs::create_dir_all(&bin)?;
    let to = (0..)
        .map(|n| bin.join(if n == 0 { file.to_string() } else { format!("{n}-{file}") }))
        .find(|p| !p.exists())
        .unwrap();
    fs::rename(&from, to).with_context(|| format!("couldn't remove {file}"))?;
    let mut rec = record(paths, pack)?;
    rec.retain(|r| !(r.kind == kind && r.file == file));
    save_record(paths, pack, &rec)
}

/// Names of installed things that stop working without `file`.
pub fn needed_by(paths: &Paths, pack: &Pack, file: &str) -> Vec<String> {
    let rec = record(paths, pack).unwrap_or_default();
    let Some(id) = rec.iter().find(|r| r.file == file).map(|r| r.project.clone()) else { return Vec::new() };
    rec.iter().filter(|r| r.needs.contains(&id)).map(|r| r.title.clone()).collect()
}

/// World folder names, most recently played first.
pub fn worlds(paths: &Paths, pack: &Pack) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(pack.game_dir(paths).join("saves"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let t = fs::metadata(e.path().join("level.dat")).ok()?.modified().ok()?;
            Some((t, e.file_name().to_string_lossy().into_owned()))
        })
        .collect();
    v.sort_by(|a, b| b.cmp(a));
    v.into_iter().map(|w| w.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Loader;

    #[test]
    fn toggle_and_remove_keep_the_file() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path());
        let pack = Pack::create(&paths, "T", "1.20.1", Loader::Vanilla).unwrap();
        let mods = pack.game_dir(&paths).join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("a.jar"), b"x").unwrap();
        fs::write(mods.join("notes.txt"), b"x").unwrap();
        let l = |on: bool| {
            let l = list(&paths, &pack, Kind::Mod).unwrap();
            assert_eq!((l.len(), l[0].file.as_str(), l[0].enabled), (1, "a.jar", on));
        };
        l(true);
        set_enabled(&paths, &pack, Kind::Mod, "a.jar", false).unwrap();
        l(false);
        assert!(set_enabled(&paths, &pack, Kind::Mod, "../a.jar", false).is_err());
        remove(&paths, &pack, Kind::Mod, "a.jar").unwrap();
        assert!(list(&paths, &pack, Kind::Mod).unwrap().is_empty());
        assert!(pack.dir(&paths).join("removed/mods/a.jar").exists());
    }
}
