//! Turns blocks into pictures for the UI.

use anyhow::{Context, Result};
use image::{Rgba, RgbaImage};
use modeam_core::font::{self, Word};
use modeam_core::scene::{Blocks, Cube, Material, Scene};
use modeam_core::textures::{Faces, Textures};
use modeam_core::{Downloader, Pack, Paths, islands, version};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

pub fn pixels(img: &RgbaImage) -> Pixels {
    Pixels::clone_from_slice(img.as_raw(), img.width(), img.height())
}

pub fn to_image(p: Pixels) -> Image {
    Image::from_rgba8_premultiplied(p)
}

/// Blocks offered in the picker.
pub const CHOICES: [&str; 28] = [
    "grass_block", "dirt", "stone", "cobblestone", "mossy_cobblestone", "deepslate", "obsidian",
    "oak_log", "oak_planks", "bookshelf", "crafting_table", "furnace", "bricks", "tnt",
    "gold_ore", "diamond_ore", "gold_block", "diamond_block", "iron_block", "redstone_block", "cut_copper",
    "crimson_nylium", "magma_block", "glowstone", "amethyst_block", "snow_block", "pumpkin", "slime_block",
];

/// A game jar new enough to read blocks from: any installed one, or else the latest, downloaded.
pub fn find_jar(paths: &Paths, dl: &Downloader) -> Result<PathBuf> {
    let mut jars: Vec<_> = std::fs::read_dir(paths.versions())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(format!("{}.jar", e.file_name().to_string_lossy())))
        .filter(|p| p.exists() && Textures::open(p, &[]).is_ok_and(|mut t| islands::BLOCKS.iter().all(|b| t.faces(b).is_ok())))
        .collect();
    jars.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    if let Some(p) = jars.pop() {
        return Ok(p);
    }
    let latest = version::Manifest::fetch(dl)?.latest.release;
    let v = version::Version::vanilla(dl, paths, &latest)?;
    let c = v.downloads.get("client").context("no client download")?;
    let path = paths.versions().join(&latest).join(format!("{latest}.jar"));
    dl.fetch(&modeam_core::download::Item {
        url: c.url.clone(),
        path: path.clone(),
        sha1: Some(c.sha1.clone()),
        size: Some(c.size),
    })?;
    Ok(path)
}

fn material(tex: &mut Option<Textures>, block: &str) -> Material {
    match tex.as_mut().and_then(|t| t.faces(block).ok()) {
        Some(f) => Material::new(block, &f),
        None => {
            // No textures yet, such as a first start without internet.
            let n = block.bytes().fold(7u32, |h, b| h.wrapping_mul(31) + b as u32);
            let c = Rgba([90 + (n % 110) as u8, 90 + (n / 7 % 110) as u8, 90 + (n / 53 % 110) as u8, 255]);
            let f = || RgbaImage::from_pixel(1, 1, c);
            Material::new(block, &Faces { top: f(), left: f(), right: f() })
        }
    }
}

fn open(jar: Option<&Path>, packs: &[PathBuf]) -> Option<Textures> {
    Textures::open(jar?, packs).ok()
}

pub fn island(pack: &Pack, jar: Option<&Path>, shared: &[PathBuf], unit: f32) -> Pixels {
    let mut tex = open(jar, &layers(pack, shared));
    let seed = pack.id.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    draw(&islands::generate(pack.scenery, &pack.block, seed), &mut tex, unit)
}

/// The spot where the next pack will go: a few bare blocks waiting to be built on.
pub fn empty_island(jar: Option<&Path>, shared: &[PathBuf], unit: f32) -> Pixels {
    let mut b = Blocks::new();
    for x in 3..6 {
        for y in 3..6 {
            b.insert([x, y, 0], "stone".into());
        }
    }
    b.insert([4, 4, -1], "stone".into());
    draw(&b, &mut open(jar, shared), unit)
}

fn draw(blocks: &Blocks, tex: &mut Option<Textures>, unit: f32) -> Pixels {
    let mut mats = HashMap::new();
    for b in blocks.values() {
        if !mats.contains_key(b) {
            mats.insert(b.clone(), material(tex, b));
        }
    }
    let r = 34.0 * unit;
    pixels(&Scene::new(blocks, &mats).render(r, ((r * 18.0) as u32, (r * 23.0) as u32), (r * 9.0, r * 10.0)))
}

