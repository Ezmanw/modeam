//! Installs whole modpacks from Modrinth's `.mrpack` files.

use crate::content::{self, Installed, Kind};
use crate::download::{Downloader, Item};
use crate::modrinth;
use crate::pack::{Loader, Pack};
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::Path;

/// The only places the mrpack format lets files come from.
const HOSTS: [&str; 4] = ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    format_version: u32,
    dependencies: HashMap<String, String>,
    files: Vec<PackFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackFile {
    path: String,
    hashes: HashMap<String, String>,
    #[serde(default)]
    env: HashMap<String, String>,
    downloads: Vec<String>,
    file_size: u64,
}

/// Downloads a modpack from Modrinth and makes a pack out of it.
pub fn install(dl: &Downloader, paths: &Paths, project: &str) -> Result<Pack> {
    let (title, item) = modrinth::modpack_file(dl, paths, project)?;
    dl.fetch(&item)?;
    let r = import(dl, paths, &item.path, &title);
    let _ = fs::remove_file(&item.path);
    r
}

pub fn import(dl: &Downloader, paths: &Paths, file: &Path, name: &str) -> Result<Pack> {
    let mut zip = zip::ZipArchive::new(File::open(file)?).context("that isn't a modpack file")?;
    let index: Index = serde_json::from_reader(zip.by_name("modrinth.index.json").context("that isn't a Modrinth modpack")?)
        .context("this modpack's file list is damaged")?;
    if index.format_version != 1 {
        bail!("this modpack needs a newer version of Modeam");
    }
    let minecraft = index.dependencies.get("minecraft").context("this modpack doesn't say which Minecraft it's for")?;
    let loader = match index.dependencies.get("fabric-loader") {
        Some(v) => Loader::Fabric { version: v.clone() },
        None if index.dependencies.len() == 1 => Loader::Vanilla,
        None => bail!("this modpack needs a mod loader that Modeam doesn't support yet"),
    };
    // Check every file before anything is created.
    for f in &index.files {
        item(f, Path::new(""))?;
    }

    let pack = Pack::create(paths, name, minecraft, loader)?;
    let r = fill(dl, paths, &pack, &index, &mut zip);
    if let Err(e) = r {
        // Half a modpack is no use, and nobody has played it yet.
        let _ = fs::remove_dir_all(pack.dir(paths));
        return Err(e);
    }
    Ok(pack)
}

fn item(f: &PackFile, dir: &Path) -> Result<Item> {
    let ok = |u: &&String| {
        let host = u.strip_prefix("https://").and_then(|r| r.split('/').next());
        host.is_some_and(|h| HOSTS.contains(&h))
    };
    Ok(Item {
        url: f.downloads.iter().find(ok).with_context(|| format!("{} comes from a place modpacks aren't allowed to use", f.path))?.clone(),
        path: safe_join(dir, &f.path)?,
        sha1: Some(f.hashes.get("sha1").with_context(|| format!("{} has no checksum", f.path))?.clone()),
        size: Some(f.file_size),
    })
}

fn fill(dl: &Downloader, paths: &Paths, pack: &Pack, index: &Index, zip: &mut zip::ZipArchive<File>) -> Result<()> {
    let game = pack.game_dir(paths);
    let wanted: Vec<&PackFile> = index.files.iter().filter(|f| f.env.get("client").is_none_or(|c| c != "unsupported")).collect();
    let items = wanted.iter().map(|f| item(f, &game)).collect::<Result<Vec<_>>>()?;
    dl.fetch_all("Downloading", items.clone())?;

    // Settings and extras that ship inside the modpack. Client ones win, so they go last.
    for prefix in ["overrides/", "client-overrides/"] {
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            let Some(rel) = f.name().strip_prefix(prefix).filter(|r| !r.is_empty()).map(str::to_string) else { continue };
            if f.is_dir() || f.is_symlink() {
                continue;
            }
            let to = safe_join(&game, &rel)?;
            fs::create_dir_all(to.parent().unwrap())?;
            io::copy(&mut f, &mut File::create(to)?)?;
        }
    }

    let mut found = Vec::new();
    for (f, item) in wanted.iter().zip(&items) {
        let kind = [Kind::Mod, Kind::ResourcePack, Kind::Shader]
            .into_iter()
            .find_map(|k| Some((k, f.path.strip_prefix(k.folder())?.strip_prefix('/')?.to_string())));
        // https://cdn.modrinth.com/data/<project>/versions/<version>/<file>
        let parts: Vec<&str> = item.url.split('/').collect();
        if let (Some((kind, file)), ["https:", "", "cdn.modrinth.com", "data", project, "versions", version, _]) = (kind, parts.as_slice()) {
            found.push(Installed {
                project: project.to_string(),
                version_id: version.to_string(),
                version: String::new(),
                title: file.clone(),
                kind,
                file,
                needs: Vec::new(),
                icon: None,
            });
        }
    }
    // Only names and icons depend on this, so a hiccup here isn't worth losing the pack over.
    let _ = modrinth::describe(dl, &mut found);
    content::save_record(paths, pack, &found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn mrpack(dir: &Path, index: &str, extra: &[(&str, &str)]) -> std::path::PathBuf {
        let p = dir.join("t.mrpack");
        let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
        for (n, d) in [("modrinth.index.json", index)].iter().chain(extra) {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(d.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        p
    }

    #[test]
    fn overrides_apply_and_bad_packs_leave_nothing_behind() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path());
        let dl = Downloader::new(|_| {});
        let good = r#"{"formatVersion":1,"dependencies":{"minecraft":"1.20.1","fabric-loader":"0.16"},"files":[]}"#;
        let f = mrpack(d.path(), good, &[("overrides/options.txt", "a"), ("client-overrides/options.txt", "b"), ("server-overrides/x", "c")]);
        let p = import(&dl, &paths, &f, "Good").unwrap();
        assert_eq!(fs::read_to_string(p.game_dir(&paths).join("options.txt")).unwrap(), "b");
        assert!(!p.game_dir(&paths).join("x").exists());

        let f = mrpack(d.path(), good, &[("overrides/../../../evil", "x")]);
        assert!(import(&dl, &paths, &f, "Evil").is_err());
        assert!(!paths.packs().join("evil").exists());

        let file = |path: &str, url: &str| {
            format!(r#"{{"formatVersion":1,"dependencies":{{"minecraft":"1.20.1"}},"files":[{{"path":"{path}","hashes":{{"sha1":"00"}},"downloads":["{url}"],"fileSize":1}}]}}"#)
        };
        for (path, url) in [("../x.jar", "https://cdn.modrinth.com/x"), ("mods/x.jar", "https://evil.example/x"), ("mods/x.jar", "http://cdn.modrinth.com/x")] {
            assert!(import(&dl, &paths, &mrpack(d.path(), &file(path, url), &[]), "Bad").is_err());
            assert!(!paths.packs().join("bad").exists());
        }
        let forge = r#"{"formatVersion":1,"dependencies":{"minecraft":"1.20.1","forge":"47"},"files":[]}"#;
        assert!(import(&dl, &paths, &mrpack(d.path(), forge, &[]), "Forge").unwrap_err().to_string().contains("loader"));
    }
}
