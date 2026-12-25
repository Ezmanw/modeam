use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use modeam_core::version::Manifest;
use modeam_core::{Downloader, Loader, Pack, Paths, fabric, install, launch};
use modeam_core::textures::Textures;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "modeam-cli", version, about = "Install and launch Minecraft Java packs")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List Minecraft versions
    Versions {
        /// Include snapshots and old alpha/beta versions
        #[arg(long)]
        all: bool,
    },
    /// Create a pack
    Create {
        name: String,
        /// Minecraft version, or "latest"
        #[arg(long, default_value = "latest")]
        minecraft: String,
        #[arg(long, value_enum, default_value = "vanilla")]
        loader: LoaderArg,
    },
    /// List your packs
    List,
    /// Download everything a pack needs
    Install {
        pack: String,
        /// Check every file and replace damaged ones
        #[arg(long)]
        repair: bool,
    },
    /// Start a pack, downloading anything missing first
    Launch { pack: String },
    /// List blocks that can represent a pack
    Blocks { pack: String },
    /// Save pictures of a block's top, left and right sides
    Block {
        pack: String,
        block: String,
        /// Texture pack zip or folder; repeat it to layer several, highest priority first
        #[arg(long)]
        texture_pack: Vec<PathBuf>,
        #[arg(long, default_value = ".")]
        out: PathBuf,
    },
}

#[derive(Clone, ValueEnum)]
enum LoaderArg {
    Vanilla,
    Fabric,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let paths = Paths::from_env()?;
    let tty = std::io::stderr().is_terminal();
    let mut dl = Downloader::new(move |p| {
        let last = p.files_done == p.files_total;
        if tty || last {
            let mb = |b| b as f64 / 1e6;
            eprint!(
                "{}{}: {}/{} files, {:.0}/{:.0} MB{}",
                if tty { "\r\x1b[K" } else { "" },
                p.label, p.files_done, p.files_total, mb(p.bytes_done), mb(p.bytes_total),
                if last { "\n" } else { "" }
            );
            let _ = std::io::stderr().flush();
        }
    });

    match cli.cmd {
        Cmd::Versions { all } => {
            for v in Manifest::fetch(&dl)?.versions {
                if all || v.kind == "release" {
                    println!("{:<24} {:<10} {}", v.id, v.kind, &v.release_time.get(..10).unwrap_or(""));
                }
            }
        }
        Cmd::Create { name, minecraft, loader } => {
            let manifest = Manifest::fetch(&dl)?;
            let mc = if minecraft == "latest" { manifest.latest.release } else { minecraft };
            if !manifest.versions.iter().any(|v| v.id == mc) {
                bail!("there is no Minecraft version called {mc:?}");
            }
            let loader = match loader {
                LoaderArg::Vanilla => Loader::Vanilla,
                LoaderArg::Fabric => Loader::Fabric { version: fabric::latest(&dl, &mc)? },
            };
            let p = Pack::create(&paths, &name, &mc, loader)?;
            println!("Created {} ({}). Start it with: modeam-cli launch {}", p.name, p.minecraft, p.id);
        }
        Cmd::List => {
            let (packs, problems) = Pack::list(&paths)?;
            for p in packs {
                let loader = match &p.loader {
                    Loader::Vanilla => "vanilla".to_string(),
                    Loader::Fabric { version } => format!("fabric {version}"),
                };
                println!("{:<24} {:<10} {:<18} {}", p.id, p.minecraft, loader, p.name);
            }
            for p in problems {
                eprintln!("Skipped a pack: {p}");
            }
        }
        Cmd::Install { pack, repair } => {
            dl.verify = repair;
            let p = Pack::load(&paths, &pack)?;
            install::install(&dl, &paths, &p)?;
            println!("{} is ready.", p.name);
        }
        Cmd::Blocks { pack } => {
            for b in Textures::open(&client_jar(&paths, &pack)?, &[])?.blocks() {
                println!("{b}");
            }
        }
        Cmd::Block { pack, block, texture_pack, out } => {
            let f = Textures::open(&client_jar(&paths, &pack)?, &texture_pack)?.faces(&block)?;
            std::fs::create_dir_all(&out)?;
            for (side, img) in [("top", f.top), ("left", f.left), ("right", f.right)] {
                img.save(out.join(format!("{block}_{side}.png")))?;
            }
        }
        Cmd::Launch { pack } => {
            let p = Pack::load(&paths, &pack)?;
            let inst = install::install(&dl, &paths, &p)?;
            eprintln!("Not signed in, so {} starts in Minecraft's demo mode.", p.name);
            let mut run = launch::launch(&paths, &p, &inst, &launch::Player::Demo, None)?;
            let status = run.child.wait()?;
            if !status.success() {
                bail!("Minecraft stopped unexpectedly ({status}). Log: {}", run.log.display());
            }
        }
    }
    Ok(())
}

fn client_jar(paths: &Paths, pack: &str) -> Result<PathBuf> {
    let mc = Pack::load(paths, pack)?.minecraft;
    Ok(paths.versions().join(&mc).join(format!("{mc}.jar")))
}
