use crate::auth::Account;
use crate::install::Installed;
use crate::pack::Pack;
use crate::paths::{Paths, safe_join};
use crate::version::{Argument, OneOrMany, allowed};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Who is playing. Without a signed-in account only Minecraft's own demo mode is available.
#[derive(Clone)]
pub enum Player {
    Demo,
    Account(Account),
}

pub struct Running {
    pub child: Child,
    pub log: PathBuf,
}

/// Starts the game as a child process, so Steam sees it as part of the launcher's session.
/// `world` opens that save straight away, on versions that can (1.20 and newer).
pub fn launch(paths: &Paths, pack: &Pack, inst: &Installed, player: &Player, world: Option<&str>) -> Result<Running> {
    let game_dir = pack.game_dir(paths);
    fs::create_dir_all(&game_dir)?;
    let natives = pack.dir(paths).join("natives");
    unpack_natives(&inst.native_jars, &natives)?;

    let args = build_args(paths, pack, inst, player, &natives, world)?;
    let log = pack.dir(paths).join("last-launch.log");
    let out = File::create(&log)?;
    let child = Command::new(&inst.java)
        .args(args)
        .current_dir(&game_dir)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()
        .context("couldn't start Java")?;
    Ok(Running { child, log })
}

fn build_args(
    paths: &Paths,
    pack: &Pack,
    inst: &Installed,
    player: &Player,
    natives: &Path,
    world: Option<&str>,
) -> Result<Vec<String>> {
    let v = &inst.version;
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let classpath = inst.classpath.iter().map(|p| s(p)).collect::<Vec<_>>().join(":");
    let assets = paths.assets();
    let demo = matches!(player, Player::Demo);
    let (name, uuid, token) = match player {
        Player::Demo => ("Player".to_string(), "0".repeat(32), "0".to_string()),
        Player::Account(a) => (a.name.clone(), a.uuid.clone(), a.game_token.clone()),
    };
    let mut features = if demo { vec!["is_demo_user"] } else { vec![] };
    if world.is_some() {
        features.push("is_quick_play_singleplayer");
    }

    let vars: HashMap<&str, String> = HashMap::from([
        ("auth_player_name", name),
        ("auth_session", format!("token:{token}:{uuid}")),
        ("auth_uuid", uuid),
        ("auth_access_token", token),
        ("auth_xuid", "0".into()),
        ("clientid", "0".into()),
        ("user_type", if demo { "legacy" } else { "msa" }.into()),
        ("user_properties", "{}".into()),
        ("version_name", v.id.clone()),
        ("version_type", v.kind.clone()),
        ("game_directory", s(&pack.game_dir(paths))),
        ("assets_root", s(&assets)),
        ("assets_index_name", v.asset_index.as_ref().map(|a| a.id.clone()).unwrap_or_default()),
        ("game_assets", s(inst.legacy_assets.as_deref().unwrap_or(&assets))),
        ("natives_directory", s(natives)),
        ("quickPlaySingleplayer", world.unwrap_or_default().into()),
        ("launcher_name", "modeam".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("classpath", classpath),
        ("classpath_separator", ":".into()),
        ("library_directory", s(&paths.libraries())),
    ]);

    let mut out = vec![format!("-Xmx{}M", pack.memory_mb.unwrap_or_else(default_memory_mb))];
    if let (Some(cfg), Some(c)) = (&inst.log_config, v.logging.as_ref().and_then(|l| l.client.as_ref())) {
        out.push(c.argument.replace("${path}", &s(cfg)));
    }

    let args = v.arguments.clone().unwrap_or_default();
    // Old versions list no JVM arguments, even when a loader adds some of its own.
    if v.minecraft_arguments.is_some() || args.jvm.is_empty() {
        for a in ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"] {
            out.push(fill(a, &vars));
        }
    }
    expand(&args.jvm, &features, &vars, &mut out);
    out.push(v.main_class.clone());
    if let Some(old) = &v.minecraft_arguments {
        out.extend(old.split_whitespace().map(|a| fill(a, &vars)));
        if demo {
            out.push("--demo".into());
        }
    }
    expand(&args.game, &features, &vars, &mut out);
    Ok(out)
}

fn expand(args: &[Argument], features: &[&str], vars: &HashMap<&str, String>, out: &mut Vec<String>) {
    for a in args {
        match a {
            Argument::Plain(s) => out.push(fill(s, vars)),
            Argument::Conditional { rules, value } if allowed(rules, features) => match value {
                OneOrMany::One(s) => out.push(fill(s, vars)),
                OneOrMany::Many(l) => out.extend(l.iter().map(|s| fill(s, vars))),
            },
            Argument::Conditional { .. } => {}
        }
    }
}

/// Replaces `${name}` in one pass, so a value containing `${` is never expanded again.
fn fill(s: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find('}') else {
            rest = tail;
            break;
        };
        match vars.get(&tail[2..end]) {
            Some(v) => out.push_str(v),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn unpack_natives(jars: &[PathBuf], dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    // Newer versions unpack their own natives, into these folders.
    for sub in ["java", "jna", "lwjgl", "netty"] {
        fs::create_dir_all(dir.join(sub))?;
    }
    for jar in jars {
        let mut zip = zip::ZipArchive::new(File::open(jar)?)?;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            if f.is_dir() || !f.name().ends_with(".so") {
                continue;
            }
            let to = safe_join(dir, f.name())?;
            fs::create_dir_all(to.parent().unwrap())?;
            io::copy(&mut f, &mut File::create(to)?)?;
        }
    }
    Ok(())
}

/// A quarter of RAM, between 2 and 4 GB: handhelds share memory with the GPU.
pub(crate) fn default_memory_mb() -> u32 {
    let total_kb = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| s.lines().next()?.split_whitespace().nth(1)?.parse::<u32>().ok())
        .unwrap_or(8 * 1024 * 1024);
    (total_kb / 1024 / 4).clamp(2048, 4096)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_is_single_pass() {
        let vars = HashMap::from([("a", "${b}".to_string()), ("b", "X".to_string())]);
        assert_eq!(fill("-D${a}=${b}/${unknown}${", &vars), "-D${b}=X/${unknown}${");
    }
}
