//! Mojang's version metadata, and the rules that say what applies on this machine.

use crate::download::{Downloader, Item, write_atomic};
use crate::paths::{Paths, safe_join};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub latest: Latest,
    pub versions: Vec<ManifestEntry>,
}

#[derive(Debug, Deserialize)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub sha1: String,
    pub release_time: String,
}

impl Manifest {
    pub fn fetch(dl: &Downloader) -> Result<Self> {
        dl.json(MANIFEST)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub id: String,
    pub main_class: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    /// Versions before 1.13 use one string instead of `arguments`.
    #[serde(default)]
    pub minecraft_arguments: Option<String>,
    #[serde(default)]
    pub asset_index: Option<AssetIndexRef>,
    #[serde(default)]
    pub downloads: HashMap<String, Artifact>,
    #[serde(default)]
    pub java_version: Option<JavaVersion>,
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub logging: Option<Logging>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Argument {
    Plain(String),
    Conditional { rules: Vec<Rule>, value: OneOrMany },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<HashMap<String, bool>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OsRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct JavaVersion {
    pub component: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AssetIndexRef {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Artifact {
    #[serde(default)]
    pub path: Option<String>,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Logging {
    pub client: Option<LoggingClient>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LoggingClient {
    pub argument: String,
    pub file: LoggingFile,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LoggingFile {
    pub id: String,
    pub sha1: String,
    pub size: u64,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibraryDownloads>,
    /// Maven repository, used by loader libraries that have no `downloads`.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// Old style: OS name to classifier of a jar whose contents must be unpacked.
    #[serde(default)]
    pub natives: HashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<Artifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, Artifact>,
}

/// Optional behaviours that a version's arguments can be conditional on.
pub type Features<'a> = &'a [&'a str];

pub fn allowed(rules: &[Rule], features: Features) -> bool {
    let mut ok = rules.is_empty();
    for r in rules {
        let os = r.os.as_ref().is_none_or(|o| {
            o.name.as_deref().is_none_or(|n| n == "linux")
                // "x86" means 32-bit only, which we don't support.
                && o.arch.as_deref().is_none_or(|a| a == std::env::consts::ARCH)
        });
        let feat = r
            .features
            .as_ref()
            .is_none_or(|f| f.iter().all(|(k, want)| features.contains(&k.as_str()) == *want));
        if os && feat {
            ok = r.action == "allow";
        }
    }
    ok
}

impl Library {
    /// `group:artifact[:classifier]`, so the same library in two versions counts as one.
    pub fn key(&self) -> String {
        let p: Vec<&str> = self.name.split(':').collect();
        match p.as_slice() {
            [g, a, _, c, ..] => format!("{g}:{a}:{c}"),
            [g, a, ..] => format!("{g}:{a}"),
            _ => self.name.clone(),
        }
    }

    /// `org.ow2.asm:asm:9.6` -> `org/ow2/asm/asm/9.6/asm-9.6.jar`
    pub fn maven_path(&self) -> Result<String> {
        let (coords, ext) = self.name.split_once('@').unwrap_or((&self.name, "jar"));
        let p: Vec<&str> = coords.split(':').collect();
        let (g, a, v, c) = match p.as_slice() {
            [g, a, v] => (g, a, v, String::new()),
            [g, a, v, c] => (g, a, v, format!("-{c}")),
            _ => bail!("bad library name {:?}", self.name),
        };
        Ok(format!("{}/{a}/{v}/{a}-{v}{c}.{ext}", g.replace('.', "/")))
    }
}

impl Version {
    /// Loads a vanilla version, from disk when possible so launching works offline.
    pub fn vanilla(dl: &Downloader, paths: &Paths, id: &str) -> Result<Self> {
        let file = safe_join(&paths.versions(), id)?.join(format!("{id}.json"));
        if !file.exists() || dl.verify {
            let manifest = Manifest::fetch(dl)?;
            let e = manifest
                .versions
                .iter()
                .find(|v| v.id == id)
                .with_context(|| format!("there is no Minecraft version called {id:?}"))?;
            dl.fetch(&Item {
                url: e.url.clone(),
                path: file.clone(),
                sha1: Some(e.sha1.clone()),
                size: None,
            })?;
        }
        Self::read(&file)
    }

    pub fn read(file: &std::path::Path) -> Result<Self> {
        let data = fs::read(file).with_context(|| format!("can't read {}", file.display()))?;
        serde_json::from_slice(&data).with_context(|| format!("can't understand {}", file.display()))
    }

    pub fn save(&self, file: &std::path::Path) -> Result<()> {
        write_atomic(file, &serde_json::to_vec_pretty(self)?)
    }

    /// Layers a loader profile on top of the vanilla version it extends.
    pub fn with_loader(mut self, loader: Version) -> Self {
        let taken: std::collections::HashSet<String> = loader.libraries.iter().map(|l| l.key()).collect();
        self.libraries.retain(|l| !taken.contains(&l.key()));
        self.libraries.splice(0..0, loader.libraries);
        self.main_class = loader.main_class;
        if let Some(extra) = loader.arguments {
            let base = self.arguments.get_or_insert_default();
            base.game.extend(extra.game);
            base.jvm.extend(extra.jvm);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(j: &str) -> Vec<Rule> {
        serde_json::from_str(j).unwrap()
    }
    fn lib(name: &str) -> Library {
        serde_json::from_value(serde_json::json!({ "name": name })).unwrap()
    }

    #[test]
    fn rule_evaluation() {
        assert!(allowed(&[], &[]));
        assert!(allowed(&rules(r#"[{"action":"allow","os":{"name":"linux"}}]"#), &[]));
        assert!(!allowed(&rules(r#"[{"action":"allow","os":{"name":"osx"}}]"#), &[]));
        assert!(!allowed(&rules(r#"[{"action":"allow","os":{"arch":"x86"}}]"#), &[]));
        assert!(allowed(&rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]"#), &[]));
        let demo = rules(r#"[{"action":"allow","features":{"is_demo_user":true}}]"#);
        assert!(!allowed(&demo, &[]));
        assert!(allowed(&demo, &["is_demo_user"]));
    }

    #[test]
    fn maven_paths() {
        assert_eq!(lib("org.ow2.asm:asm:9.6").maven_path().unwrap(), "org/ow2/asm/asm/9.6/asm-9.6.jar");
        assert_eq!(lib("a.b:c:1:natives-linux").maven_path().unwrap(), "a/b/c/1/c-1-natives-linux.jar");
        assert!(lib("nonsense").maven_path().is_err());
    }

    #[test]
    fn loader_libraries_replace_vanilla_ones() {
        let v = |main: &str, libs: &[&str]| Version {
            id: "x".into(),
            main_class: main.into(),
            kind: String::new(),
            arguments: None,
            minecraft_arguments: None,
            asset_index: None,
            downloads: HashMap::new(),
            java_version: None,
            libraries: libs.iter().map(|n| lib(n)).collect(),
            logging: None,
        };
        let m = v("Main", &["o:asm:9.1", "o:gson:2"]).with_loader(v("Knot", &["o:asm:9.9"]));
        let names: Vec<_> = m.libraries.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["o:asm:9.9", "o:gson:2"]);
        assert_eq!(m.main_class, "Knot");
    }
}
