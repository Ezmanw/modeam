//! Finding and installing things from Modrinth.

use crate::content::{self, Installed, Kind};
use crate::download::{Downloader, Item};
use crate::pack::{Loader, Pack};
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashMap;

const API: &str = "https://api.modrinth.com/v2";

#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    #[serde(alias = "project_id")]
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub icon_url: Option<String>,
}

#[derive(Deserialize)]
struct Search {
    hits: Vec<Project>,
}

#[derive(Clone, Debug, Deserialize)]
struct Release {
    id: String,
    project_id: String,
    version_number: String,
    version_type: String,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    files: Vec<RemoteFile>,
}

#[derive(Clone, Debug, Deserialize)]
struct Dependency {
    project_id: Option<String>,
    version_id: Option<String>,
    dependency_type: String,
}

#[derive(Clone, Debug, Deserialize)]
struct RemoteFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    size: u64,
    hashes: HashMap<String, String>,
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn check(pack: &Pack, kind: Kind) -> Result<()> {
    match (kind, &pack.loader) {
        (Kind::Mod, Loader::Vanilla) => bail!("Vanilla packs can't use mods. Make a Fabric pack instead"),
        (Kind::Shader, Loader::Vanilla) => bail!("Vanilla packs can't use shaders. Make a Fabric pack instead"),
        _ => Ok(()),
    }
}

/// Only returns things made for this pack's Minecraft version and loader. An empty query gives the most popular.
pub fn search(dl: &Downloader, pack: &Pack, kind: Kind, query: &str, limit: usize) -> Result<Vec<Project>> {
    check(pack, kind)?;
    let mut facets = vec![vec![format!("project_type:{}", kind.slug())], vec![format!("versions:{}", pack.minecraft)]];
    match kind {
        Kind::Mod => {
            facets.push(vec!["categories:fabric".into()]);
            facets.push(vec!["client_side:required".into(), "client_side:optional".into()]);
        }
        Kind::Shader => facets.push(vec!["categories:iris".into()]),
        Kind::ResourcePack => {}
    }
    let index = if query.is_empty() { "downloads" } else { "relevance" };
    let facets = encode(&serde_json::to_string(&facets)?);
    let r: Search = dl.json(&format!("{API}/search?query={}&facets={facets}&index={index}&limit={limit}", encode(query)))?;
    Ok(r.hits)
}

