//! Mojang's own Java builds, so nothing has to be installed on the system.

use crate::download::{Downloader, Item, write_atomic};
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

const RUNTIMES: &str =
    "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

#[derive(Deserialize)]
struct Runtime {
    manifest: Remote,
}

#[derive(Clone, Deserialize, Serialize)]
struct Remote {
    sha1: String,
    size: u64,
    url: String,
}

#[derive(Deserialize, Serialize)]
struct FileList {
    files: BTreeMap<String, Entry>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Entry {
    Directory,
    File {
        downloads: Downloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
}

#[derive(Deserialize, Serialize)]
struct Downloads {
    raw: Remote,
}

/// Makes sure a runtime such as `java-runtime-gamma` is installed and returns its `java`.
pub fn ensure(dl: &Downloader, paths: &Paths, component: &str) -> Result<PathBuf> {
    let home = safe_join(&paths.java(), component)?;
    let list_file = paths.java().join(format!("{component}.json"));
    if !list_file.exists() || dl.verify {
        let all: HashMap<String, HashMap<String, Vec<Runtime>>> = dl.json(RUNTIMES)?;
        let runtime = all
            .get("linux")
            .and_then(|l| l.get(component))
            .and_then(|r| r.first())
            .with_context(|| format!("Mojang has no Linux build of {component}"))?;
        let list: FileList = dl.json(&runtime.manifest.url)?;
        write_atomic(&list_file, &serde_json::to_vec(&list)?)?;
    }
    let list: FileList = serde_json::from_slice(&fs::read(&list_file)?)?;

    let mut items = Vec::new();
    for (rel, entry) in &list.files {
        let path = safe_join(&home, rel)?;
        match entry {
            Entry::Directory => fs::create_dir_all(&path)?,
            Entry::File { downloads, .. } => items.push(Item {
                url: downloads.raw.url.clone(),
                path,
                sha1: Some(downloads.raw.sha1.clone()),
                size: Some(downloads.raw.size),
            }),
            Entry::Link { .. } => {}
        }
    }
    dl.fetch_all("Java", items)?;

    for (rel, entry) in &list.files {
        let path = safe_join(&home, rel)?;
        match entry {
            Entry::File { executable: true, .. } => {
                let mut perm = fs::metadata(&path)?.permissions();
                if perm.mode() & 0o111 != 0o111 {
                    perm.set_mode(0o755);
                    fs::set_permissions(&path, perm)?;
                }
            }
            Entry::Link { target } => {
                check_link(rel, target)?;
                if fs::read_link(&path).ok().as_deref() != Some(Path::new(target)) {
                    let _ = fs::remove_file(&path);
                    fs::create_dir_all(path.parent().unwrap())?;
                    symlink(target, &path)?;
                }
            }
            _ => {}
        }
    }

    let java = home.join("bin/java");
    if !java.is_file() {
        bail!("the {component} download didn't include Java itself");
    }
    Ok(java)
}

/// A link may use `..`, but must stay inside the runtime folder.
fn check_link(rel: &str, target: &str) -> Result<()> {
    let mut depth = Path::new(rel).components().count() as i32 - 1;
    for c in Path::new(target).components() {
        match c {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => depth -= 1,
            _ => depth = -1,
        }
        if depth < 0 {
            bail!("unsafe link in Java download: {rel} -> {target}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_link;

    #[test]
    fn links_stay_inside() {
        assert!(check_link("legal/java.xml/LICENSE", "../java.base/LICENSE").is_ok());
        assert!(check_link("bin/x", "../../x").is_err());
        assert!(check_link("bin/x", "/etc/passwd").is_err());
    }
}
