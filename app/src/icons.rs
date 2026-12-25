//! Small pictures for mods and packs, kept on disk so they only download once.

use crate::art::{Pixels, pixels};
use modeam_core::Downloader;
use modeam_core::download::Item;
use std::path::Path;

/// Loads one icon, or None if there isn't a usable one.
pub fn load(dl: &Downloader, cache: &Path, url: &str, px: u32) -> Option<Pixels> {
    if !url.starts_with("https://cdn.modrinth.com/") {
        return None;
    }
    let name: String = url["https://cdn.modrinth.com/".len()..].chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' }).collect();
    let path = cache.join(name);
    dl.fetch(&Item { url: url.into(), path: path.clone(), sha1: None, size: None }).ok()?;
    let img = image::load_from_memory(&std::fs::read(&path).ok()?).ok()?;
    let mut img = img.resize_to_fill(px, px, image::imageops::FilterType::Triangle).to_rgba8();
    for p in img.pixels_mut() {
        let a = p[3] as u16;
        (0..3).for_each(|i| p[i] = (p[i] as u16 * a / 255) as u8);
    }
    Some(pixels(&img))
}