/// Modpacks that Modeam can run, for any Minecraft version.
pub fn search_modpacks(dl: &Downloader, query: &str, limit: usize) -> Result<Vec<Project>> {
    let index = if query.is_empty() { "downloads" } else { "relevance" };
    let facets = encode(r#"[["project_type:modpack"],["categories:fabric"],["client_side:required","client_side:optional"]]"#);
    let r: Search = dl.json(&format!("{API}/search?query={}&facets={facets}&index={index}&limit={limit}", encode(query)))?;
    Ok(r.hits)
}

/// A modpack's name, and its newest file.
pub(crate) fn modpack_file(dl: &Downloader, paths: &Paths, project: &str) -> Result<(String, Item)> {
    let info: Project = dl.json(&format!("{API}/project/{}", encode(project)))?;
    let list: Vec<Release> = dl.json(&format!("{API}/project/{}/version?loaders={}", encode(&info.id), encode(r#"["fabric"]"#)))?;
    let rel = list.iter().find(|r| r.version_type == "release").or(list.first());
    let rel = rel.with_context(|| format!("{} has no Fabric version", info.title))?;
    let f = rel.files.iter().find(|f| f.primary).or(rel.files.first()).context("this release has no files")?;
    let item = Item {
        url: f.url.clone(),
        path: safe_join(&paths.root.join("cache"), &format!("{}.mrpack", rel.id))?,
        sha1: Some(f.hashes.get("sha1").context("this release has no checksum")?.clone()),
        size: Some(f.size),
    };
    Ok((info.title, item))
}

/// Fills in names, versions, icons and requirements from the project and version ids.
pub(crate) fn describe(dl: &Downloader, list: &mut [Installed]) -> Result<()> {
    for part in list.chunks_mut(100) {
        let ids = |f: fn(&Installed) -> &String| Ok::<_, serde_json::Error>(encode(&serde_json::to_string(&part.iter().map(f).collect::<Vec<_>>())?));
        let projects: Vec<Project> = dl.json(&format!("{API}/projects?ids={}", ids(|i| &i.project)?))?;
        let releases: Vec<Release> = dl.json(&format!("{API}/versions?ids={}", ids(|i| &i.version_id)?))?;
        for i in part {
            if let Some(p) = projects.iter().find(|p| p.id == i.project) {
                i.title = p.title.clone();
                i.icon = p.icon_url.clone();
            }
            if let Some(r) = releases.iter().find(|r| r.id == i.version_id) {
                i.version = r.version_number.clone();
                let required = r.dependencies.iter().filter(|d| d.dependency_type == "required");
                i.needs = required.filter_map(|d| d.project_id.clone()).collect();
            }
        }
    }
    Ok(())
}

/// Installs a project and everything it needs. Returns the names of what was added.
pub fn install(dl: &Downloader, paths: &Paths, pack: &Pack, kind: Kind, project: &str) -> Result<Vec<String>> {
    check(pack, kind)?;
    let mut rec = content::record(paths, pack)?;
    // Project, the exact release if its parent insists on one, and kind.
    let mut todo: Vec<(String, Option<String>, Kind)> = vec![(project.to_string(), None, kind)];
    if kind == Kind::Shader {
        todo.push(("iris".into(), None, Kind::Mod)); // what makes shaders work on Fabric
    }
    // Work everything out first, so a missing requirement leaves the pack untouched.
    let mut plan: Vec<(Installed, Item)> = Vec::new();
    while let Some((id, version, kind)) = todo.pop() {
        let has = |r: &Installed| r.project == id;
        if rec.iter().any(has) || plan.iter().any(|p| has(&p.0)) {
            continue;
        }
        let info: Project = dl.json(&format!("{API}/project/{}", encode(&id)))?;
        // Slugs become real ids here, so look again.
        if rec.iter().any(|r| r.project == info.id) || plan.iter().any(|p| p.0.project == info.id) {
            continue;
        }
        let rel = match version {
            Some(v) => dl.json(&format!("{API}/version/{}", encode(&v)))?,
            None => best_release(dl, pack, kind, &info)?,
        };
        let clash = |d: &&Dependency| {
            d.dependency_type == "incompatible" && d.version_id.is_none() && rec.iter().any(|r| Some(&r.project) == d.project_id.as_ref())
        };
        if let Some(d) = rel.dependencies.iter().find(clash) {
            let other = rec.iter().find(|r| Some(&r.project) == d.project_id.as_ref()).unwrap();
            bail!("{} doesn't work with {}", info.title, other.title);
        }
        let mut needs = Vec::new();
        for d in rel.dependencies.iter().filter(|d| d.dependency_type == "required") {
            let id = match (&d.project_id, &d.version_id) {
                (Some(p), _) => p.clone(),
                (None, Some(v)) => dl.json::<Release>(&format!("{API}/version/{}", encode(v)))?.project_id,
                _ => continue,
            };
            needs.push(id.clone());
            todo.push((id, d.version_id.clone(), Kind::Mod));
        }
        let f = rel.files.iter().find(|f| f.primary).or(rel.files.first()).context("this release has no files")?;
        if f.filename.contains('/') || f.filename.starts_with('.') {
            bail!("{} has an unsafe file name", info.title);
        }
        let item = Item {
            url: f.url.clone(),
            path: safe_join(&pack.game_dir(paths).join(kind.folder()), &f.filename)?,
            sha1: Some(f.hashes.get("sha1").context("this release has no checksum")?.clone()),
            size: Some(f.size),
        };
        plan.push((
            Installed {
                project: info.id,
                version_id: rel.id,
                version: rel.version_number,
                title: info.title,
                kind,
                file: f.filename.clone(),
                needs,
                icon: info.icon_url,
            },
            item,
        ));
    }
    dl.fetch_all("Downloading", plan.iter().map(|p| p.1.clone()).collect())?;
    let names = plan.iter().map(|p| p.0.title.clone()).collect();
    rec.extend(plan.into_iter().map(|p| p.0));
    content::save_record(paths, pack, &rec)?;
    Ok(names)
}

fn best_release(dl: &Downloader, pack: &Pack, kind: Kind, info: &Project) -> Result<Release> {
    let loaders = match kind {
        Kind::Mod => r#"["fabric"]"#,
        Kind::ResourcePack => r#"["minecraft"]"#,
        Kind::Shader => r#"["iris"]"#,
    };
    let url = format!(
        "{API}/project/{}/version?loaders={}&game_versions={}",
        encode(&info.id),
        encode(loaders),
        encode(&serde_json::to_string(&[&pack.minecraft])?)
    );
    let list: Vec<Release> = dl.json(&url)?; // newest first
    list.iter()
        .find(|r| r.version_type == "release")
        .or(list.first())
        .cloned()
        .with_context(|| format!("{} isn't available for Minecraft {}", info.title, pack.minecraft))
}
