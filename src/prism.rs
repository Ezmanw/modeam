//! Playing through Prism Launcher, which signs the player in with its own Microsoft login.
//! Modeam only hands packs over. It never reads Prism's accounts.

use crate::download::write_atomic;
use crate::pack::{Loader, Pack};
use crate::paths::Paths;
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const FLATPAK: &str = "org.prismlauncher.PrismLauncher";

#[derive(Clone, Debug)]
pub struct Prism {
    flatpak: bool,
    root: PathBuf,
    /// Set when using a separate data folder instead of the player's normal one.
    custom_root: bool,
}

impl Prism {
    /// Looks for a normal install first, then the Flatpak one that handhelds use.
    pub fn find() -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let native = std::env::split_paths(&std::env::var_os("PATH")?).any(|d| d.join("prismlauncher").is_file());
        let flatpak = [PathBuf::from("/var/lib/flatpak"), home.join(".local/share/flatpak")]
            .iter()
            .any(|d| d.join("app").join(FLATPAK).exists());
        if !native && !flatpak {
            return None;
        }
        if let Some(d) = std::env::var_os("MODEAM_PRISM_DIR").filter(|_| native) {
            return Some(Self { flatpak: false, root: d.into(), custom_root: true });
        }
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        let root = match native {
            true => data.unwrap_or(home.join(".local/share")).join("PrismLauncher"),
            false => home.join(".var/app").join(FLATPAK).join("data/PrismLauncher"),
        };
        Some(Self { flatpak: !native, root, custom_root: false })
    }

    /// Installs Prism for this user only, so it works on SteamOS without a password.
    pub fn install() -> Result<Self> {
        let run = |args: &[&str]| -> Result<()> {
            let out = Command::new("flatpak").args(args).stdin(Stdio::null()).output().context("this system has no Flatpak, so Prism has to be installed by hand")?;
            if !out.status.success() {
                let why = String::from_utf8_lossy(&out.stderr);
                bail!("Prism couldn't be installed: {}", why.lines().last().unwrap_or("no reason given"));
            }
            Ok(())
        };
        run(&["remote-add", "--user", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"])?;
        run(&["install", "--user", "--noninteractive", "flathub", FLATPAK])?;
        Self::find().context("Prism was installed, but can't be found")
    }

    fn command(&self, shared: &Path) -> Command {
        let mut c = match self.flatpak {
            false => Command::new("prismlauncher"),
            true => {
                let mut c = Command::new("flatpak");
                // Flatpak apps can't see other folders; this allows just Modeam's, just this once.
                c.arg("run").arg(format!("--filesystem={}", shared.display())).arg(FLATPAK);
                c
            }
        };
        if self.custom_root {
            c.arg("--dir").arg(&self.root);
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    /// Opens Prism's own window, for adding an account.
    pub fn open(&self, paths: &Paths) -> Result<Child> {
        self.command(&paths.root).spawn().context("couldn't open Prism")
    }

    pub fn play(&self, paths: &Paths, pack: &Pack, world: Option<&str>) -> Result<Child> {
        let id = self.prepare(paths, pack)?;
        let mut c = self.command(&paths.root);
        c.arg("--launch").arg(id);
        if let Some(w) = world {
            c.arg("--world").arg(w);
        }
        c.spawn().context("couldn't start Prism")
    }

    fn instances(&self) -> PathBuf {
        let cfg = fs::read_to_string(self.root.join("prismlauncher.cfg")).unwrap_or_default();
        let set = cfg.lines().find_map(|l| l.strip_prefix("InstanceDir=")).map(|v| v.trim().trim_matches('"')).filter(|v| !v.is_empty());
        self.root.join(set.unwrap_or("instances")) // an absolute path replaces the root
    }

    fn instance(&self, pack: &Pack) -> PathBuf {
        self.instances().join(format!("modeam-{}", pack.id))
    }

    /// Describes a pack the way Prism expects. The game folder stays Modeam's, through a link,
    /// so mods and worlds are the same in both.
    fn prepare(&self, paths: &Paths, pack: &Pack) -> Result<String> {
        let dir = self.instance(pack);
        fs::create_dir_all(&dir).with_context(|| format!("couldn't add {} to Prism", pack.name))?;
        let game = std::path::absolute(pack.game_dir(paths))?;
        fs::create_dir_all(&game)?;
        let link = dir.join("minecraft");
        match fs::symlink_metadata(&link) {
            Ok(m) if m.is_symlink() => {
                if fs::read_link(&link)? != game {
                    fs::remove_file(&link)?;
                    symlink(&game, &link)?;
                }
            }
            // Someone's real files; never replace those.
            Ok(_) => bail!("Prism already has a different pack called modeam-{}", pack.id),
            Err(_) => symlink(&game, &link)?,
        }

        let mut parts = vec![json!({ "uid": "net.minecraft", "version": pack.minecraft, "important": true })];
        if let Loader::Fabric { version } = &pack.loader {
            parts.push(json!({ "uid": "net.fabricmc.fabric-loader", "version": version }));
        }
        write_atomic(&dir.join("mmc-pack.json"), &serde_json::to_vec_pretty(&json!({ "formatVersion": 1, "components": parts }))?)?;

        // Only written once, so changes made in Prism are kept.
        let cfg = dir.join("instance.cfg");
        if !cfg.exists() {
            let name: String = pack.name.chars().map(|c| if c.is_control() || "\\\"".contains(c) { ' ' } else { c }).collect();
            let memory = pack.memory_mb.unwrap_or_else(crate::launch::default_memory_mb);
            let text = format!(
                "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=\"{name}\"\niconKey=default\n\
                 OverrideMemory=true\nMinMemAlloc=512\nMaxMemAlloc={memory}\n\
                 OverrideConsole=true\nShowConsole=false\nShowConsoleOnError=false\nAutoCloseConsole=true\n"
            );
            write_atomic(&cfg, text.as_bytes())?;
        }
        Ok(format!("modeam-{}", pack.id))
    }

    /// Takes a removed pack out of Prism too. Only touches what Modeam put there.
    pub fn forget(&self, pack: &Pack) {
        let dir = self.instance(pack);
        if fs::symlink_metadata(dir.join("minecraft")).is_ok_and(|m| m.is_symlink()) {
            for f in ["minecraft", "mmc-pack.json", "instance.cfg"] {
                let _ = fs::remove_file(dir.join(f));
            }
            let _ = fs::remove_dir(&dir); // stays if anything else is in it
        }
    }
}

/// The Java process playing a pack, however it was started. Prism may hand the job to a copy of
/// itself that's already open, so watching the process we started isn't enough.
pub fn running(paths: &Paths, pack: &Pack) -> Option<u32> {
    let game = fs::canonicalize(pack.game_dir(paths)).ok()?;
    fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let java = fs::read_to_string(e.path().join("comm")).ok()?.trim() == "java";
        (java && fs::read_link(e.path().join("cwd")).ok()? == game).then_some(pid)
    })
}

/// Whether any copy of Prism is open.
pub fn is_open() -> bool {
    let is = |e: &fs::DirEntry| fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "prismlauncher");
    fs::read_dir("/proc").is_ok_and(|d| d.flatten().any(|e| is(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_over_without_touching_other_packs() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::new(d.path().join("modeam"));
        let prism = Prism { flatpak: false, root: d.path().join("prism"), custom_root: true };
        let pack = Pack::create(&paths, "My \"Pack\"", "1.20.1", Loader::Fabric { version: "0.16".into() }).unwrap();
        let id = prism.prepare(&paths, &pack).unwrap();
        let dir = prism.root.join("instances").join(&id);
        fs::write(pack.game_dir(&paths).join("world"), "x").unwrap();
        assert!(dir.join("minecraft/world").exists());
        assert!(fs::read_to_string(dir.join("mmc-pack.json")).unwrap().contains("fabric-loader"));

        fs::write(dir.join("instance.cfg"), "changed").unwrap();
        prism.prepare(&paths, &pack).unwrap();
        assert_eq!(fs::read_to_string(dir.join("instance.cfg")).unwrap(), "changed");

        prism.forget(&pack);
        assert!(!dir.exists() && pack.game_dir(&paths).join("world").exists());

        // Something else is using that name.
        fs::create_dir_all(dir.join("minecraft")).unwrap();
        assert!(prism.prepare(&paths, &pack).is_err());
        prism.forget(&pack);
        assert!(dir.join("minecraft").exists());

        fs::write(prism.root.join("prismlauncher.cfg"), "[General]\nInstanceDir=/games/x\n").unwrap();
        assert_eq!(prism.instances(), Path::new("/games/x"));
    }
}
