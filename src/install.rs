//! Gets every file a pack needs onto disk. Safe to repeat: only missing files are downloaded.

use crate::download::{Downloader, Item};
use crate::pack::{Loader, Pack};
use crate::paths::{Paths, safe_join};
use crate::version::{Library, Version, allowed};
use crate::{fabric, java};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

/// Everything needed to start the game.
pub struct Installed {
    pub version: Version,
    pub java: PathBuf,
    pub classpath: Vec<PathBuf>,
    /// Old-style native jars that must be unpacked before each launch.
    pub native_jars: Vec<PathBuf>,
    pub log_config: Option<PathBuf>,
    /// Where pre-1.7 versions look for assets under their real names.
    pub legacy_assets: Option<PathBuf>,
}

#[derive(Deserialize)]
struct AssetIndex {
    objects: HashMap<String, AssetObject>,
    #[serde(default)]
    r#virtual: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Deserialize)]
struct AssetObject {
    hash: String,
    size: u64,
}

pub fn install(dl: &Downloader, paths: &Paths, pack: &Pack) -> Result<Installed> {
    let mut version = Version::vanilla(dl, paths, &pack.minecraft)?;
    if let Loader::Fabric { version: loader } = &pack.loader {
        version = version.with_loader(fabric::profile(dl, paths, &pack.minecraft, loader)?);
    }

    // Versions too old to name a Java build all run on Java 8.
    let component = version.java_version.as_ref().map_or("jre-legacy", |j| j.component.as_str());
    let java = java::ensure(dl, paths, component)?;

    let mut items = Vec::new();
    let mut classpath = Vec::new();
    let mut native_jars = Vec::new();
    let mut seen = HashSet::new();
    for lib in version.libraries.iter().filter(|l| allowed(&l.rules, &[])) {
        if let Some(item) = library_item(paths, lib)? {
            if seen.insert(lib.key()) {
                classpath.push(item.path.clone());
                items.push(item);
            }
        }
        if let Some(classifier) = lib.natives.get("linux") {
            let classifier = classifier.replace("${arch}", "64");
            let art = lib
                .downloads
                .as_ref()
                .and_then(|d| d.classifiers.get(&classifier))
                .with_context(|| format!("{} has no Linux files", lib.name))?;
            let rel = art.path.as_deref().context("native library has no path")?;
            let path = safe_join(&paths.libraries(), rel)?;
            native_jars.push(path.clone());
            items.push(Item { url: art.url.clone(), path, sha1: Some(art.sha1.clone()), size: Some(art.size) });
        }
    }

    let client = version.downloads.get("client").context("this version has no client download")?;
    let jar = safe_join(&paths.versions(), &pack.minecraft)?.join(format!("{}.jar", pack.minecraft));
    classpath.push(jar.clone());
    items.push(Item {
        url: client.url.clone(),
        path: jar,
        sha1: Some(client.sha1.clone()),
        size: Some(client.size),
    });

    let log_config = match version.logging.as_ref().and_then(|l| l.client.as_ref()) {
        Some(c) => {
            let path = safe_join(&paths.assets().join("log_configs"), &c.file.id)?;
            items.push(Item {
                url: c.file.url.clone(),
                path: path.clone(),
                sha1: Some(c.file.sha1.clone()),
                size: Some(c.file.size),
            });
            Some(path)
        }
        None => None,
    };
    dl.fetch_all("Minecraft", items)?;

    let legacy_assets = install_assets(dl, paths, pack, &version)?;
    Ok(Installed { version, java, classpath, native_jars, log_config, legacy_assets })
}

fn library_item(paths: &Paths, lib: &Library) -> Result<Option<Item>> {
    if let Some(d) = &lib.downloads {
        let Some(a) = &d.artifact else { return Ok(None) };
        let rel = match &a.path {
            Some(p) => p.clone(),
            None => lib.maven_path()?,
        };
        return Ok(Some(Item {
            url: a.url.clone(),
            path: safe_join(&paths.libraries(), &rel)?,
            sha1: Some(a.sha1.clone()),
            size: Some(a.size),
        }));
    }
    let Some(repo) = &lib.url else {
        // Native-only entries have neither; anything else is unusable.
        if lib.natives.is_empty() {
            bail!("no download location for library {}", lib.name);
        }
        return Ok(None);
    };
    let rel = lib.maven_path()?;
    Ok(Some(Item {
        url: format!("{}/{rel}", repo.trim_end_matches('/')),
        path: safe_join(&paths.libraries(), &rel)?,
        sha1: lib.sha1.clone(),
        size: lib.size,
    }))
}

fn install_assets(dl: &Downloader, paths: &Paths, pack: &Pack, v: &Version) -> Result<Option<PathBuf>> {
    let Some(idx) = &v.asset_index else { return Ok(None) };
    let file = safe_join(&paths.assets().join("indexes"), &format!("{}.json", idx.id))?;
    dl.fetch(&Item {
        url: idx.url.clone(),
        path: file.clone(),
        sha1: Some(idx.sha1.clone()),
        size: Some(idx.size),
    })?;
    let index: AssetIndex = serde_json::from_slice(&fs::read(&file)?)?;

    let objects = paths.assets().join("objects");
    let object = |o: &AssetObject| -> Result<PathBuf> {
        if o.hash.len() != 40 || !o.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("bad asset hash {:?}", o.hash);
        }
        Ok(objects.join(&o.hash[..2]).join(&o.hash))
    };
    let mut items = Vec::with_capacity(index.objects.len());
    for o in index.objects.values() {
        items.push(Item {
            path: object(o)?,
            url: format!("https://resources.download.minecraft.net/{}/{}", &o.hash[..2], o.hash),
            sha1: Some(o.hash.clone()),
            size: Some(o.size),
        });
    }
    dl.fetch_all("Sounds and textures", items)?;

    let dest = if index.map_to_resources {
        pack.game_dir(paths).join("resources")
    } else if index.r#virtual {
        paths.assets().join("virtual").join(&idx.id)
    } else {
        return Ok(None);
    };
    for (name, o) in &index.objects {
        let to = safe_join(&dest, name)?;
        if fs::metadata(&to).map(|m| m.len()).ok() != Some(o.size) {
            fs::create_dir_all(to.parent().unwrap())?;
            fs::copy(object(o)?, &to)?;
        }
    }
    Ok(Some(dest))
}
