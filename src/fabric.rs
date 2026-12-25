use crate::download::Downloader;
use crate::paths::{Paths, safe_join};
use crate::version::Version;
use anyhow::{Context, Result};
use serde::Deserialize;

const META: &str = "https://meta.fabricmc.net/v2/versions/loader";

#[derive(Deserialize)]
struct Entry {
    loader: LoaderInfo,
}

#[derive(Deserialize)]
struct LoaderInfo {
    version: String,
    stable: bool,
}

/// Newest loader for a Minecraft version, preferring stable ones.
pub fn latest(dl: &Downloader, minecraft: &str) -> Result<String> {
    let list: Vec<Entry> = dl.json(&format!("{META}/{minecraft}"))?;
    list.iter()
        .find(|e| e.loader.stable)
        .or(list.first())
        .map(|e| e.loader.version.clone())
        .with_context(|| format!("Fabric doesn't support Minecraft {minecraft}"))
}

pub fn profile(dl: &Downloader, paths: &Paths, minecraft: &str, loader: &str) -> Result<Version> {
    let id = format!("fabric-loader-{loader}-{minecraft}");
    let file = safe_join(&paths.versions(), &id)?.join(format!("{id}.json"));
    if !file.exists() || dl.verify {
        let mut v: Version = dl.json(&format!("{META}/{minecraft}/{loader}/profile/json"))?;
        // Some entries come without a checksum; the Maven repository publishes one beside the jar.
        for lib in v.libraries.iter_mut().filter(|l| l.sha1.is_none()) {
            if let Some(repo) = &lib.url {
                let url = format!("{}/{}.sha1", repo.trim_end_matches('/'), lib.maven_path()?);
                lib.sha1 = dl.text(&url)?.split_whitespace().next().map(str::to_string);
            }
        }
        v.save(&file)?;
    }
    Version::read(&file)
}