/// A pack's own texture packs win over the ones used everywhere.
pub fn layers(pack: &Pack, shared: &[PathBuf]) -> Vec<PathBuf> {
    pack.texture_packs.iter().chain(shared).cloned().collect()
}

pub fn single_blocks(blocks: &[&str], jar: Option<&Path>, packs: &[PathBuf], px: f32) -> Vec<Pixels> {
    let mut tex = open(jar, packs);
    blocks
        .iter()
        .map(|b| {
            let mats = HashMap::from([(b.to_string(), material(&mut tex, b))]);
            let blocks = Blocks::from([([0, 0, 0], b.to_string())]);
            // The picture is 2 x 2.2 blocks.
            let s = px / 2.0;
            let mut scene = Scene::new(&blocks, &mats);
            scene.halo = false; // there is no room for one
            pixels(&scene.render(s, (px as u32, (px * 1.1) as u32), (px / 2.0, s * 1.1)))
        })
        .collect()
}

/// One picture pixel per QR square; the UI scales it up without blurring.
pub fn qr(text: &str) -> Option<Pixels> {
    let code = qrcode::QrCode::new(text).ok()?;
    let (w, c) = (code.width() as u32, code.to_colors());
    Some(pixels(&RgbaImage::from_fn(w, w, |x, y| match c[(y * w + x) as usize] {
        qrcode::Color::Dark => Rgba([16, 12, 20, 255]),
        qrcode::Color::Light => Rgba([255; 4]),
    })))
}

/// The title broken over lines to fit beside the Cube, and its width in design units.
pub fn stacked(name: &str, unit: f32, dark: bool) -> Option<(Pixels, f32)> {
    let mut lines: Vec<String> = Vec::new();
    for w in name.split_whitespace() {
        match lines.last_mut() {
            Some(l) if l.chars().count() + w.chars().count() < 10 => *l = format!("{l} {w}"),
            _ => lines.push(w.into()),
        }
    }
    if lines.len() > 3 {
        lines.truncate(3);
        lines[2].push_str("...");
    }
    let edge = if dark { [18, 10, 16] } else { [22, 32, 43] };
    let px = (8.0 * unit).round().max(2.0) as u32;
    let arts = lines.iter().map(|l| font::title(l, px, edge)).collect::<Option<Vec<_>>>()?;
    let mut all = RgbaImage::new(arts.iter().map(|a| a.width()).max()?, px * 9 * arts.len() as u32);
    for (i, a) in arts.iter().enumerate() {
        image::imageops::overlay(&mut all, a, 0, (i as u32 * px * 9) as i64);
    }
    let w = all.width() as f32 / unit;
    Some((pixels(&all), w))
}

pub fn title(name: &str, unit: f32, dark: bool) -> Option<Pixels> {
    let edge = if dark { [18, 10, 16] } else { [22, 32, 43] };
    font::title(name, (11.0 * unit).round().max(2.0) as u32, edge).map(|i| pixels(&i))
}

thread_local! {
    static CUBE: RefCell<Option<Cube>> = const { RefCell::new(None) };
    static SHADOW: RefCell<(u32, Vec<f32>)> = const { RefCell::new((0, Vec::new())) };
}

pub fn set_cube(pack: &Pack, jar: Option<&Path>, shared: &[PathBuf]) {
    let material = material(&mut open(jar, &layers(pack, shared)), &pack.block);
    let words = ["WORLDS", "MODS", "PLAY"].map(|w| Word::new(w).unwrap());
    CUBE.set(Some(Cube { material, words }));
}

/// `edge` is in real screen pixels.
pub fn draw_cube(top: f32, left: f32, right: f32, edge: f32) -> Image {
    let edge = edge.round().clamp(40.0, 1200.0);
    CUBE.with_borrow(|c| {
        let Some(c) = c else { return Image::default() };
        SHADOW.with_borrow_mut(|s| {
            if s.0 != edge as u32 {
                *s = (edge as u32, Cube::shadow(edge));
            }
            // Smooth edges only matter once it stops moving.
            let still = [top, left, right].iter().all(|v| *v <= 0.001 || *v >= 0.999);
            to_image(pixels(&c.render(edge, &s.1, [right, left, top], if still { 2 } else { 1 })))
        })
    })
}
